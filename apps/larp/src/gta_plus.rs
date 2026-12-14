//! An opt-in local membership override, installed before the title starts.
//! Only the mapped image changes; original EXE bytes and build identity stay intact.

use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context, Result, ensure};
use larp_game::gta_plus::{MEMBERSHIP_KIND, MembershipHooks, PRODUCT_KEY, PRODUCT_KEY_AT};

type Membership = unsafe extern "system" fn(u32, u32) -> u8;
type ProductStatus = unsafe extern "system" fn(usize, *const u8) -> u8;

static ORIGINAL_MEMBERSHIP: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_PRODUCT_STATUS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn membership(user: u32, kind: u32) -> u8 {
    if kind == MEMBERSHIP_KIND {
        return 1;
    }
    // SAFETY: detour stores the callable original before publishing this hook.
    let original: Membership =
        unsafe { std::mem::transmute(ORIGINAL_MEMBERSHIP.load(Ordering::Acquire)) };
    unsafe { original(user, kind) }
}

unsafe extern "system" fn product_status(context: usize, product: *const u8) -> u8 {
    // SAFETY: the original function reads this same field of its product argument.
    let key = unsafe { product.add(PRODUCT_KEY_AT).cast::<u32>().read_unaligned() };
    if key == PRODUCT_KEY {
        return 1;
    }
    // SAFETY: same arguments and ABI; detour publishes the original first.
    let original: ProductStatus =
        unsafe { std::mem::transmute(ORIGINAL_PRODUCT_STATUS.load(Ordering::Acquire)) };
    unsafe { original(context, product) }
}

/// Applies the existing gta_plus setting to the title's two local membership queries.
/// Disabled does not inspect or modify the image. Enabled requires the exact original
/// build and both expected entries; another EXE or hook is refused before either write.
///
/// # Safety
/// For a recognized, enabled build, base is its mapped image and no title thread runs.
pub unsafe fn install(blake3_hex: &str, base: usize, enabled: bool) -> Result<()> {
    if !enabled {
        return Ok(());
    }
    let hooks = larp_game::gta_plus::hooks(blake3_hex)
        .context("GTA+ membership override needs the supported original EXE")?;
    // SAFETY: forwarded from the caller; offsets belong to this exact build.
    unsafe { install_hooks(base, hooks) }?;
    tracing::info!("GTA+: local membership hooks installed in memory; EXE file unchanged");
    Ok(())
}

