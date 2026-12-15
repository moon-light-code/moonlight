//! The game addresses TrueKeys (github.com/FiveNine/truekeys) uses, GPL-3.0
//! like this project. VODKA builds TrueKeys' own source into its runtime
//! (`third-party/truekeys`) instead of shipping its stand-in DLL.

/// One kind of prompt call TrueKeys redirects, and the game function it
/// replaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptHook {
    /// The game function TrueKeys calls from its replacement, relative to the
    /// image base.
    pub original: u32,
    /// The call sites TrueKeys redirects.
    pub calls: &'static [u32],
}

/// What TrueKeys needs from one build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offsets {
    /// The original exe's import directory (rva, size). The mapped header's
    /// copy is cleared by the host, so TrueKeys gets it here.
    pub import_dir: [u32; 2],
    /// `icon_resolve(this, token, list)`: a prompt token's icon list.
    pub icon_resolve: PromptHook,
    /// `button_icon(input, a, b)`: controller input to button icon.
    pub button_icon: PromptHook,
    /// `action_icons(action, list)`: an action's button icons.
    pub action_icons: PromptHook,
}
