// The patcher's runtime has no entry point (the game's entry stub calls truekeys_start); the
// stand-in DLL has one (DllMain: standin.rs).
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if !std::env::var("TARGET").is_ok_and(|t| t.contains("windows-msvc")) {
        return;
    }
    // VODKA links this crate into vodka.exe (an rlib): the stand-in DLL's link
    // arguments do not apply and Cargo warns about them.
    if std::env::var_os("CARGO_FEATURE_VODKA").is_some() {
        return;
    }
    // Freestanding: no C runtime or default libraries; relocatable (the patcher places it).
    println!("cargo:rustc-cdylib-link-arg=/NODEFAULTLIB");
    println!("cargo:rustc-cdylib-link-arg=/DYNAMICBASE");
    let on = |feature: &str| std::env::var_os(format!("CARGO_FEATURE_{feature}")).is_some();
    // The original DLL's exports, each a jump to the original (standin.rs).
    let exports: &[(&str, &str)] = match (on("STANDIN"), on("PENGVIN")) {
        (true, true) => panic!("one stand-in per build: standin or pengvin"),
        (true, false) => &[
            ("ffxConfigure", "truekeys_ffx_configure"),
            ("ffxCreateContext", "truekeys_ffx_create_context"),
            ("ffxDestroyContext", "truekeys_ffx_destroy_context"),
            ("ffxDispatch", "truekeys_ffx_dispatch"),
            ("ffxQuery", "truekeys_ffx_query"),
        ],
        (false, true) => &[
            ("__CxxFrameHandler4", "truekeys_frame_handler4"),
            ("__NLG_Dispatch2", "truekeys_nlg_dispatch2"),
            ("__NLG_Return2", "truekeys_nlg_return2"),
        ],
        (false, false) => &[],
    };
    if !exports.is_empty() {
        println!("cargo:rustc-cdylib-link-arg=/ENTRY:truekeys_dll_main");
        for (export, internal) in exports {
            println!("cargo:rustc-cdylib-link-arg=/EXPORT:{export}={internal}");
        }
    } else {
        println!("cargo:rustc-cdylib-link-arg=/NOENTRY");
    }
}
