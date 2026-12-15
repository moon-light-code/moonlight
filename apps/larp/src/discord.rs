//! Discord Rich Presence: shows "Playing Grand Theft Auto VI" on the
//! player's Discord profile while `vodka run --execute` is running.
//!
//! It speaks Discord's local IPC protocol directly (no extra crates): a
//! named pipe `\\.\pipe\discord-ipc-N` on Windows, a Unix socket
//! `$XDG_RUNTIME_DIR/discord-ipc-N` elsewhere. Each frame is a little-endian
//! `u32` opcode, a little-endian `u32` length and a JSON body. Discord clears
//! the activity by itself when the pipe closes, so the process exiting is
//! enough to take the status down.
//!
//! The name Discord shows after "Playing" is the name of the Discord
//! application whose id is used here; create one called
//! "Grand Theft Auto VI" at <https://discord.com/developers/applications>
//! and put its Application ID in [`DEFAULT_CLIENT_ID`] or in
//! `LARP_DISCORD_CLIENT_ID`.
//!
//! Environment:
//! - `LARP_DISCORD=0` turns it off.
//! - `LARP_DISCORD_CLIENT_ID` overrides [`DEFAULT_CLIENT_ID`].
//! - `LARP_DISCORD_DETAILS` / `LARP_DISCORD_STATE` replace the two text
//!   lines under the game name (an empty value hides the line).
//!
//! Everything runs on one background thread; a missing or closed Discord
//! never affects the title. If Discord is not running yet, or restarts, the
//! thread tries again every [`RETRY`].

use std::io::{self, Read, Write};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The Discord Application ID used when `LARP_DISCORD_CLIENT_ID` is not set.
/// The id of the "Grand Theft Auto VI" application in the Developer Portal.
const DEFAULT_CLIENT_ID: &str = "1581622421365063713";

/// The Rich Presence art asset key (Developer Portal → Rich Presence → Art
/// Assets). Discord shows no picture if the application has no such asset.
const LARGE_IMAGE: &str = "gta6";
const LARGE_TEXT: &str = "Grand Theft Auto VI";
const DEFAULT_DETAILS: &str = "In Leonida";
const DEFAULT_STATE: &str = "Playing on VODKA";

/// The wait between connection attempts while Discord is closed.
const RETRY: Duration = Duration::from_secs(15);

const OP_HANDSHAKE: u32 = 0;
const OP_FRAME: u32 = 1;
const OP_CLOSE: u32 = 2;
const OP_PING: u32 = 3;
const OP_PONG: u32 = 4;

/// Frames larger than this are not from Discord; the connection is dropped.
const MAX_FRAME: u32 = 1 << 20;

/// What the activity shows, fixed for the whole run.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Presence {
    client_id: String,
    details: String,
    state: String,
    /// Unix seconds, for Discord's "elapsed" timer.
    start: u64,
}

