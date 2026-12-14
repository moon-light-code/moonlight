//! Run alone with DXC set to dxc.exe and the default dynamic bias mode.
//! For the packaged runtime, export the same two symbols as the application
//! at link time and put D3D12 next to the test exe. See shader-preparation.md.
//! No game shaders, title storage, or persistent Vodka cache are involved.

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use super::super::{GraphicsState, HostPipeline, RectMode, mesh_pipeline, root_signature};
use crate::host::transition;

// Regular test builds use the system loader. Only the explicit link flags in
// the hardware test recipe expose these symbols to D3D12.
#[cfg(target_env = "msvc")]
#[path = "../../../../apps/larp/src/agility.rs"]
mod agility;

const WIDTH: u32 = 112;
const HEIGHT: u32 = 16;
const BIASES: [(i32, f32, f32); 5] = [
    (0, 0.003, 2.265625),
    (-65536, -0.0078125, -1.0),
    (0, 0.0, 0.0),
    (0, 0.0, -1.0),
    (65536, 0.0, 0.0),
];

fn compile(entry: &str, profile: &str) -> Vec<u8> {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/pipeline/mesh_bias_test.hlsl");
    let dir = std::env::temp_dir().join(format!("vodka-bias-test-{}-{entry}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("shader.dxil");
    let result = Command::new(std::env::var_os("DXC").unwrap_or_else(|| "dxc.exe".into()))
        .args(["-T", profile, "-E", entry, "-Fo"])
        .arg(&file)
        .arg(source)
        .output();
    let bytes = std::fs::read(&file);
    let _ = std::fs::remove_file(&file);
    std::fs::remove_dir(&dir).unwrap();
    let output = result.expect("set DXC to a local x64 dxc.exe");
    assert!(
        output.status.success(),
        "DXC: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    bytes.unwrap()
}

fn resource(
    device: &ID3D12Device,
    heap: D3D12_HEAP_TYPE,
    desc: D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> windows::core::Result<ID3D12Resource> {
    let mut result = None;
    // SAFETY: the descriptors and output are live until creation completes.
    unsafe {
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES {
                Type: heap,
                ..Default::default()
            },
            D3D12_HEAP_FLAG_NONE,
            &desc,
            state,
            None,
            &mut result,
        )?;
    }
    result.ok_or_else(windows::core::Error::empty)
}

fn pixels((buffer, at): (ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)) -> Vec<u32> {
    let row = at.Footprint.RowPitch as usize;
    let width = WIDTH as usize;
    assert_eq!((at.Footprint.Width, at.Footprint.Height), (WIDTH, HEIGHT));
    assert!(row >= width * 4);
    let mut pixels = Vec::new();
    // SAFETY: execute completed and each mapped row covers WIDTH 32-bit
    // values. Skip padding and unmap only after copying out the data.
    unsafe {
        assert!(
            buffer.GetDesc().Width
                >= at.Offset + (u64::from(HEIGHT) - 1) * row as u64 + u64::from(WIDTH) * 4
        );
        let mut data = std::ptr::null_mut();
        buffer.Map(0, None, Some(&mut data)).unwrap();
        assert!(!data.is_null());
        for y in 0..HEIGHT as usize {
            let start = data.cast::<u8>().add(at.Offset as usize + y * row);
            pixels.extend_from_slice(std::slice::from_raw_parts(start.cast::<u32>(), width));
        }
        buffer.Unmap(0, Some(&D3D12_RANGE::default()));
    }
    pixels
}

#[test]
#[ignore = "requires DXC and a D3D12 mesh GPU with dynamic depth bias"]
fn dynamic_mesh_bias_matches_static_pixels() -> windows::core::Result<()> {
    let host = crate::host::offline_host().expect("hardware host");
    assert!(
        host.mesh_shaders() && host.dynamic_mesh_bias,
        "mesh, OPTIONS16 and list9 required"
    );
    let device = &host.device;
    let (root, root_bytes) = root_signature(device, &[], &[], D3D12_ROOT_SIGNATURE_FLAG_NONE)?;
    let ms = compile("mesh_main", "ms_6_6");
    let ps = compile("pixel_main", "ps_6_6");
    let depth_ps = compile("depth_main", "ps_6_6");
    let texture = |format, flags, state| {
        resource(
            device,
            D3D12_HEAP_TYPE_DEFAULT,
            D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(WIDTH),
                Height: HEIGHT,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: flags,
                ..Default::default()
            },
            state,
        )
    };
    let rt = D3D12_RESOURCE_STATE_RENDER_TARGET;
    let ds = D3D12_RESOURCE_STATE_DEPTH_WRITE;
    let depth = texture(
        DXGI_FORMAT_D32_FLOAT,
        D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
        ds,
    )?;
    let color = || {
        texture(
            DXGI_FORMAT_R32_FLOAT,
            D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            rt,
        )
    };
    let colors = [color()?, color()?];
    let args = resource(
        device,
        D3D12_HEAP_TYPE_UPLOAD,
        D3D12_RESOURCE_DESC {
            Flags: D3D12_RESOURCE_FLAG_NONE,
            ..crate::poolheap::buffer_desc(12)
        },
        D3D12_RESOURCE_STATE_GENERIC_READ,
    )?;
    let list = host.new_list()?;
    let mut state = crate::draw::State::default();
    // SAFETY: the upload holds one mesh dispatch. PSOs, heaps, buffers,
    // textures and signature all outlive the blocking direct queue submission.
    unsafe {
        let mut data = std::ptr::null_mut();
        args.Map(0, Some(&D3D12_RANGE::default()), Some(&mut data))?;
        data.cast::<[u32; 3]>().write_unaligned([1, 1, 1]);
        args.Unmap(0, None);
        let argument = D3D12_INDIRECT_ARGUMENT_DESC {
            Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH,
            ..Default::default()
        };
        let mut sig: Option<ID3D12CommandSignature> = None;
        device.CreateCommandSignature(
            &D3D12_COMMAND_SIGNATURE_DESC {
                ByteStride: 12,
                NumArgumentDescs: 1,
                pArgumentDescs: &argument,
                NodeMask: 0,
            },
            None::<&ID3D12RootSignature>,
            &mut sig,
        )?;
        let sig = sig.unwrap();
        let heap = |kind, count| {
            device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: count,
                ..Default::default()
            })
        };
        let dsvs = heap(D3D12_DESCRIPTOR_HEAP_TYPE_DSV, 1)?;
        let dsv = dsvs.GetCPUDescriptorHandleForHeapStart();
        device.CreateDepthStencilView(&depth, None, dsv);
        let rtvs = heap(D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 2)?;
        let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) as usize;
        let rtv = |i: usize| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: rtvs.GetCPUDescriptorHandleForHeapStart().ptr + step * i,
        };
        for (i, target) in colors.iter().enumerate() {
            device.CreateRenderTargetView(target, None, rtv(i));
        }
        let mut first = true;
        // Cover depth-only passes both with and without a pixel shader.
        // Color passes must retain the original static PSOs even when the
        // device has opted in to dynamic bias.
        for (targets, pixel, bounds) in [
            (2, ps.as_slice(), false),
            (0, &[][..], false),
            (0, depth_ps.as_slice(), false),
            (0, depth_ps.as_slice(), true),
            (2, ps.as_slice(), true),
        ] {
            let depth_bounds = bounds && host.depth_bounds();
            let mut reference: Option<Vec<Vec<u32>>> = None;
            for enabled in [false, true] {
                let dynamic = enabled && targets == 0;
                // Use the production stream builder and reuse the same COM
                // pointer for every normalized logical PSO.
                let mut unique = HashMap::<String, ID3D12PipelineState>::new();
                let mut pipelines = Vec::new();
                for (constant, clamp, slope) in BIASES {
                    let mut g = GraphicsState::default();
                    g.targets.NumRenderTargets = targets;
                    g.targets.RTFormats[..targets as usize].fill(DXGI_FORMAT_R32_FLOAT);
                    g.depth_format = DXGI_FORMAT_D32_FLOAT;
                    g.depth.DepthFunc = D3D12_COMPARISON_FUNC_ALWAYS;
                    g.depth_bounds = depth_bounds;
                    g.rasterizer.CullMode = D3D12_CULL_MODE_NONE;
                    g.rasterizer.DepthBias = constant;
                    g.rasterizer.DepthBiasClamp = clamp;
                    g.rasterizer.SlopeScaledDepthBias = slope;
                    let code = |bytes: &[u8]| {
                        if bytes.is_empty() {
                            D3D12_SHADER_BYTECODE::default()
                        } else {
                            D3D12_SHADER_BYTECODE {
                                pShaderBytecode: bytes.as_ptr().cast(),
                                BytecodeLength: bytes.len(),
                            }
                        }
                    };
                    let (_, mesh_bias, made) = super::create(
                        enabled,
                        false,
                        &g,
                        &root_bytes,
                        &[&ms, pixel],
                        g.describe(),
                        |name, raster, flagged| {
                            if let Some(pso) = unique.get(name) {
                                return Ok(pso.clone());
                            }
                            let pso = mesh_pipeline(
                                device,
                                &root,
                                code(&ms),
                                code(pixel),
                                &g,
                                u32::MAX,
                                depth_bounds,
                                name,
                                raster,
                                flagged,
                            )?;
                            unique.insert(name.to_owned(), pso.clone());
                            Ok(pso)
                        },
                    );
                    let pso = made?;
                    assert_eq!(mesh_bias.is_some(), dynamic, "unexpected bias mode");
                    pipelines.push(HostPipeline {
                        bind_trace: None,
                        compute: false,
                        mesh: true,
                        mesh_bias,
                        pso_unk: pso.cast().ok(),
                        root_unk: root.cast().ok(),
                        pso,
                        root: root.clone(),
                        stages: Vec::new(),
                        slots: 0,
                        inputs: std::sync::Arc::from([]),
                        input_ranges: [(0, 0); 32],
                        rects: RectMode::None,
                        name: "depth bias fixture".into(),
                        state: String::new(),
                        samples: 1,
                        sample_mask: u32::MAX,
                        quad_stage: false,
                        card_name: Default::default(),
                        group_base: None,
                    });
                }
                assert_eq!(unique.len(), if dynamic { 1 } else { BIASES.len() });
                for indirect in [false, true, false] {
                    if !first {
                        list.reset();
                        state.clear();
                    }
                    first = false;
                    let l = &list.list;
                    let base = rtv(0);
                    let rtvs = (targets != 0).then_some(&raw const base);
                    l.OMSetRenderTargets(targets, rtvs, true, Some(&dsv));
                    l.ClearDepthStencilView(dsv, D3D12_CLEAR_FLAG_DEPTH, 1.0, 0, None);
                    for i in 0..targets as usize {
                        l.ClearRenderTargetView(rtv(i), &[0.0; 4], None);
                    }
                    l.RSSetViewports(&[D3D12_VIEWPORT {
                        Width: WIDTH as f32,
                        Height: HEIGHT as f32,
                        MaxDepth: 1.0,
                        ..Default::default()
                    }]);
                    if depth_bounds {
                        list.list7.OMSetDepthBounds(0.0, 1.0);
                    }
                    for (strip, index) in [0, 1, 0, 2, 3, 0, 4].into_iter().enumerate() {
                        let left = strip as i32 * 16;
                        l.RSSetScissorRects(&[RECT {
                            left,
                            right: left + 16,
                            top: 0,
                            bottom: HEIGHT as i32,
                        }]);
                        assert!(state.bind(&list, &pipelines[index], false));
                        if indirect {
                            l.ExecuteIndirect(&sig, 1, &args, 0, None::<&ID3D12Resource>, 0);
                        } else {
                            list.list7.DispatchMesh(1, 1, 1);
                        }
                    }
                    state.flush_kept(&list);
                    l.OMSetRenderTargets(0, None, false, None);
                    let copy = D3D12_RESOURCE_STATE_COPY_SOURCE;
                    let mut reads = Vec::new();
                    for (texture, before) in std::iter::once((&depth, ds))
                        .chain(colors.iter().take(targets as usize).map(|c| (c, rt)))
                    {
                        l.ResourceBarrier(&[transition(texture, before, copy)]);
                        reads
                            .push(crate::capture::read_back(device, l, texture).expect("readback"));
                        l.ResourceBarrier(&[transition(texture, copy, before)]);
                    }
                    list.note_gpu_work();
                    list.close();
                    host.execute(&[&list]);
                    device.GetDeviceRemovedReason()?;
                    let output: Vec<_> = reads.into_iter().map(pixels).collect();
                    // The slope is along Y only, so each strip is an
                    // independent check against its neighbours at equal Y.
                    let sample = |x: usize| f32::from_bits(output[0][8 * WIDTH as usize + x]);
                    assert_eq!(
                        sample(8),
                        sample(40),
                        "first draw, targets={targets}, dynamic={dynamic}, indirect={indirect}"
                    );
                    assert_eq!(sample(8), sample(88));
                    assert!(
                        sample(104) > sample(8)
                            && sample(8) > sample(56)
                            && sample(56) > sample(24)
                            && sample(24) > sample(72)
                    );
                    for plane in &output {
                        assert!(
                            plane
                                .iter()
                                .all(|&v| (0.0..1.0).contains(&f32::from_bits(v)) && v != 0)
                        );
                    }
                    if let Some(expected) = &reference {
                        for (n, (a, b)) in expected.iter().zip(&output).enumerate() {
                            let different = a.iter().zip(b).filter(|(x, y)| x != y).count();
                            assert_eq!(
                                different, 0,
                                "target {n}, dynamic={dynamic}, indirect={indirect}"
                            );
                        }
                    } else {
                        reference = Some(output);
                    }
                    eprintln!(
                        "targets={targets} bounds={depth_bounds} enabled={enabled} dynamic={dynamic} indirect={indirect} OK"
                    );
                }
            }
        }
    }
    list.release();
    Ok(())
}
