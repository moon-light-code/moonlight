//! Opt-in pool sizing for one logical processor per core (#1367, explitsy-arch).
//! Never infer that SMT is off from a failed query or a restricted CPU count.

use std::mem::size_of;
use windows_sys::Win32::System::SystemInformation::{
    LOGICAL_PROCESSOR_RELATIONSHIP, PROCESSOR_RELATIONSHIP, RelationProcessorCore,
};

fn requested(value: Option<&str>) -> bool {
    value.is_some_and(|s| {
        let s = s.trim();
        s == "1" || s.eq_ignore_ascii_case("on") || s.eq_ignore_ascii_case("true")
    })
}

/// Called once per pool, before it chooses its automatic size.
pub(crate) fn tune(logical: usize) -> bool {
    if !(6..=usize::BITS as usize).contains(&logical)
        || !requested(std::env::var("LARP_SMT_OFF_TUNING").ok().as_deref())
    {
        return false;
    }
    let enabled = !crate::host::on_wine() && unrestricted(logical);
    // Affinity is thread-specific. Recheck it for both pools, but report
    // identical decisions only once, even when both initialize together.
    static REPORTED: [std::sync::Once; 2] = [std::sync::Once::new(), std::sync::Once::new()];
    REPORTED[usize::from(enabled)].call_once(|| {
        tracing::info!(logical, smt_off_tuning = enabled, "CPU pool sizing: single-threaded cores requested");
    });
    enabled
}

// SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX with the Processor member of the
// union and exactly one GROUP_AFFINITY. Reject every other record size.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Core {
    relation: LOGICAL_PROCESSOR_RELATIONSHIP,
    size: u32,
    processor: PROCESSOR_RELATIONSHIP,
}

fn all_cores(logical: usize, system: usize, process: usize, thread: usize, records: &[Core]) -> bool {
    if logical < 6 || logical != records.len() || logical != system.count_ones() as usize
        || process != system || thread != system
    {
        return false;
    }
    let mut seen = 0;
    for core in records {
        let p = &core.processor;
        let group = &p.GroupMask[0];
        if core.relation != RelationProcessorCore || core.size as usize != size_of::<Core>()
            || p.GroupCount != 1 || group.Group != 0 || p.Flags != 0
            || p.EfficiencyClass != records[0].processor.EfficiencyClass
            || !group.Mask.is_power_of_two() || seen & group.Mask != 0
        {
            return false;
        }
        seen |= group.Mask;
    }
    seen == system
}

