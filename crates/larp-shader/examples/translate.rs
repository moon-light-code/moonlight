//! Offline translation of a dumped program container (`LARP_CONTAINER_DUMP`):
//! `translate <container.bin> <out.dxil>`. The `LARP_*` switches of the
//! environment apply as in the game (`LARP_SHADER_OPT`, `LARP_LOOP_SHAPE`, ...).
//! As the game does after asking the device: `LARP_HOST_WAVE=32` translates
//! for a host whose widest wave is 32 lanes, and `LARP_HOST_NVIDIA=1` for an
//! NVIDIA host (its float forms).
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, input, output] = &args[..] else {
        eprintln!("usage: translate <container.bin> <out.dxil>");
        std::process::exit(2);
    };
    if let Some(lanes) = std::env::var("LARP_HOST_WAVE").ok().and_then(|v| v.parse().ok()) {
        larp_shader::emit::set_host_max_wave(lanes);
    }
    if std::env::var("LARP_HOST_NVIDIA").is_ok_and(|v| v.trim() == "1") {
        larp_shader::emit::set_host_nvidia(true);
    }
    let container = std::fs::read(input).expect("read container");
    match larp_shader::emit::translate(&container) {
        Ok(s) => std::fs::write(output, &s.dxil).expect("write dxil"),
        Err(e) => {
            eprintln!("translate: {e}");
            std::process::exit(1);
        }
    }
}
