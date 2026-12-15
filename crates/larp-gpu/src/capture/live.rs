//! Optional session mailbox. A receipt identifies the requested present.
//! The client also checks the corresponding PNG before reporting success.
use std::path::Path;
use std::sync::OnceLock;

pub(super) fn poll(current: u64) -> Option<u64> {
    static SESSION: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    let root = SESSION.get_or_init(|| {
        let root = std::path::PathBuf::from(std::env::var_os("VODKA_DEBUG_SESSION")?);
        let capture = std::path::PathBuf::from(std::env::var_os("LARP_CAPTURE")?);
        (capture == root.join("captures")).then_some(root)
    }).as_ref()?;
    let dir = root.join("live");
    if !dir.join("request").is_file() {
        return None;
    }
    static READER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _reader = READER.try_lock().ok()?;
    accept(&dir, current).ok().flatten()
}

fn accept(dir: &Path, current: u64) -> std::io::Result<Option<u64>> {
    use std::io::Read;
    let request = dir.join("request");
    let mut content = String::new();
    std::fs::File::open(&request)?.take(80).read_to_string(&mut content)?;
    let Some((id, action)) = content.split_once(' ') else { return Ok(None) };
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(None);
    }
    let frame = match action {
        "capture" => current + 2,
        "ping" => current,
        _ => return Ok(None),
    };
    // Only one polling thread can claim the request.
    std::fs::remove_file(request)?;
    let temp = dir.join(format!("{id}.tmp"));
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
    write!(file, "{frame}")?;
    drop(file);
    std::fs::rename(temp, dir.join(format!("{id}.ack")))?;
    Ok((action == "capture").then_some(frame))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receipt_matches_request_and_frame() {
        let dir = std::env::temp_dir().join(format!("vodka-mailbox-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let id = "0123456789abcdef0123456789abcdef";
        for (action, expected) in [("ping", None), ("capture", Some(42))] {
            std::fs::write(dir.join("request"), format!("{id} {action}")).unwrap();
            assert_eq!(accept(&dir, 40).unwrap(), expected);
            let ack = dir.join(format!("{id}.ack"));
            assert_eq!(std::fs::read_to_string(&ack).unwrap(), expected.unwrap_or(40).to_string());
            std::fs::remove_file(ack).unwrap();
            assert!(!dir.join("request").exists());
        }
        let existing = dir.join(format!("{id}.tmp"));
        std::fs::write(&existing, "preserved").unwrap();
        std::fs::write(dir.join("request"), format!("{id} ping")).unwrap();
        assert!(accept(&dir, 40).is_err());
        assert_eq!(std::fs::read_to_string(&existing).unwrap(), "preserved");
        std::fs::remove_file(existing).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