#[cfg(all(windows, target_arch = "x86_64"))]
fn unrestricted(logical: usize) -> bool {
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows_sys::Win32::System::SystemInformation::{GetLogicalProcessorInformationEx, GROUP_AFFINITY};
    use windows_sys::Win32::System::Threading::{
        GetActiveProcessorGroupCount, GetCurrentProcess, GetCurrentThread, GetProcessAffinityMask, GetThreadGroupAffinity,
    };

    let (mut allowed, mut system) = (0, 0);
    let mut affinity = GROUP_AFFINITY::default();
    // SAFETY: pseudo-handles for this process and thread and writable outputs.
    unsafe {
        if GetActiveProcessorGroupCount() != 1
            || GetProcessAffinityMask(GetCurrentProcess(), &mut allowed, &mut system) == 0
            || GetThreadGroupAffinity(GetCurrentThread(), &mut affinity) == 0
            || affinity.Group != 0
        {
            return false;
        }

        // CPU sets may restrict scheduling independently of the affinity
        // masks. Resolve both optional APIs here to avoid new loader
        // requirements on systems without them. They have the same ABI.
        type CpuSets = unsafe extern "system" fn(HANDLE, *mut u32, u32, *mut u32) -> i32;
        let kernel = GetModuleHandleA(c"kernel32.dll".as_ptr().cast());
        if kernel.is_null() {
            return false;
        }
        for (name, handle) in [
            (c"GetProcessDefaultCpuSets", GetCurrentProcess()),
            (c"GetThreadSelectedCpuSets", GetCurrentThread()),
        ] {
            let Some(proc) = GetProcAddress(kernel, name.as_ptr().cast()) else { return false };
            let query = std::mem::transmute::<unsafe extern "system" fn() -> isize, CpuSets>(proc);
            let (mut id, mut required) = (0, u32::MAX);
            if query(handle, &mut id, 1, &mut required) == 0 || required != 0 {
                return false;
            }
        }
    }
    // A single group has at most one core per bit. A different length
    // means multiple threads per core, a topology change or an unknown ABI.
    let mut records = [Core::default(); usize::BITS as usize];
    let mut bytes = std::mem::size_of_val(&records) as u32;
    // SAFETY: the aligned buffer covers the supplied byte count. The
    // RelationProcessorCore records above contain only integer fields.
    let ok = unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, records.as_mut_ptr().cast(), &mut bytes) };
    ok != 0 && bytes as usize == logical * size_of::<Core>()
        && all_cores(logical, system, allowed, affinity.Mask, &records[..logical])
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
fn unrestricted(_: usize) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::SystemInformation::GROUP_AFFINITY;

    fn cores() -> [Core; 8] {
        std::array::from_fn(|i| Core {
            relation: RelationProcessorCore,
            size: size_of::<Core>() as u32,
            processor: PROCESSOR_RELATIONSHIP {
                GroupCount: 1,
                GroupMask: [GROUP_AFFINITY { Mask: 1 << i, ..Default::default() }],
                ..Default::default()
            },
        })
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn live_windows_topology_rejects_an_incorrect_processor_count() {
        use windows_sys::Win32::System::Threading::GetActiveProcessorCount;
        // SAFETY: group zero exists on every supported Windows host.
        let logical = unsafe { GetActiveProcessorCount(0) } as usize;
        assert!((1..=64).contains(&logical));
        let wrong = if logical == 64 { 63 } else { logical + 1 };
        assert!(!super::unrestricted(wrong));
        eprintln!("Windows logical processors={logical}, unrestricted single-thread cores={}", super::unrestricted(logical));
    }

    #[test]
    fn tuning_requires_an_explicit_request_and_unrestricted_cores() {
        for value in [None, Some(""), Some("0"), Some("auto"), Some("false"), Some("2")] {
            assert!(!requested(value));
        }
        assert!(requested(Some(" 1 ")));
        assert!(requested(Some("On")));
        let rows = cores();
        assert!(all_cores(8, 255, 255, 255, &rows));
        assert!(all_cores(6, 63, 63, 63, &rows[..6]));
        assert!(!all_cores(5, 31, 31, 31, &rows[..5]));
        assert!(!all_cores(8, 255, 127, 255, &rows));
        assert!(!all_cores(8, 255, 255, 127, &rows));
        assert!(!all_cores(8, 255, 255, 255, &rows[..7]));
        assert!(!all_cores(8, 0xff00, 0xff00, 0xff00, &rows));
    }

    #[test]
    fn core_count_alone_does_not_prove_smt_is_off() {
        let accepts = |change: fn(&mut Core)| {
            let mut rows = cores();
            change(&mut rows[7]);
            all_cores(8, 255, 255, 255, &rows)
        };
        assert!(!accepts(|r| r.processor.Flags = 1));
        assert!(!accepts(|r| r.processor.GroupMask[0].Mask = 0x180));
        assert!(!accepts(|r| r.processor.GroupMask[0].Mask = 1));
        assert!(!accepts(|r| r.processor.GroupMask[0].Mask = 0));
        assert!(!accepts(|r| r.processor.GroupMask[0].Group = 1));
        assert!(!accepts(|r| r.processor.GroupCount = 2));
        assert!(!accepts(|r| r.processor.EfficiencyClass = 1));
        assert!(!accepts(|r| r.relation = 2));
        assert!(!accepts(|r| r.size -= 1));
    }
}
