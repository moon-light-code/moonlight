//! Startup-only memory for the pad speaker. The title has not started yet.
//! Keep the two live flags off the code page and never publish a partial route.
use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_READWRITE, VirtualAlloc,
    VirtualFree, VirtualProtect,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

const PAGE: usize = 0x1000; // Windows x64
const SITES: usize = 6;
const MAX_WRITE: usize = super::RADIO_GROUP_STORE_BYTES.len();

/// Own both pages until all six sites have been installed. Early exits free both.
pub(super) struct SpeakerPages(usize);

impl Drop for SpeakerPages {
    fn drop(&mut self) {
        // SAFETY: the allocation is still private and has no references in the image.
        unsafe { VirtualFree(self.0 as *mut _, 0, MEM_RELEASE) };
    }
}

impl SpeakerPages {
    /// Stay within rel32 reach of the image, as in the original speaker route.
    pub(super) fn near(base: usize) -> Option<Self> {
        const GRANULE: usize = 0x1_0000;
        const REACH: usize = 0x6000_0000;
        let mut at = (base & !(GRANULE - 1)).saturating_sub(GRANULE);
        let lowest = base.saturating_sub(REACH).max(GRANULE);
        while at >= lowest {
            // SAFETY: asks for a fresh allocation at a free address. Fails when taken.
            let ptr = unsafe {
                VirtualAlloc(
                    at as *const _,
                    2 * PAGE,
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_READWRITE,
                )
            };
            if !ptr.is_null() {
                return Some(Self(ptr as usize));
            }
            at -= GRANULE;
        }
        None
    }

    pub(super) fn code(&self) -> usize {
        self.0
    }

    pub(super) fn flags(&self) -> usize {
        self.0 + PAGE
    }

    fn seal_code(&self) -> bool {
        let mut old = 0;
        // SAFETY: stubs occupy the first page only. The flags stay RW and non-executable.
        unsafe {
            VirtualProtect(self.code() as *const _, PAGE, PAGE_EXECUTE_READ, &mut old) != 0
                && flush(self.code(), PAGE)
        }
    }

    /// # Safety
    /// The six sites meet the contract of write_sites. Nothing references these pages yet.
    pub(super) unsafe fn install(self, sites: [(usize, &[u8]); SITES]) -> bool {
        // SAFETY: the caller validated the mapped sites before preparing the stubs.
        if !self.seal_code() || !unsafe { write_sites(&sites, flush) } {
            return false;
        }
        // The image now references both pages for the rest of the process.
        std::mem::forget(self);
        true
    }
}

fn flush(at: usize, len: usize) -> bool {
    // SAFETY: the ranges are in this process and remain mapped throughout installation.
    unsafe { FlushInstructionCache(GetCurrentProcess(), at as *const _, len) != 0 }
}

