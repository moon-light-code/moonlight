//! Dynamic depth bias for the base mesh pipelines that vary only by the
//! three rasterizer bias fields. The title key and draw state stay intact.
//! A D3D12 pipeline assignment restores the initial (zero) bias, even if
//! the very same PSO was already bound. See DirectX-Specs, VulkanOn12.

use std::sync::Once;

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::super::blobs;
use super::{GraphicsState, Sub, stream_pipeline};

#[cfg(test)]
#[path = "mesh_bias_hardware.rs"]
mod hardware;

fn requested(value: Option<&str>) -> bool {
    value.is_none_or(|s| {
        let s = s.trim();
        matches!(s, "" | "1" | "on" | "true") || s.eq_ignore_ascii_case("auto")
    })
}

fn available(feature: bool, list9: impl FnOnce() -> bool) -> bool {
    feature && list9()
}

/// Both the adapter feature and the runtime interface must be available.
/// Probe the selected hardware device, never a separately chosen adapter.
pub(crate) fn probe(device: &ID3D12Device) -> bool {
    if !requested(
        std::env::var("LARP_DYNAMIC_MESH_DEPTH_BIAS")
            .ok()
            .as_deref(),
    ) {
        return false;
    }
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS16::default();
    // SAFETY: the output matches the query and stays live until it returns.
    let feature = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS16,
            (&raw mut options).cast(),
            size_of_val(&options) as u32,
        )
    }
    .is_ok()
        && options.DynamicDepthBiasSupported.as_bool();
    let enabled = available(feature, || {
        crate::allocators::closed_list(crate::allocators::DIRECT, device)
            .and_then(|list| list.cast::<ID3D12GraphicsCommandList9>())
            .is_ok()
    });
    tracing::info!(feature, enabled, "host device: dynamic mesh depth bias");
    enabled
}

/// Bits preserve both signs of zero when comparing adjacent draws.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Bias([u32; 3]);

impl Bias {
    fn for_mesh(g: &GraphicsState, quad: bool) -> Option<Self> {
        // A two-target mesh draw can lose its first bias after a PSO bind
        // even when the device reports support. Only share depth-only PSOs.
        let r = g.rasterizer;
        let bias = r.DepthBias as f32;
        if quad
            || g.targets.NumRenderTargets != 0
            || f64::from(bias) != f64::from(r.DepthBias)
            || !r.DepthBiasClamp.is_finite()
            || !r.SlopeScaledDepthBias.is_finite()
        {
            return None;
        }
        Some(Self([
            bias.to_bits(),
            r.DepthBiasClamp.to_bits(),
            r.SlopeScaledDepthBias.to_bits(),
        ]))
    }

    /// A new list, foreign work or an indirect argument fixup invalidates
    /// the cached PSO, so the next assignment always restores this state.
    pub(crate) fn bind(
        self,
        last: &mut Option<Self>,
        assigned: bool,
        set: impl FnOnce(f32, f32, f32),
    ) {
        if assigned || *last != Some(self) {
            let [constant, clamp, slope] = self.0.map(f32::from_bits);
            set(constant, clamp, slope);
            *last = Some(self);
        }
    }
}

/// The dynamic key uses exactly the normalized rasterizer sent to D3D12.
/// The shader code, root (including static sampler positions), remaining
/// graphics state and the dynamic flag all participate in the key.
pub(super) fn create<T>(
    enabled: bool,
    quad: bool,
    g: &GraphicsState,
    root: &[u8],
    stages: &[&[u8]],
    state: &str,
    mut make: impl FnMut(&str, D3D12_RASTERIZER_DESC, bool) -> windows::core::Result<T>,
) -> (String, Option<Bias>, windows::core::Result<T>) {
    if enabled && let Some(bias) = Bias::for_mesh(g, quad) {
        let raster = D3D12_RASTERIZER_DESC {
            DepthBias: 0,
            DepthBiasClamp: 0.0,
            SlopeScaledDepthBias: 0.0,
            ..g.rasterizer
        };
        // Zero-biased meshes already have the canonical description.
        let normalized;
        let description = if bias == Bias::default() {
            state
        } else {
            normalized = g.format_description(raster);
            normalized.as_str()
        };
        let name = blobs::name(
            "mesh triangles dynamic depth bias v1",
            root,
            stages,
            description,
        );
        match make(&name, raster, true) {
            // A warm pass found the blob already present. Leave the
            // manifest name and skip evidence with that same attempt.
            Err(error) if !blobs::passed_over() => {
                static WARNED: Once = Once::new();
                WARNED.call_once(|| {
                    tracing::warn!(%error, "host mesh pipeline: dynamic depth bias refused, retrying static");
                });
            }
            result => return (name, Some(bias), result),
        }
    }
    let name = blobs::name("mesh triangles", root, stages, state);
    let result = make(&name, g.rasterizer, false);
    (name, None, result)
}

