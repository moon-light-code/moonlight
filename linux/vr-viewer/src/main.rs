//! vr-viewer: shows vodka's `LARP_VR` frames in an OpenXR headset and writes the head pose back.
//!
//! vodka (under Wine) writes each frame's two eyes, side by side, to a shared file (`/dev/shm/larp-vr`, or the
//! first argument; the layout is `larp-gpu/src/stereo.rs`'s): a header, the head pose this viewer writes at 64,
//! and two frame slots from 4096. This viewer is a native OpenXR app on the runtime (WiVRn: set
//! `XR_RUNTIME_JSON` to its `openxr_wivrn.json`): each eye's picture goes to a swapchain of its own and is shown
//! as a quad locked to the head, as large as the title's field of view (`VR_SCALE` makes it larger or smaller);
//! the head's yaw and pitch go back to vodka, which turns the title's camera by them.

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::time::{Duration, Instant};

use ash::vk::{self, Handle};
use openxr as xr;

const MAGIC: u32 = 0x3152_564C;
const HEADER: u64 = 4096;
const POSE_AT: u64 = 64;

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn f32_at(b: &[u8], at: usize) -> f32 {
    f32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

/// The shared file, once vodka has made it.
fn open_link(path: &str) -> (File, u32, u32) {
    let mut said = false;
    loop {
        if let Ok(f) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
        {
            let mut h = [0u8; 16];
            if f.read_exact_at(&mut h, 0).is_ok() && u32_at(&h, 0) == MAGIC {
                let (w, hgt) = (u32_at(&h, 8), u32_at(&h, 12));
                if w > 0 && hgt > 0 {
                    eprintln!("vr-viewer: link {path}: eyes {w}x{hgt}");
                    return (f, w, hgt);
                }
            }
        }
        if !said {
            eprintln!(
                "vr-viewer: waiting for vodka's link at {path} (start vodka with LARP_VR=sbs)"
            );
            said = true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Yaw (left positive), pitch (up positive), roll of an OpenXR orientation (Y up, looking down -Z).
fn angles(q: xr::Quaternionf) -> (f32, f32, f32) {
    let (x, y, z, w) = (q.x, q.y, q.z, q.w);
    // The forward vector -Z rotated by q.
    let fx = -(2.0 * (x * z + w * y));
    let fy = -(2.0 * (y * z - w * x));
    let fz = -(1.0 - 2.0 * (x * x + y * y));
    let yaw = (-fx).atan2(-fz);
    let pitch = fy.clamp(-1.0, 1.0).asin();
    let roll = (2.0 * (w * z + x * y)).atan2(1.0 - 2.0 * (y * y + z * z));
    (yaw, pitch, roll)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/dev/shm/larp-vr".into());
    let env = |name: &str, default: f32| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(default)
    };
    // Size of the picture (1: the title's own field of view), smoothing of the head's turn sent to vodka
    // (time constant in seconds, 0: none), a dead zone for tremor (degrees), and a manual vertical shift
    // of the picture (degrees, positive up) on top of the automatic centring.
    let scale = env("VR_SCALE", 1.0);
    let smooth = env("VR_SMOOTH", 0.06).max(0.0);
    let deadzone = env("VR_DEADZONE", 0.15).max(0.0).to_radians();
    let offset = env("VR_OFFSET", 0.0).to_radians();
    // How the picture is sized: `height` (default) fills the eyes' visible height, whatever the game
    // camera's field of view (the sides may go past the edge of view); `width` fits it inside their
    // visible width (all of it seen, some black above and below); `game` keeps the camera's own angle 1:1.
    let fit = std::env::var("VR_FIT")
        .unwrap_or_else(|_| "height".into())
        .to_ascii_lowercase();
    eprintln!("vr-viewer: VR_FIT {fit}");
    eprintln!("vr-viewer: VR_SCALE {scale}, VR_SMOOTH {smooth} s, VR_DEADZONE {:.2} deg, VR_OFFSET {:.1} deg", deadzone.to_degrees(), offset.to_degrees());
    let (link, eye_w, eye_h) = open_link(&path);

    // OpenXR with Vulkan.
    // The distro ships only the versioned loader (libopenxr_loader.so.1), not the dev symlink.
    let entry = unsafe {
        xr::Entry::load_from(std::path::Path::new("libopenxr_loader.so.1"))
            .or_else(|_| xr::Entry::load())?
    };
    let available = entry.enumerate_extensions()?;
    if !available.khr_vulkan_enable2 {
        return Err("the OpenXR runtime has no XR_KHR_vulkan_enable2".into());
    }
    let mut enabled = xr::ExtensionSet::default();
    enabled.khr_vulkan_enable2 = true;
    let instance = entry.create_instance(
        &xr::ApplicationInfo {
            application_name: "larp-vr-viewer",
            application_version: 1,
            engine_name: "larp-vr",
            engine_version: 1,
            api_version: xr::Version::new(1, 0, 0),
        },
        &enabled,
        &[],
    )?;
    let props = instance.properties()?;
    eprintln!(
        "vr-viewer: runtime {} {}",
        props.runtime_name, props.runtime_version
    );
    let system = instance.system(xr::FormFactor::HEAD_MOUNTED_DISPLAY)?;
    let _reqs = instance.graphics_requirements::<xr::Vulkan>(system)?;

    let vk_entry = unsafe { ash::Entry::load()? };
    let app = vk::ApplicationInfo::default().api_version(vk::make_api_version(0, 1, 1, 0));
    let get_proc = vk_entry.static_fn().get_instance_proc_addr;
    let vk_instance = unsafe {
        let raw = instance
            .create_vulkan_instance(
                system,
                std::mem::transmute(get_proc),
                &vk::InstanceCreateInfo::default().application_info(&app) as *const _ as *const _,
            )?
            .map_err(vk::Result::from_raw)?;
        ash::Instance::load(vk_entry.static_fn(), vk::Instance::from_raw(raw as _))
    };
    let phys = vk::PhysicalDevice::from_raw(unsafe {
        instance.vulkan_graphics_device(system, vk_instance.handle().as_raw() as _)?
    } as _);
    let family = unsafe { vk_instance.get_physical_device_queue_family_properties(phys) }
        .iter()
        .position(|p| p.queue_flags.contains(vk::QueueFlags::GRAPHICS))
        .ok_or("no graphics queue")? as u32;
    let prio = [1.0f32];
    let queues = [vk::DeviceQueueCreateInfo::default()
        .queue_family_index(family)
        .queue_priorities(&prio)];
    let device = unsafe {
        let raw = instance
            .create_vulkan_device(
                system,
                std::mem::transmute(get_proc),
                phys.as_raw() as _,
                &vk::DeviceCreateInfo::default().queue_create_infos(&queues) as *const _
                    as *const _,
            )?
            .map_err(vk::Result::from_raw)?;
        ash::Device::load(vk_instance.fp_v1_0(), vk::Device::from_raw(raw as _))
    };
    let queue = unsafe { device.get_device_queue(family, 0) };

    let (session, mut waiter, mut stream) = unsafe {
        instance.create_session::<xr::Vulkan>(
            system,
            &xr::vulkan::SessionCreateInfo {
                instance: vk_instance.handle().as_raw() as _,
                physical_device: phys.as_raw() as _,
                device: device.handle().as_raw() as _,
                queue_family_index: family,
                queue_index: 0,
            },
        )?
    };
    let view_space =
        session.create_reference_space(xr::ReferenceSpaceType::VIEW, xr::Posef::IDENTITY)?;
    let local_space =
        session.create_reference_space(xr::ReferenceSpaceType::LOCAL, xr::Posef::IDENTITY)?;

    // One swapchain per eye, sRGB (vodka writes sRGB-encoded bytes).
    let formats = session.enumerate_swapchain_formats()?;
    let srgb = vk::Format::R8G8B8A8_SRGB.as_raw() as u32;
    let format = if formats.contains(&srgb) {
        srgb
    } else {
        vk::Format::R8G8B8A8_UNORM.as_raw() as u32
    };
    let make = || {
        session.create_swapchain(&xr::SwapchainCreateInfo {
            create_flags: xr::SwapchainCreateFlags::EMPTY,
            usage_flags: xr::SwapchainUsageFlags::COLOR_ATTACHMENT
                | xr::SwapchainUsageFlags::TRANSFER_DST,
            format,
            sample_count: 1,
            width: eye_w,
            height: eye_h,
            face_count: 1,
            array_size: 1,
            mip_count: 1,
        })
    };
    let mut chains = [make()?, make()?];
    let images: Vec<Vec<vk::Image>> = chains
        .iter()
        .map(|c| {
            c.enumerate_images()
                .map(|v| v.into_iter().map(vk::Image::from_raw).collect())
        })
        .collect::<Result<_, _>>()?;

    // A staging buffer the size of one frame (both eyes, rows packed).
    let frame_bytes = u64::from(eye_w) * 2 * 4 * u64::from(eye_h);
    let (staging, memory, mapped) = unsafe {
        let buf = device.create_buffer(
            &vk::BufferCreateInfo::default()
                .size(frame_bytes)
                .usage(vk::BufferUsageFlags::TRANSFER_SRC),
            None,
        )?;
        let req = device.get_buffer_memory_requirements(buf);
        let mem_props = vk_instance.get_physical_device_memory_properties(phys);
        let want = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let kind = (0..mem_props.memory_type_count)
            .find(|&i| {
                req.memory_type_bits & (1 << i) != 0
                    && mem_props.memory_types[i as usize]
                        .property_flags
                        .contains(want)
            })
            .ok_or("no host-visible memory")?;
        let mem = device.allocate_memory(
            &vk::MemoryAllocateInfo::default()
                .allocation_size(req.size)
                .memory_type_index(kind),
            None,
        )?;
        device.bind_buffer_memory(buf, mem, 0)?;
        let p = device.map_memory(mem, 0, frame_bytes, vk::MemoryMapFlags::empty())? as *mut u8;
        (buf, mem, p)
    };
    let _ = memory;
    let pool = unsafe {
        device.create_command_pool(
            &vk::CommandPoolCreateInfo::default()
                .queue_family_index(family)
                .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
            None,
        )?
    };
    let cmd = unsafe {
        device.allocate_command_buffers(
            &vk::CommandBufferAllocateInfo::default()
                .command_pool(pool)
                .command_buffer_count(1),
        )?[0]
    };
    let fence = unsafe { device.create_fence(&vk::FenceCreateInfo::default(), None)? };

    let mut running = false;
    let mut shown_seq = 0u64;
    let mut pose_seq = 0u64;
    let mut uploaded = false;
    let mut fov = 32f32.to_radians();
    // The head's turn as sent: smoothed yaw and pitch, and when.
    let mut sent: Option<(f32, f32, Instant)> = None;
    // The vertical centre of what the eyes see (radians, negative below the lens axis).
    let mut centre = 0f32;
    // The eyes' visible vertical and horizontal spans (radians), once the runtime says them.
    let mut span = (0f32, 0f32);
    let mut aspect = 16.0 / 9.0;
    let mut frames = 0u64;
    let mut last_report = Instant::now();
    let mut buf = xr::EventDataBuffer::new();
    'main: loop {
        while let Some(event) = instance.poll_event(&mut buf)? {
            match event {
                xr::Event::SessionStateChanged(e) => {
                    eprintln!("vr-viewer: session {:?}", e.state());
                    match e.state() {
                        xr::SessionState::READY => {
                            session.begin(xr::ViewConfigurationType::PRIMARY_STEREO)?;
                            running = true;
                        }
                        xr::SessionState::STOPPING => {
                            session.end()?;
                            running = false;
                        }
                        xr::SessionState::EXITING | xr::SessionState::LOSS_PENDING => break 'main,
                        _ => {}
                    }
                }
                xr::Event::InstanceLossPending(_) => break 'main,
                _ => {}
            }
        }
        if !running {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        let state = waiter.wait()?;
        stream.begin()?;

        // The head, back to vodka.
        if let Ok(loc) = view_space.locate(&local_space, state.predicted_display_time) {
            if loc
                .location_flags
                .contains(xr::SpaceLocationFlags::ORIENTATION_VALID)
            {
                let (yaw, pitch, roll) = angles(loc.pose.orientation);
                let now = Instant::now();
                let (yaw, pitch) = match sent {
                    None => (yaw, pitch),
                    Some((sy, sp, at)) => {
                        let wrap = |a: f32| {
                            let mut a = a;
                            while a > std::f32::consts::PI {
                                a -= std::f32::consts::TAU;
                            }
                            while a < -std::f32::consts::PI {
                                a += std::f32::consts::TAU;
                            }
                            a
                        };
                        let (dy, dp) = (wrap(yaw - sy), pitch - sp);
                        // Tremor stays out; a real turn goes through, smoothed with time constant `smooth`.
                        let k = if smooth > 0.0 {
                            1.0 - (-(now - at).as_secs_f32() / smooth).exp()
                        } else {
                            1.0
                        };
                        let step = |d: f32| {
                            if d.abs() < deadzone {
                                0.0
                            } else {
                                (d - deadzone * d.signum()) * k
                            }
                        };
                        (wrap(sy + step(dy)), sp + step(dp))
                    }
                };
                sent = Some((yaw, pitch, now));
                pose_seq += 1;
                let mut p = Vec::with_capacity(20);
                p.extend_from_slice(&pose_seq.to_le_bytes());
                for v in [yaw, pitch, roll] {
                    p.extend_from_slice(&v.to_le_bytes());
                }
                let _ = link.write_all_at(&p, POSE_AT);
            }
        }

        // A new frame from vodka, into the two swapchains.
        let mut head = [0u8; 36];
        if link.read_exact_at(&mut head, 0).is_ok() {
            let seq = u64::from_le_bytes(head[16..24].try_into().unwrap());
            let (f, a) = (f32_at(&head, 28), f32_at(&head, 32));
            if f > 0.05 && f < 3.0 {
                fov = f;
            }
            if a > 0.3 && a < 5.0 {
                aspect = a;
            }
            if seq != 0 && seq != shown_seq {
                let slot = u64::from(u32_at(&head, 24) & 1);
                // SAFETY: the mapped staging buffer is `frame_bytes` long.
                let dst = unsafe { std::slice::from_raw_parts_mut(mapped, frame_bytes as usize) };
                if link.read_exact_at(dst, HEADER + slot * frame_bytes).is_ok() {
                    shown_seq = seq;
                    unsafe {
                        upload(
                            &device,
                            queue,
                            cmd,
                            fence,
                            staging,
                            &mut chains,
                            &images,
                            eye_w,
                            eye_h,
                        )?
                    };
                    uploaded = true;
                    frames += 1;
                }
            }
        }

        if !state.should_render || !uploaded {
            stream.end(
                state.predicted_display_time,
                xr::EnvironmentBlendMode::OPAQUE,
                &[],
            )?;
            continue;
        }
        // Centre the picture where the eyes see best: the middle of their vertical field (the Quest's
        // lenses see further down than up, so the lens axis is not the middle).
        if let Ok((flags, views)) = session.locate_views(
            xr::ViewConfigurationType::PRIMARY_STEREO,
            state.predicted_display_time,
            &view_space,
        ) {
            // Only real fields of view: both angles on their own side of the axis, under 80 degrees.
            let sane = |v: &xr::View| {
                v.fov.angle_up > 0.1
                    && v.fov.angle_up < 1.4
                    && v.fov.angle_down < -0.1
                    && v.fov.angle_down > -1.4
            };
            if flags.contains(xr::ViewStateFlags::ORIENTATION_VALID)
                && !views.is_empty()
                && views.iter().all(sane)
            {
                let c: f32 = views
                    .iter()
                    .map(|v| (v.fov.angle_up + v.fov.angle_down) * 0.5)
                    .sum::<f32>()
                    / views.len() as f32;
                centre = c.clamp(-0.35, 0.35);
                let n = views.len() as f32;
                let tall = views
                    .iter()
                    .map(|v| v.fov.angle_up - v.fov.angle_down)
                    .sum::<f32>()
                    / n;
                let wide = views
                    .iter()
                    .map(|v| v.fov.angle_right - v.fov.angle_left)
                    .sum::<f32>()
                    / n;
                span = (tall, wide);
            }
        }
        let dist = 2.0f32;
        // The picture's angular height: the camera's own, or what the headset shows.
        let angle = match fit.as_str() {
            "game" => fov,
            "width" if span.1 > 0.3 => 2.0 * ((span.1 * 0.5).tan() / aspect).atan(),
            _ if span.0 > 0.3 => span.0,
            _ => fov,
        };
        let height = 2.0 * dist * (angle * 0.5).tan() * scale;
        let lift = dist * (centre + offset).tan();
        let width = height * aspect;
        let rect = xr::Rect2Di {
            offset: xr::Offset2Di { x: 0, y: 0 },
            extent: xr::Extent2Di {
                width: eye_w as i32,
                height: eye_h as i32,
            },
        };
        let pose = xr::Posef {
            orientation: xr::Quaternionf::IDENTITY,
            position: xr::Vector3f {
                x: 0.0,
                y: lift,
                z: -dist,
            },
        };
        let quad = |i: usize, eye| {
            xr::CompositionLayerQuad::new()
                .space(&view_space)
                .eye_visibility(eye)
                .sub_image(
                    xr::SwapchainSubImage::new()
                        .swapchain(&chains[i])
                        .image_rect(rect),
                )
                .pose(pose)
                .size(xr::Extent2Df { width, height })
        };
        let (left, right) = (
            quad(0, xr::EyeVisibility::LEFT),
            quad(1, xr::EyeVisibility::RIGHT),
        );
        stream.end(
            state.predicted_display_time,
            xr::EnvironmentBlendMode::OPAQUE,
            &[&left, &right],
        )?;
        if last_report.elapsed() > Duration::from_secs(5) {
            eprintln!(
                "vr-viewer: {:.1} frames/s from vodka, picture {:.0} deg high ({fit}), centred {:.1} deg, headset {:.0}x{:.0} deg, game fov {:.1} deg",
                frames as f64 / last_report.elapsed().as_secs_f64(),
                (2.0 * (height / (2.0 * dist)).atan()).to_degrees(),
                (centre + offset).to_degrees(),
                span.1.to_degrees(),
                span.0.to_degrees(),
                fov.to_degrees()
            );
            frames = 0;
            last_report = Instant::now();
        }
    }
    eprintln!("vr-viewer: session over");
    Ok(())
}

/// Copies the staging buffer's two halves into the two eyes' swapchain images.
#[allow(clippy::too_many_arguments)]
unsafe fn upload(
    device: &ash::Device,
    queue: vk::Queue,
    cmd: vk::CommandBuffer,
    fence: vk::Fence,
    staging: vk::Buffer,
    chains: &mut [xr::Swapchain<xr::Vulkan>; 2],
    images: &[Vec<vk::Image>],
    eye_w: u32,
    eye_h: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut index = [0usize; 2];
    for (i, chain) in chains.iter_mut().enumerate() {
        index[i] = chain.acquire_image()? as usize;
        chain.wait_image(xr::Duration::INFINITE)?;
    }
    let range = vk::ImageSubresourceRange::default()
        .aspect_mask(vk::ImageAspectFlags::COLOR)
        .level_count(1)
        .layer_count(1);
    device.reset_command_buffer(cmd, vk::CommandBufferResetFlags::empty())?;
    device.begin_command_buffer(
        cmd,
        &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
    )?;
    for eye in 0..2 {
        let image = images[eye][index[eye]];
        let to_dst = vk::ImageMemoryBarrier::default()
            .old_layout(vk::ImageLayout::UNDEFINED)
            .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
            .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)
            .image(image)
            .subresource_range(range);
        device.cmd_pipeline_barrier(
            cmd,
            vk::PipelineStageFlags::TOP_OF_PIPE,
            vk::PipelineStageFlags::TRANSFER,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[to_dst],
        );
        let region = vk::BufferImageCopy::default()
            .buffer_offset(u64::from(eye as u32 * eye_w * 4))
            .buffer_row_length(eye_w * 2)
            .buffer_image_height(eye_h)
            .image_subresource(
                vk::ImageSubresourceLayers::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .layer_count(1),
            )
            .image_extent(vk::Extent3D {
                width: eye_w,
                height: eye_h,
                depth: 1,
            });
        device.cmd_copy_buffer_to_image(
            cmd,
            staging,
            image,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            &[region],
        );
        let to_color = vk::ImageMemoryBarrier::default()
            .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
            .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
            .dst_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_READ)
            .image(image)
            .subresource_range(range);
        device.cmd_pipeline_barrier(
            cmd,
            vk::PipelineStageFlags::TRANSFER,
            vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[to_color],
        );
    }
    device.end_command_buffer(cmd)?;
    device.queue_submit(
        queue,
        &[vk::SubmitInfo::default().command_buffers(&[cmd])],
        fence,
    )?;
    device.wait_for_fences(&[fence], true, u64::MAX)?;
    device.reset_fences(&[fence])?;
    for chain in chains.iter_mut() {
        chain.release_image()?;
    }
    Ok(())
}
