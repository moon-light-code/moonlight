//! Offline checks pair a resolved shader with a synthetic partner. The
//! resulting PSO is reusable for that check only, never as a gameplay PSO.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use larp_shader::HwStage;
use larp_shader::emit::{HostShader, host::Host};
use windows::Win32::Graphics::Direct3D12::ID3D12PipelineState;

use super::{blobs, samplers};
use crate::shader_cache::{offline_warp, shader_body};

#[derive(Default)]
pub struct PreparedPipelines {
    checked: Mutex<HashMap<String, Arc<Mutex<bool>>>>,
    shared: AtomicU64,
}

fn name(shader: &HostShader, partner: Option<&HostShader>, places: &[u8]) -> String {
    // Include the actual replacement, static samplers and root bindings,
    // not just the container hash. Separate domain from every gameplay key.
    let partner = partner.map(shader_body).unwrap_or_default();
    blobs::name(
        "offline-check-v1",
        &shader_body(shader),
        &[&partner, places],
        "",
    )
}

impl PreparedPipelines {
    fn once(&self, key: &str, check: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        let entry = {
            let mut checks = self.checked.lock().unwrap_or_else(|e| e.into_inner());
            checks.entry(key.to_owned()).or_default().clone()
        };
        // Other workers can submit unrelated pipelines during this call.
        // A rejection (or unwind) leaves the next occurrence free to retry.
        let mut success = entry.lock().unwrap_or_else(|e| e.into_inner());
        if *success {
            self.shared.fetch_add(1, Relaxed);
        } else {
            check()?;
            *success = true;
        }
        Ok(())
    }

    /// Reuse a successful check for identical inputs on this run's device.
    /// Always ask D3D12 to validate a persistent blob and retry fresh on
    /// rejection. WARP and capture sessions keep their direct validation.
    pub fn check(
        &self,
        device: &Host,
        shader: &HostShader,
        partner: Option<&HostShader>,
        create: impl Fn(&Host) -> Result<ID3D12PipelineState, String>,
    ) -> Result<(), String> {
        if offline_warp() || crate::pix::capturing() {
            return create(device).map(drop);
        }
        // NVIDIA embeds device-table indices in the cached PSO. Follow
        // gameplay's ordering even for a previously unseen static sampler.
        let mut places = samplers::places(&device.device, &shader.static_samplers);
        if let Some(stub) = partner {
            places.extend(samplers::places(&device.device, &stub.static_samplers));
        }
        let run_only = samplers::take_run_own();
        let key = name(shader, partner, &places);
        self.once(&key, || {
            if run_only {
                return create(device).map(drop);
            }
            let kind = match shader.stage {
                HwStage::Cs => "compute",
                HwStage::Ms => "mesh",
                _ => "graphics",
            };
            blobs::waits_for_room();
            blobs::pipeline(&key, kind, |attempt| {
                let cached = attempt.cached.map(|b| device.with_cached_blob(b.to_vec()));
                create(cached.as_ref().unwrap_or(device))
                    .map_err(|e| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, e))
            })
            .map(drop)
            .map_err(|e| e.to_string())
        })
    }

    /// Offline preparation owns the process. Drain only blob writes, leaving
    /// the title's creation list and warm manifest untouched.
    pub fn finish(&self) -> (u64, u64, u64) {
        blobs::end();
        (
            self.shared.load(Relaxed),
            blobs::LOADED.load(Relaxed),
            blobs::MADE.load(Relaxed),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use larp_shader::emit::host::stub_ps;

    #[test]
    fn different_bytecode_bindings_or_partner_never_share_a_check() {
        let shader = stub_ps();
        let original = name(&shader, None, &[]);
        assert_ne!(original, name(&shader, None, &[1]));
        let mut other = shader.clone();
        other.root_srvs.push(3);
        assert_ne!(original, name(&other, None, &[]));
        other = shader.clone();
        other.dxil.push(0);
        assert_ne!(original, name(&other, None, &[]));
        assert_ne!(original, name(&shader, Some(&shader), &[]));
        assert_ne!(
            name(&shader, Some(&shader), &[]),
            name(&shader, Some(&other), &[])
        );
    }

    #[test]
    fn only_one_successful_creation_even_with_concurrent_duplicates() {
        let checks = PreparedPipelines::default();
        assert!(checks.once("key", || Err("refused".into())).is_err());
        let calls = AtomicU64::new(0);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    checks
                        .once("key", || {
                            calls.fetch_add(1, Relaxed);
                            Ok(())
                        })
                        .unwrap();
                });
            }
        });
        assert_eq!(calls.load(Relaxed), 1);
        assert_eq!(checks.shared.load(Relaxed), 7);
    }
}