unsafe fn install_hooks(base: usize, hooks: &MembershipHooks) -> Result<()> {
    // Validate the pair first: a mismatched second entry must not leave the first hooked.
    for (name, function) in [
        ("membership", &hooks.membership),
        ("product status", &hooks.product_status),
    ] {
        let address = base
            .checked_add(function.rva)
            .context("GTA+ hook address overflow")?;
        // SAFETY: mapped entry of the verified build, by the caller's contract.
        let found =
            unsafe { std::slice::from_raw_parts(address as *const u8, function.entry.len()) };
        ensure!(
            found == function.entry,
            "GTA+ {name} entry differs; no membership hooks installed"
        );
    }
    // SAFETY: both signatures cover whole, position-independent prologue instructions;
    // wrappers have their original ABIs and no title code executes during installation.
    unsafe {
        larp_loader::detour(
            base + hooks.membership.rva,
            hooks.membership.entry,
            hooks.membership.rip_relative,
            membership as *const () as usize,
            &ORIGINAL_MEMBERSHIP,
        )?;
        larp_loader::detour(
            base + hooks.product_status.rva,
            hooks.product_status.entry,
            hooks.product_status.rip_relative,
            product_status as *const () as usize,
            &ORIGINAL_PRODUCT_STATUS,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_READWRITE, VirtualAlloc,
        VirtualFree, VirtualProtect,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    static SERIAL: Mutex<()> = Mutex::new(());

    // Synthetic functions with the verified prologues, not a copied title image.
    // Their other inputs deliberately affect the result, to test forwarding.
    struct Image {
        base: usize,
        source: Vec<u8>,
    }

    impl Image {
        fn new(mismatch: Option<usize>) -> Self {
            let mut source = vec![0xcc; 4096];
            let query = [
                0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, // original prologue
                0x89, 0xc8, 0x31, 0xd0, 0x83, 0xe0, 0x7f, // (user ^ kind) & 127
                0x48, 0x83, 0xc4, 0x20, 0x5b, 0x5f, 0x5e, 0xc3,
            ];
            let mut product = vec![0x56, 0x48, 0x83, 0xec, 0x20];
            product.extend([0x31, 0xc0, 0x81, 0x7a, 0x10]);
            product.extend(PRODUCT_KEY.to_le_bytes());
            product.extend([
                0x75, 0x07, 0xb8, 0x02, 0, 0, 0, 0xeb, 0x05, // GTA+ -> inactive (2)
                0x89, 0xc8, 0x83, 0xe0, 0x7f, // another key -> context & 127
                0x48, 0x83, 0xc4, 0x20, 0x5e, 0xc3,
            ]);
            source[..query.len()].copy_from_slice(&query);
            source[0x40..0x40 + product.len()].copy_from_slice(&product);
            if let Some(at) = mismatch {
                source[at] = 0x90;
            }
            // SAFETY: a private test allocation; no thread runs its bytes while copied.
            let base = unsafe {
                let memory = VirtualAlloc(
                    std::ptr::null(),
                    source.len(),
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_READWRITE,
                );
                assert!(!memory.is_null());
                std::ptr::copy_nonoverlapping(source.as_ptr(), memory.cast(), source.len());
                let mut old = 0;
                assert_ne!(
                    VirtualProtect(memory, source.len(), PAGE_EXECUTE_READ, &mut old),
                    0
                );
                FlushInstructionCache(GetCurrentProcess(), memory, source.len());
                memory as usize
            };
            Self { base, source }
        }

        fn hooks(&self) -> MembershipHooks {
            let stock = larp_game::gta_plus::hooks(
                "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93",
            )
            .unwrap();
            MembershipHooks {
                membership: larp_game::hooks::Function {
                    rva: 0,
                    ..stock.membership
                },
                product_status: larp_game::hooks::Function {
                    rva: 0x40,
                    ..stock.product_status
                },
            }
        }

        fn mapped_bytes(&self) -> &[u8] {
            // SAFETY: allocation lives with self, readable for source.len().
            unsafe { std::slice::from_raw_parts(self.base as *const u8, self.source.len()) }
        }
    }

    impl Drop for Image {
        fn drop(&mut self) {
            // SAFETY: this allocation belongs to the test and all calls have returned.
            unsafe { VirtualFree(self.base as _, 0, MEM_RELEASE) };
        }
    }

    #[test]
    fn native_detours_override_only_gta_plus_and_leave_source_bytes_unchanged() {
        let _serial = SERIAL.lock().unwrap();
        let image = Image::new(None);
        let untouched = image.source.clone();
        // SAFETY: the synthetic functions implement these exact ABIs and are executable.
        let query: Membership = unsafe { std::mem::transmute(image.base) };
        let status: ProductStatus = unsafe { std::mem::transmute(image.base + 0x40) };
        // Use an unaligned record to cover the title's byte-addressed product input.
        let mut record = [0u8; PRODUCT_KEY_AT + 5];
        record[1 + PRODUCT_KEY_AT..].copy_from_slice(&PRODUCT_KEY.to_le_bytes());
        let product = record[1..].as_ptr();
        // SAFETY: code, arguments and test image are live; no other thread uses them.
        unsafe {
            assert_eq!(query(0, 0), 0);
            assert_eq!(status(93, product), 2);
            install_hooks(image.base, &image.hooks()).unwrap();
            for user in [0, 1, 3, u32::MAX] {
                assert_eq!(query(user, MEMBERSHIP_KIND), 1);
                for kind in [1, 2, 127, 1024] {
                    assert_eq!(query(user, kind), ((user ^ kind) & 127) as u8);
                }
            }
            assert_eq!(status(93, product), 1);
            for key in [0u32, 0x1234_5678] {
                record[1 + PRODUCT_KEY_AT..].copy_from_slice(&key.to_le_bytes());
                assert_eq!(status(93, product), 93);
            }
        }
        assert_eq!(image.source, untouched);
        assert_ne!(image.mapped_bytes(), image.source);
    }

    #[test]
    fn either_entry_mismatch_refuses_both_detours() {
        let _serial = SERIAL.lock().unwrap();
        for offset in [0, 0x40] {
            let image = Image::new(Some(offset));
            let before = image.mapped_bytes().to_vec();
            // SAFETY: readable synthetic image; deliberately incorrect bytes must be refused.
            assert!(unsafe { install_hooks(image.base, &image.hooks()) }.is_err());
            assert_eq!(image.mapped_bytes(), before);
        }
    }

    #[test]
    fn disabled_does_not_access_the_image_or_require_a_known_build() {
        // SAFETY: disabled returns before any image access, even for an unknown build.
        assert!(unsafe { install("unknown", 0, false) }.is_ok());
    }

    #[test]
    fn unknown_enabled_build_is_refused_before_accessing_the_image() {
        // SAFETY: unknown identity is rejected before any image access.
        let error = unsafe { install(&"0".repeat(64), 0, true) }.unwrap_err();
        assert!(error.to_string().contains("supported original EXE"));
    }
}