impl Presence {
    fn from_env() -> Option<Self> {
        if std::env::var("LARP_DISCORD").is_ok_and(|v| v.trim() == "0") {
            return None;
        }
        let client_id = std::env::var("LARP_DISCORD_CLIENT_ID")
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEFAULT_CLIENT_ID.to_owned());
        if client_id.is_empty() || !client_id.bytes().all(|b| b.is_ascii_digit()) {
            tracing::warn!(
                "discord: no valid application id (set LARP_DISCORD_CLIENT_ID); rich presence off"
            );
            return None;
        }
        let text =
            |var: &str, default: &str| std::env::var(var).unwrap_or_else(|_| default.to_owned());
        Some(Self {
            client_id,
            details: text("LARP_DISCORD_DETAILS", DEFAULT_DETAILS),
            state: text("LARP_DISCORD_STATE", DEFAULT_STATE),
            start: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
        })
    }

    fn handshake_json(&self) -> String {
        format!(r#"{{"v":1,"client_id":"{}"}}"#, escape(&self.client_id))
    }

    fn activity_json(&self, pid: u32) -> String {
        let mut activity = String::from(r#"{"type":0"#);
        for (key, value) in [("details", &self.details), ("state", &self.state)] {
            // Discord rejects text lines shorter than 2 characters.
            let value = truncate(value.trim(), 128);
            if value.chars().count() >= 2 {
                activity.push_str(&format!(r#","{key}":"{}""#, escape(value)));
            }
        }
        activity.push_str(&format!(
            r#","timestamps":{{"start":{}}},"assets":{{"large_image":"{}","large_text":"{}"}}}}"#,
            self.start,
            escape(LARGE_IMAGE),
            escape(LARGE_TEXT),
        ));
        format!(
            r#"{{"cmd":"SET_ACTIVITY","args":{{"pid":{pid},"activity":{activity}}},"nonce":"vodka-1"}}"#
        )
    }
}

/// Starts the presence thread, unless turned off or no id is set.
pub(crate) fn start() {
    let Some(presence) = Presence::from_env() else {
        tracing::info!("discord: rich presence off");
        return;
    };
    tracing::info!(app_id = %presence.client_id, "discord: rich presence on");
    let spawned = std::thread::Builder::new()
        .name("vodka-discord".into())
        .spawn(move || run(&presence));
    if let Err(e) = spawned {
        tracing::warn!("discord: could not start the presence thread: {e}");
    }
}

fn run(presence: &Presence) -> ! {
    let pid = std::process::id();
    let mut logged_missing = false;
    loop {
        match connect() {
            Some(mut pipe) => {
                logged_missing = false;
                tracing::info!("discord: connected to Discord");
                match session(&mut pipe, presence, pid) {
                    Ok(()) => tracing::info!("discord: connection closed"),
                    Err(e) => tracing::warn!("discord: connection lost: {e}"),
                }
            }
            None if !logged_missing => {
                tracing::warn!(
                    "discord: no Discord pipe found (is the desktop app running, and not as administrator?); will keep trying"
                );
                logged_missing = true;
            }
            None => {}
        }
        std::thread::sleep(RETRY);
    }
}

/// One connection: handshake, set the activity, then answer pings until
/// Discord closes the pipe.
fn session(pipe: &mut (impl Read + Write), presence: &Presence, pid: u32) -> io::Result<()> {
    write_frame(pipe, OP_HANDSHAKE, &presence.handshake_json())?;
    let (op, body) = read_frame(pipe)?;
    tracing::info!("discord: handshake reply op={op}: {}", truncate(&body, 300));
    if op == OP_CLOSE {
        return Err(io::Error::other(format!("handshake refused: {body}")));
    }
    write_frame(pipe, OP_FRAME, &presence.activity_json(pid))?;
    let (_, reply) = read_frame(pipe)?;
    if reply.contains(r#""evt":"ERROR""#) {
        tracing::warn!("discord: SET_ACTIVITY failed: {reply}");
    } else {
        tracing::info!("discord: rich presence set: {}", truncate(&reply, 300));
    }
    loop {
        let (op, body) = read_frame(pipe)?;
        match op {
            OP_PING => write_frame(pipe, OP_PONG, &body)?,
            OP_CLOSE => return Ok(()),
            _ => {}
        }
    }
}

#[cfg(windows)]
fn connect() -> Option<std::fs::File> {
    (0..10).find_map(|i| {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(format!(r"\\.\pipe\discord-ipc-{i}"))
            .ok()
    })
}

#[cfg(unix)]
fn connect() -> Option<std::os::unix::net::UnixStream> {
    let base = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
        .iter()
        .find_map(|v| std::env::var_os(v))
        .map_or_else(
            || std::path::PathBuf::from("/tmp"),
            std::path::PathBuf::from,
        );
    (0..10).find_map(|i| {
        std::os::unix::net::UnixStream::connect(base.join(format!("discord-ipc-{i}"))).ok()
    })
}

#[cfg(not(any(windows, unix)))]
fn connect() -> Option<std::fs::File> {
    None
}

fn encode_frame(op: u32, body: &str) -> Vec<u8> {
    let mut frame = Vec::with_capacity(8 + body.len());
    frame.extend_from_slice(&op.to_le_bytes());
    frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
    frame.extend_from_slice(body.as_bytes());
    frame
}

fn write_frame(pipe: &mut impl Write, op: u32, body: &str) -> io::Result<()> {
    // One write per frame: a message-mode pipe must get it whole.
    pipe.write_all(&encode_frame(op, body))?;
    pipe.flush()
}

fn read_frame(pipe: &mut impl Read) -> io::Result<(u32, String)> {
    let mut header = [0u8; 8];
    pipe.read_exact(&mut header)?;
    let op = u32::from_le_bytes(header[..4].try_into().unwrap());
    let len = u32::from_le_bytes(header[4..].try_into().unwrap());
    if len > MAX_FRAME {
        return Err(io::Error::other(format!("frame of {len} bytes")));
    }
    let mut body = vec![0u8; len as usize];
    pipe.read_exact(&mut body)?;
    Ok((op, String::from_utf8_lossy(&body).into_owned()))
}

/// `s` as the inside of a JSON string.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// At most `max` characters of `s`.
fn truncate(s: &str, max: usize) -> &str {
    s.char_indices().nth(max).map_or(s, |(i, _)| &s[..i])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn presence() -> Presence {
        Presence {
            client_id: "123456789012345678".into(),
            details: "In \"Leonida\"".into(),
            state: "x".into(),
            start: 1_700_000_000,
        }
    }

    #[test]
    fn escapes_json() {
        assert_eq!(escape("a\"b\\c\nd\u{1}"), "a\\\"b\\\\c\\nd\\u0001");
    }

    #[test]
    fn truncates_by_chars() {
        assert_eq!(truncate("héllo", 2), "hé");
        assert_eq!(truncate("hi", 5), "hi");
    }

    #[test]
    fn frames_round_trip() {
        let frame = encode_frame(OP_PING, "{}");
        assert_eq!(&frame[..8], &[3, 0, 0, 0, 2, 0, 0, 0]);
        let (op, body) = read_frame(&mut frame.as_slice()).unwrap();
        assert_eq!((op, body.as_str()), (OP_PING, "{}"));
    }

    #[test]
    fn activity_payload() {
        let json = presence().activity_json(42);
        assert_eq!(
            json,
            r#"{"cmd":"SET_ACTIVITY","args":{"pid":42,"activity":{"type":0,"details":"In \"Leonida\"","timestamps":{"start":1700000000},"assets":{"large_image":"gta6","large_text":"Grand Theft Auto VI"}}},"nonce":"vodka-1"}"#
        );
        assert_eq!(
            presence().handshake_json(),
            r#"{"v":1,"client_id":"123456789012345678"}"#
        );
    }

    /// A fake Discord: replies READY, acknowledges the activity, pings, closes.
    #[test]
    fn session_answers_ping() {
        struct Fake {
            input: io::Cursor<Vec<u8>>,
            output: Vec<u8>,
        }
        impl Read for Fake {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.input.read(buf)
            }
        }
        impl Write for Fake {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.output.write(buf)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut input = encode_frame(OP_FRAME, r#"{"evt":"READY"}"#);
        input.extend(encode_frame(OP_FRAME, r#"{"cmd":"SET_ACTIVITY"}"#));
        input.extend(encode_frame(OP_PING, "p"));
        input.extend(encode_frame(OP_CLOSE, "{}"));
        let mut fake = Fake {
            input: io::Cursor::new(input),
            output: Vec::new(),
        };
        session(&mut fake, &presence(), 7).unwrap();
        let mut out = fake.output.as_slice();
        assert_eq!(read_frame(&mut out).unwrap().0, OP_HANDSHAKE);
        assert_eq!(read_frame(&mut out).unwrap().0, OP_FRAME);
        assert_eq!(read_frame(&mut out).unwrap(), (OP_PONG, "p".into()));
        assert!(out.is_empty());
    }
}
