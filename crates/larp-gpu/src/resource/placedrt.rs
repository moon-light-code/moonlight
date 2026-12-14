//! Isolated D3D12 clear/readback probe for #1533. Private heaps caused
//! artifacts in gameplay and must not replace committed render targets.
//! Adapted from Rudra's LarpCity #4573 (512cfb7a and d063ce6a).

use std::mem::ManuallyDrop;
use std::sync::Mutex;

use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM,
    DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_FORMAT_R10G10B10A2_UNORM,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{Interface, Result};

const FORMATS: [DXGI_FORMAT; 4] = [
    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM,
];

/// One default RTV and one clear must cover the entire texture. Only
/// accept color layouts we can restore on a direct queue.
fn eligible(d: &D3D12_RESOURCE_DESC, layout: u32) -> bool {
    let rt = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
    let uav = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && d.Width != 0 && d.Height != 0
        && d.DepthOrArraySize == 1 && d.MipLevels == 1
        && d.SampleDesc.Count == 1 && d.SampleDesc.Quality == 0
        && d.Layout == D3D12_TEXTURE_LAYOUT_UNKNOWN
        && (d.Flags == rt || d.Flags == (rt | uav))
        && FORMATS.contains(&d.Format)
        // Common, generic read, target, shader resource, copy source/dest,
        // or the corresponding direct queue layouts. UAV requires its flag.
        && (matches!(layout, 0..=2 | 6..=8 | 18..=19 | 21..=23)
            || (matches!(layout, 3 | 20) && d.Flags == (rt | uav)))
}

/// Both allocation queries must fit the dedicated non-MSAA heap. A
/// failed castable query must never silently use the smaller plain size.
fn heap_bytes(info: D3D12_RESOURCE_ALLOCATION_INFO) -> Option<u64> {
    const ALIGN: u64 = 64 << 10;
    if info.SizeInBytes == 0 || !info.Alignment.is_power_of_two() || info.Alignment > ALIGN {
        return None;
    }
    info.SizeInBytes.checked_next_multiple_of(ALIGN)
}

fn place(
    device: &ID3D12Device10,
    plain: &D3D12_RESOURCE_DESC,
    desc: &D3D12_RESOURCE_DESC1,
    layout: u32,
    clear: Option<*const D3D12_CLEAR_VALUE>,
    formats: &[DXGI_FORMAT],
) -> Result<(ID3D12Resource, ID3D12Heap)> {
    // SAFETY: the two descriptions name the same live texture parameters.
    let info = unsafe { device.GetResourceAllocationInfo(0, &[*plain]) };
    let mut size = heap_bytes(info).ok_or(E_INVALIDARG)?;
    if !formats.is_empty() {
        let device12: ID3D12Device12 = device.cast()?;
        let count = u32::try_from(formats.len()).map_err(|_| E_INVALIDARG)?;
        let list = formats.as_ptr();
        // SAFETY: one description with its one list of count formats.
        let castable = unsafe { device12.GetResourceAllocationInfo3(0, 1, desc, Some(&count), Some(&list), None) };
        size = size.max(heap_bytes(castable).ok_or(E_INVALIDARG)?);
    }
    let heap_desc = D3D12_HEAP_DESC {
        Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
        SizeInBytes: size,
        Alignment: 64 << 10,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES,
    };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: a fresh heap sized by the device for this texture.
    unsafe { device.CreateHeap(&heap_desc, &mut heap)? };
    let heap = heap.ok_or(E_FAIL)?;
    let mut texture: Option<ID3D12Resource> = None;
    // SAFETY: offset 0 is aligned. Same clear value, initial layout and
    // castable formats as the committed creation at the call site.
    unsafe {
        device.CreatePlacedResource2(
            &heap, 0, desc, D3D12_BARRIER_LAYOUT(layout as i32), clear,
            (!formats.is_empty()).then_some(formats), &mut texture,
        )?;
    }
    let texture = texture.ok_or(E_FAIL)?;
    const HOLD: windows::core::GUID = windows::core::GUID::from_u128(0x8156_9552_310b_41d2_8548_0cd5_b621_8052);
    // SAFETY: the texture must keep its heap until the host destroys it.
    unsafe { texture.SetPrivateDataInterface(&HOLD, &heap)? };
    Ok((texture, heap))
}

/// The queue, its auto-reset event and the one RTV live with the singleton
/// host device. On an uncertain submission this also keeps the texture
/// (and via its private data the heap) alive and never resets the allocator.
struct Init {
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList7,
    rtv: ID3D12DescriptorHeap,
    fence: ID3D12Fence,
    event: HANDLE,
    sent: u64,
    pending: Option<ID3D12Resource>,
}

