//! Bounded per-list history for a diagnostic session. No GPU objects retained.
use std::collections::VecDeque;
use std::fmt::Write;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Mutex, OnceLock};

const LIMIT: usize = 1024;
const SAMPLE: usize = 16;

#[derive(Default)]
struct History(VecDeque<(usize, String)>);

impl History {
    fn record(&mut self, identity: usize, row: String) {
        if self.0.len() == LIMIT {
            self.0.pop_front();
        }
        self.0.push_back((identity, row));
    }

    fn latest(&self, identity: usize) -> Option<&str> {
        self.0.iter().rev().find(|entry| entry.0 == identity).map(|entry| entry.1.as_str())
    }
}

static HISTORY: Mutex<History> = Mutex::new(History(VecDeque::new()));

pub(super) fn session() -> Option<&'static str> {
    static ID: OnceLock<Option<String>> = OnceLock::new();
    ID.get_or_init(|| {
        let folder = std::path::PathBuf::from(std::env::var_os("VODKA_DEBUG_SESSION")?);
        if !folder.join("flight-history").is_file() {
            return None;
        }
        let id = folder.file_name()?.to_str()?;
        Some(id.chars().filter(|c| c.is_ascii_alphanumeric() || "-_.".contains(*c)).take(128).collect())
    }).as_deref()
}

pub(super) fn record<'a>(
    identity: usize,
    submission: u64,
    queue: &str,
    fence: u64,
    index: usize,
    pipelines: &[std::sync::Arc<str>],
    textures: impl ExactSizeIterator<Item = &'a usize>,
) {
    let mut row = format!(
        "submission={submission} queue={queue} fence={fence} list={index} pipelines={} textures={}",
        pipelines.len(), textures.len()
    );
    for pipeline in pipelines.iter().take(SAMPLE) {
        row.push(' ');
        row.extend(pipeline.chars().take(128));
    }
    for texture in textures.take(SAMPLE) {
        let mut hash = DefaultHasher::new();
        texture.hash(&mut hash);
        let _ = write!(row, " texture={:016x}", hash.finish());
    }
    HISTORY.lock().unwrap_or_else(|e| e.into_inner()).record(identity, row);
}

pub(super) fn correlate(identity: usize, report: &mut String) {
    append_session(session(), identity, report);
}

fn append_session(session: Option<&str>, identity: usize, report: &mut String) {
    if let Some(id) = session {
        let history = HISTORY.lock().unwrap_or_else(|e| e.into_inner());
        let row = history.latest(identity).unwrap_or("list unavailable");
        let _ = write!(report, "; flight history session={id} {row}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_and_uses_latest_recording() {
        let mut history = History::default();
        for number in 0..=LIMIT {
            history.record(number, number.to_string());
        }
        assert_eq!(history.0.len(), LIMIT);
        assert_eq!(history.latest(0), None);
        history.record(7, "new".into());
        assert_eq!(history.latest(7), Some("new"));
    }

    #[test]
    fn appends_only_enabled_session_and_identifies_missing_lists() {
        let mut report = String::from("DRED");
        append_session(None, 77, &mut report);
        assert_eq!(report, "DRED");
        append_session(Some("debug"), 78, &mut report);
        assert_eq!(report, "DRED; flight history session=debug list unavailable");
        record(77, 8, "compute", 99, 1, &[], [].iter());
        append_session(Some("debug"), 77, &mut report);
        assert!(report.ends_with("session=debug submission=8 queue=compute fence=99 list=1 pipelines=0 textures=0"));
    }

    #[test]
    fn bounds_samples_and_matches_stopped_list() {
        let textures: Vec<usize> = (0..25).collect();
        let pipelines = vec![std::sync::Arc::<str>::from("compute abc"); 30];
        record(91, 42, "graphics", 17, 2, &pipelines, textures.iter());
        let history = HISTORY.lock().unwrap();
        let row = history.latest(91).unwrap();
        assert!(row.starts_with("submission=42 queue=graphics fence=17 list=2 pipelines=30 textures=25"));
        assert_eq!(row.matches(" texture=").count(), SAMPLE);
        assert_eq!(row.matches("compute abc").count(), SAMPLE);
        assert_eq!(history.latest(90), None);
    }
}