#[repr(C)]
struct Dynamic<S> {
    stream: S,
    flags: Sub<D3D12_PIPELINE_STATE_FLAGS>,
}

fn with_dynamic_bias<S>(stream: S) -> Dynamic<S> {
    Dynamic {
        stream,
        flags: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_FLAGS,
            D3D12_PIPELINE_STATE_FLAG_DYNAMIC_DEPTH_BIAS,
        ),
    }
}

/// Keep the static stream byte-for-byte unchanged. Both depth-stencil
/// variants can append the same aligned flags subobject before CachedPSO.
pub(super) fn submit<S>(
    device: &ID3D12Device,
    mut stream: S,
    name: &str,
    dynamic: bool,
) -> windows::core::Result<ID3D12PipelineState> {
    if !dynamic {
        return stream_pipeline(device, &mut stream, name, "mesh");
    }
    let mut flagged = with_dynamic_bias(stream);
    stream_pipeline(device, &mut flagged, name, "mesh")
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_D32_FLOAT;

    fn mesh(depth: i32, clamp: f32, slope: f32, targets: u32) -> GraphicsState {
        let mut g = GraphicsState::default();
        g.rasterizer.DepthBias = depth;
        g.rasterizer.DepthBiasClamp = clamp;
        g.rasterizer.SlopeScaledDepthBias = slope;
        g.targets.NumRenderTargets = targets;
        g.depth_format = DXGI_FORMAT_D32_FLOAT;
        g
    }

    fn key(g: &GraphicsState, root: &[u8], stages: &[&[u8]]) -> String {
        let (name, bias, made) = create(
            true,
            false,
            g,
            root,
            stages,
            g.describe(),
            |_, r, dynamic| {
                assert!(dynamic);
                assert_eq!(
                    (r.DepthBias, r.DepthBiasClamp, r.SlopeScaledDepthBias),
                    (0, 0.0, 0.0)
                );
                assert_eq!(r.CullMode, g.rasterizer.CullMode);
                Ok(())
            },
        );
        made.unwrap();
        assert_eq!(bias, Bias::for_mesh(g, false));
        name
    }

    #[test]
    fn dynamic_flag_is_one_aligned_stream_subobject() {
        type Raster = Sub<D3D12_RASTERIZER_DESC>;
        let raster: Raster = Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
            Default::default(),
        );
        let flagged = with_dynamic_bias(raster);
        assert_eq!(
            std::mem::offset_of!(Dynamic<Raster>, flags),
            size_of::<Raster>()
        );
        assert_eq!(size_of_val(&flagged), size_of::<Raster>() + 8);
        assert_eq!(flagged.flags.0, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_FLAGS);
        assert_eq!(
            flagged.flags.1,
            D3D12_PIPELINE_STATE_FLAG_DYNAMIC_DEPTH_BIAS
        );
    }

    #[test]
    fn only_bias_varies_within_a_dynamic_mesh_key() {
        for pixel in [b"ps".as_slice(), b"".as_slice()] {
            let stages: &[&[u8]] = &[b"ms", pixel];
            let a = mesh(0, 0.0, 0.0, 0);
            let b = mesh(12, 0.125, -0.25, 0);
            let k = key(&a, b"root", stages);
            assert_eq!(k, key(&b, b"root", stages));
            assert_ne!(a.describe(), b.describe());
            assert_ne!(
                k,
                blobs::name("mesh triangles", b"root", stages, a.describe())
            );
            assert_ne!(k, key(&b, b"root+places", stages));
            assert_ne!(k, key(&b, b"root", &[b"ms2", pixel]));
            assert_ne!(k, key(&b, b"root", &[b"ms", b"ps2"]));
            let mut other = mesh(12, 0.125, -0.25, 0);
            other.depth_bounds = true;
            assert_ne!(k, key(&other, b"root", stages));
            other.depth_bounds = false;
            other.rasterizer.CullMode = D3D12_CULL_MODE_FRONT;
            assert_ne!(k, key(&other, b"root", stages));
            other.rasterizer.CullMode = a.rasterizer.CullMode;
            other.sample_mask = 1;
            assert_ne!(k, key(&other, b"root", stages));
        }
    }

    #[test]
    fn disabled_unsupported_and_ineligible_pipelines_stay_static() {
        assert!(!available(false, || panic!(
            "no list probe without OPTIONS16"
        )));
        assert!(!available(true, || false));
        assert!(available(true, || true));
        for value in [
            None,
            Some(""),
            Some("auto"),
            Some(" AUTO "),
            Some("1"),
            Some("on"),
            Some("true"),
        ] {
            assert!(requested(value), "{value:?}");
        }
        for value in ["0", "off", "false", "invalid"] {
            assert!(!requested(Some(value)), "{value}");
        }
        for (enabled, quad, g) in [
            (false, false, mesh(1, 2.0, 3.0, 0)),
            (true, true, mesh(1, 2.0, 3.0, 0)),
            (true, false, mesh(1, 0.0, 1.0, 2)),
            (true, false, mesh(0, 0.003, 2.265625, 2)),
            (true, false, mesh(1, 2.0, 3.0, 6)),
            (true, false, mesh(16_777_217, 0.0, 0.0, 0)),
            (true, false, mesh(i32::MAX, 0.0, 0.0, 0)),
            (true, false, mesh(0, f32::NAN, 0.0, 0)),
            (true, false, mesh(0, 0.0, f32::INFINITY, 0)),
        ] {
            let state = if quad {
                format!("{} quad mask", g.describe())
            } else {
                g.describe().into()
            };
            let (name, bias, result) =
                create(enabled, quad, &g, b"r", &[], &state, |_, r, dynamic| {
                    assert!(!dynamic);
                    assert_eq!(r.DepthBias, g.rasterizer.DepthBias);
                    assert_eq!(
                        r.DepthBiasClamp.to_bits(),
                        g.rasterizer.DepthBiasClamp.to_bits()
                    );
                    assert_eq!(
                        r.SlopeScaledDepthBias.to_bits(),
                        g.rasterizer.SlopeScaledDepthBias.to_bits()
                    );
                    Ok(())
                });
            result.unwrap();
            assert!(bias.is_none());
            assert_eq!(name, blobs::name("mesh triangles", b"r", &[], &state));
        }
    }

    #[test]
    fn refusal_retries_original_static_descriptor_and_name() {
        let g = mesh(9, 0.25, 2.0, 0);
        let mut attempts = Vec::new();
        let (actual, bias, result) =
            create(true, false, &g, b"r", &[], g.describe(), |_, r, dynamic| {
                attempts.push((dynamic, r.DepthBias));
                if dynamic {
                    Err(windows::core::Error::empty())
                } else {
                    Ok(42)
                }
            });
        assert_eq!(result.unwrap(), 42);
        assert!(bias.is_none());
        assert_eq!(attempts, [(true, 0), (false, 9)]);
        assert_eq!(
            actual,
            blobs::name("mesh triangles", b"r", &[], g.describe())
        );
    }

    #[test]
    fn consecutive_draws_restore_bias_even_when_the_pso_does_not_change() {
        let a = Bias::for_mesh(&mesh(-3, 0.5, 1.75, 0), false).unwrap();
        let b = Bias::for_mesh(&mesh(7, -0.25, 1.0, 0), false).unwrap();
        let zero = Bias::for_mesh(&mesh(0, 0.0, 0.0, 0), false).unwrap();
        let mut last = None;
        let mut sent = Vec::new();
        for (bias, assigned) in [
            (a, true),
            (a, false),
            (b, false),
            (a, false),
            (zero, false),
            // New list, a foreign PSO, and an indirect clamp all require
            // reassignment even when returning to the same logical bias.
            (zero, true),
            (a, true),
            (a, true),
        ] {
            bias.bind(&mut last, assigned, |d, c, s| sent.push([d, c, s]));
        }
        assert_eq!(
            sent,
            [
                [-3.0, 0.5, 1.75],
                [7.0, -0.25, 1.0],
                [-3.0, 0.5, 1.75],
                [0.0; 3],
                [0.0; 3],
                [-3.0, 0.5, 1.75],
                [-3.0, 0.5, 1.75],
            ]
        );
    }
}