// SAFETY: D3D12 objects are free-threaded. INIT serialises every use of
// the list, allocator and event, including the completion check.
unsafe impl Send for Init {}

fn completed(value: u64, sent: u64) -> bool {
    value != u64::MAX && value >= sent
}

impl Init {
    fn new(device: &ID3D12Device10) -> Result<Self> {
        let direct = D3D12_COMMAND_LIST_TYPE_DIRECT;
        // SAFETY: ordinary creations on the live host device. The process
        // lifetime event is created last, after all fallible COM calls.
        unsafe {
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(direct)?;
            let list: ID3D12GraphicsCommandList7 =
                device.CreateCommandList(0, direct, &allocator, None::<&ID3D12PipelineState>)?;
            list.Close()?;
            Ok(Self {
                queue: device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: direct, ..Default::default() })?,
                allocator, list,
                rtv: device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default()
                })?,
                fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                event: CreateEventW(None, false, false, None)?,
                sent: 0, pending: None,
            })
        }
    }

    fn clear(&mut self, device: &ID3D12Device10, texture: &ID3D12Resource, layout: u32) -> Result<()> {
        // Any failure, including a failed Close or cast, retires this queue.
        // SAFETY: the previous list must have completed before any reuse.
        if !completed(unsafe { self.fence.GetCompletedValue() }, self.sent) {
            return Err(E_FAIL.into());
        }
        // SAFETY: a single-subresource target, a private RTV and a list
        // whose allocator is idle. No other queue has seen this texture.
        unsafe {
            self.allocator.Reset()?;
            self.list.Reset(&self.allocator, None::<&ID3D12PipelineState>)?;
            let rtv = self.rtv.GetCPUDescriptorHandleForHeapStart();
            device.CreateRenderTargetView(texture, None, rtv);
            let target = D3D12_BARRIER_LAYOUT_RENDER_TARGET;
            let mut barrier = D3D12_TEXTURE_BARRIER {
                SyncBefore: D3D12_BARRIER_SYNC_NONE,
                AccessBefore: D3D12_BARRIER_ACCESS_NO_ACCESS,
                LayoutBefore: D3D12_BARRIER_LAYOUT_UNDEFINED,
                SyncAfter: D3D12_BARRIER_SYNC_RENDER_TARGET,
                AccessAfter: D3D12_BARRIER_ACCESS_RENDER_TARGET,
                LayoutAfter: target,
                pResource: ManuallyDrop::new(Some(texture.clone())),
                Subresources: D3D12_BARRIER_SUBRESOURCE_RANGE { IndexOrFirstMipLevel: u32::MAX, ..Default::default() },
                Flags: D3D12_TEXTURE_BARRIER_FLAG_DISCARD,
            };
            let group = |barrier: &D3D12_TEXTURE_BARRIER| D3D12_BARRIER_GROUP {
                Type: D3D12_BARRIER_TYPE_TEXTURE,
                NumBarriers: 1,
                Anonymous: D3D12_BARRIER_GROUP_0 { pTextureBarriers: barrier },
            };
            self.list.Barrier(&[group(&barrier)]);
            self.list.ClearRenderTargetView(rtv, &[0.0; 4], None);
            if layout != target.0 as u32 {
                barrier.SyncBefore = barrier.SyncAfter;
                barrier.AccessBefore = barrier.AccessAfter;
                barrier.LayoutBefore = target;
                barrier.SyncAfter = D3D12_BARRIER_SYNC_NONE;
                barrier.AccessAfter = D3D12_BARRIER_ACCESS_NO_ACCESS;
                barrier.LayoutAfter = D3D12_BARRIER_LAYOUT(layout as i32);
                barrier.Flags = Default::default();
                self.list.Barrier(&[group(&barrier)]);
            }
            drop(ManuallyDrop::into_inner(barrier.pResource));
            self.list.Close()?;
            let list: ID3D12CommandList = self.list.cast()?;
            self.pending = Some(texture.clone());
            self.queue.ExecuteCommandLists(&[Some(list)]);
            self.sent += 1;
            self.queue.Signal(&self.fence, self.sent)?;
            self.fence.SetEventOnCompletion(self.sent, self.event)?;
            if WaitForSingleObject(self.event, 10_000) != WAIT_OBJECT_0
                || !completed(self.fence.GetCompletedValue(), self.sent)
            {
                return Err(E_FAIL.into());
            }
        }
        self.pending = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC,
    };

    fn target(format: DXGI_FORMAT) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 64, Height: 32, DepthOrArraySize: 1, MipLevels: 1,
            Format: format, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        }
    }

    #[test]
    fn one_clear_must_cover_the_whole_color_target() {
        for format in FORMATS {
            let d = target(format);
            assert!(eligible(&d, 0));
            assert!(eligible(&d, 2));
            assert!(eligible(&d, 7));
            assert!(!eligible(&d, 3));
            assert!(!eligible(&d, 4));
            assert!(!eligible(&d, 24));
            assert!(!eligible(&d, u32::MAX));
            let uav = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
            assert!(eligible(&D3D12_RESOURCE_DESC { Flags: d.Flags | uav, ..d }, 3));
            for other in [
                D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE3D, ..d },
                D3D12_RESOURCE_DESC { SampleDesc: DXGI_SAMPLE_DESC { Count: 4, Quality: 0 }, ..d },
                D3D12_RESOURCE_DESC { DepthOrArraySize: 2, ..d },
                D3D12_RESOURCE_DESC { MipLevels: 0, ..d },
                D3D12_RESOURCE_DESC { MipLevels: 2, ..d },
                D3D12_RESOURCE_DESC { Flags: uav, ..d },
                D3D12_RESOURCE_DESC { Flags: d.Flags | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, ..d },
            ] {
                assert!(!eligible(&other, 0));
            }
        }
        for other in [DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R16G16B16A16_FLOAT] {
            assert!(!eligible(&target(other), 0));
        }
    }

    #[test]
    fn refuse_invalid_sizes_and_unconfirmed_fences() {
        let bytes = |size, alignment| heap_bytes(D3D12_RESOURCE_ALLOCATION_INFO { SizeInBytes: size, Alignment: alignment });
        assert_eq!(bytes(100_000, 4096), Some(131_072));
        assert_eq!(bytes(65_536, 65_536), Some(65_536));
        assert_eq!(bytes(u64::MAX, 65_536), None);
        assert_eq!(bytes(1, 0), None);
        assert_eq!(bytes(1, 4 << 20), None);
        assert!(!completed(8, 9));
        assert!(!completed(u64::MAX, 9));
        assert!(completed(9, 9));
    }

    #[test]
    #[ignore = "requires native NVIDIA D3D12, run separately with --exact"]
    fn private_color_targets_read_back_zero_and_release_their_heaps() {
        let host = crate::host::offline_host().expect("D3D12 device");
        assert!(larp_shader::emit::host_nvidia() && !crate::host::on_wine());
        let device = host.device10().expect("ID3D12Device10");
        let counted = || crate::hostmem::now().pools[crate::hostmem::Pool::Textures as usize][0];
        let before = counted();
        // Keep the queue alive even if a fence times out.
        static INIT: Mutex<Option<Init>> = Mutex::new(None);
        let mut slot = INIT.lock().unwrap();
        let init = slot.insert(Init::new(device).expect("private queue"));
        let mut large = target(DXGI_FORMAT_R8G8B8A8_UNORM);
        large.Width = 5160;
        large.Height = 2160;
        large.Flags |= D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        for d in FORMATS.into_iter().map(target).chain([large]) {
            let format = d.Format;
            let desc = D3D12_RESOURCE_DESC1 {
                Dimension: d.Dimension, Width: d.Width, Height: d.Height,
                DepthOrArraySize: d.DepthOrArraySize, MipLevels: d.MipLevels,
                Format: format, SampleDesc: d.SampleDesc, Flags: d.Flags,
                ..Default::default()
            };
            // SAFETY: the same description passed to place.
            let expected = heap_bytes(unsafe { device.GetResourceAllocationInfo(0, &[d]) }).unwrap();
            let layout = D3D12_BARRIER_LAYOUT_COPY_SOURCE.0 as u32;
            assert!(eligible(&d, layout));
            let (texture, heap) = place(device, &d, &desc, layout, None, &[]).expect("private heap");
            crate::hostmem::heap(crate::hostmem::Pool::Textures, &heap);
            drop(heap);
            init.clear(device, &texture, layout).expect("clear");
            assert_eq!(counted(), before + expected);
            // The reported 5160-wide target needs padding after each row.
            let row = d.Width as u32 * 4;
            let pitch = row.next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT);
            let part = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: format, Width: d.Width as u32, Height: d.Height, Depth: 1, RowPitch: pitch,
                },
            };
            let size = u64::from(pitch) * u64::from(d.Height);
            let bytes = host.read_now(&texture, &[(0, part)], size).expect("read back cleared color");
            assert_eq!(bytes.len(), size as usize);
            for line in bytes.chunks_exact(pitch as usize) {
                assert!(line[..row as usize].iter().all(|&b| b == 0), "{format:?}");
            }
            drop(texture);
            assert_eq!(counted(), before);
        }
    }
}
