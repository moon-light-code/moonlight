//! Local GTA+ membership queries of the original supported executable.
//! RVAs and entry signatures are checked before installing runtime detours.

use crate::hooks::Function;

pub const MEMBERSHIP_KIND: u32 = 0;
pub const PRODUCT_KEY: u32 = 0x24fb_bfb7;
pub const PRODUCT_KEY_AT: usize = 0x10;

#[derive(Debug, Clone, Copy)]
pub struct MembershipHooks {
    /// `(user: u32, membership_kind: u32) -> u8`.
    pub membership: Function,
    /// `(context: usize, product: *const u8) -> u8`; 1 is the active status.
    pub product_status: Function,
}

const ORIGINAL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const HOOKS: MembershipHooks = MembershipHooks {
    membership: Function {
        rva: 0x19c_f6b0,
        // push rsi; push rdi; push rbx; sub rsp, 20h.
        entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20],
        rip_relative: &[],
    },
    product_status: Function {
        rva: 0x19c_f670,
        // push rsi; sub rsp, 20h.
        entry: &[0x56, 0x48, 0x83, 0xec, 0x20],
        rip_relative: &[],
    },
};

pub fn hooks(blake3_hex: &str) -> Option<&'static MembershipHooks> {
    ORIGINAL_BUILD
        .eq_ignore_ascii_case(blake3_hex)
        .then_some(&HOOKS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_original_verified_build_has_membership_offsets() {
        assert!(hooks(ORIGINAL_BUILD).is_some());
        assert!(hooks(&ORIGINAL_BUILD.to_ascii_uppercase()).is_some());
        assert!(
            hooks("b8426a8662fecc17278597013ae5ca10c2be9831cf76d52c55ca812951eac52d").is_none()
        );
        assert!(hooks(&"0".repeat(64)).is_none());
    }
}