/// # Safety
/// The caller has exclusive access to the image before startup. Sites must be distinct,
/// validated image ranges. A failed protection request is handled before reading that site.
unsafe fn write_sites(
    sites: &[(usize, &[u8]); SITES],
    mut flush_range: impl FnMut(usize, usize) -> bool,
) -> bool {
    // VirtualProtect returns the previous protection of the first page only.
    if sites.iter().any(|(at, data)| {
        data.is_empty() || data.len() > MAX_WRITE || at % PAGE + data.len() > PAGE
    }) {
        return false;
    }
    let mut previous = [0; SITES];
    let mut saved = [[0u8; MAX_WRITE]; SITES];
    let mut acquired = 0;
    for (i, &(at, data)) in sites.iter().enumerate() {
        // SAFETY: one checked page, no title code runs until its permissions are restored.
        unsafe {
            if VirtualProtect(at as *const _, data.len(), PAGE_READWRITE, &mut previous[i]) == 0 {
                break;
            }
            std::ptr::copy_nonoverlapping(at as *const u8, saved[i].as_mut_ptr(), data.len());
        }
        acquired += 1;
    }

    let mut installed = acquired == SITES;
    if installed {
        // SAFETY: every site is writable now. Keep all permissions until flush or rollback.
        let copy = |restore: bool| {
            for (i, &(at, data)) in sites.iter().enumerate() {
                let src = if restore {
                    saved[i].as_ptr()
                } else {
                    data.as_ptr()
                };
                unsafe { std::ptr::copy_nonoverlapping(src, at as *mut u8, data.len()) };
            }
        };
        copy(false);
        installed = sites.iter().all(|&(at, data)| flush_range(at, data.len()));
        if !installed {
            copy(true);
            for &(at, data) in sites {
                if !flush_range(at, data.len()) {
                    tracing::error!("haptics: could not flush restored speaker code");
                    std::process::abort();
                }
            }
        }
    }

    // Two sites share a page. Unwind in reverse so the original protection wins.
    for i in (0..acquired).rev() {
        let (at, data) = sites[i];
        let restore = || {
            let mut ignored = 0;
            // SAFETY: this exact range was made writable above and remains mapped.
            unsafe { VirtualProtect(at as *const _, data.len(), previous[i], &mut ignored) != 0 }
        };
        if !restore() && !restore() {
            // As with the import guard, never start the title with broken page protections.
            tracing::error!("haptics: could not restore speaker page protection after retry");
            std::process::abort();
        }
    }
    installed
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{
        MEMORY_BASIC_INFORMATION, PAGE_READONLY, VirtualQuery,
    };

    fn protection(at: usize) -> u32 {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: the output buffer is sized for one query.
        let n = unsafe { VirtualQuery(at as *const _, &mut info, size_of_val(&info)) };
        assert_ne!(n, 0);
        info.Protect
    }

    fn original() -> [u8; SITES * MAX_WRITE] {
        std::array::from_fn(|i| (i + 1) as u8)
    }

    fn scratch() -> SpeakerPages {
        // SAFETY: reserve two private test pages. Leave the second uncommitted so a
        // protection request there fails without changing any other memory.
        unsafe {
            let p = VirtualAlloc(std::ptr::null(), 2 * PAGE, MEM_RESERVE, PAGE_READWRITE);
            assert!(!p.is_null());
            let pages = SpeakerPages(p as usize);
            assert_eq!(VirtualAlloc(p, PAGE, MEM_COMMIT, PAGE_READWRITE), p);
            let bytes = original();
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.cast(), bytes.len());
            let mut old = 0;
            assert_ne!(VirtualProtect(p, PAGE, PAGE_READONLY, &mut old), 0);
            pages
        }
    }

    #[test]
    fn each_unwritable_speaker_site_leaves_all_bytes_and_permissions_intact() {
        let pages = scratch();
        let start = pages.code();
        let sites = std::array::from_fn(|i| (start + i, &[0x55][..]));
        // SAFETY: all reads are from our committed page, no code is executed.
        let bytes = || unsafe { (start as *const [u8; SITES]).read() };
        for fail in 0..SITES {
            let mut bad = sites;
            bad[fail].0 = pages.flags();
            // SAFETY: one reserved site must fail preflight. All other sites are private.
            assert!(!unsafe { write_sites(&bad, flush) });
            assert_eq!(bytes(), original()[..SITES], "site {fail}");
            assert_eq!(protection(start), PAGE_READONLY, "site {fail}");
        }
        // SAFETY: all six sites are in our committed test page.
        assert!(unsafe { write_sites(&sites, flush) });
        assert_eq!(bytes(), [0x55; SITES]);
        assert_eq!(protection(start), PAGE_READONLY);
    }

    #[test]
    fn late_speaker_flush_failure_rolls_back_before_restoring_protection() {
        let pages = scratch();
        let mut count = 0;
        let sites = std::array::from_fn(|i| (pages.code() + i * MAX_WRITE, &[0x55; MAX_WRITE][..]));
        let fail_last = |at, len| {
            count += 1;
            count != SITES && flush(at, len)
        };
        // SAFETY: all six ranges are private and non-overlapping.
        assert!(!unsafe { write_sites(&sites, fail_last) });
        assert_eq!(count, 2 * SITES);
        assert_eq!(protection(pages.code()), PAGE_READONLY);
        // SAFETY: the first page remains committed.
        let bytes = unsafe { (pages.code() as *const [u8; SITES * MAX_WRITE]).read() };
        assert_eq!(bytes, original());
    }

    #[test]
    fn speaker_flags_stay_writable_and_off_the_executable_page() {
        let pages = SpeakerPages::near(scratch as fn() -> SpeakerPages as usize).unwrap();
        assert!(pages.seal_code());
        assert_eq!(protection(pages.code()), PAGE_EXECUTE_READ);
        assert_eq!(protection(pages.flags()), PAGE_READWRITE);
    }
}
