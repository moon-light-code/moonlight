//! The counts of loaded mods, across the bottom of the picture while the
//! title loads: for native mods and for VISE plugins, a label, "loaded /
//! found" and a bar, as the pipelines' progress has at the top.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use super::{Band, Panel, Row, Span, Tone};

/// The shortest time the panel is on the screen. Past it, the panel stays
/// until the title gets its input (`crate::pipeline::holding_input`).
const SHOWN_FOR: Duration = Duration::from_secs(12);

/// When the panel was first in a presented picture. Mods load well before
/// there is a window, so its time on the screen counts from here.
static FIRST_PRESENTED: OnceLock<Instant> = OnceLock::new();

pub(super) fn presented() {
    FIRST_PRESENTED.get_or_init(Instant::now);
}

/// One count on the panel: `label`, how many of `of` files are loaded, and
/// a bar.
pub struct Count {
    pub label: &'static str,
    pub of: usize,
    /// Asked again while the panel shows: a plugin host loads its own mods
    /// later.
    pub loaded: Box<dyn Fn() -> usize + Send>,
}

/// Shows each of `counts` with files to load, one under the other, until the
/// title has loaded; nothing when none has any.
pub fn show(mut counts: Vec<Count>) {
    counts.retain(|c| c.of > 0);
    if counts.is_empty() {
        return;
    }
    let spawned = std::thread::Builder::new().name("larp-mods-progress".into()).spawn(move || {
        let mut shown = None;
        loop {
            let now: Vec<(&str, usize, usize)> = counts.iter().map(|c| (c.label, (c.loaded)().min(c.of), c.of)).collect();
            if shown.as_ref() != Some(&now) {
                super::show_at_bottom(panel(&now));
                shown = Some(now);
            }
            std::thread::sleep(Duration::from_millis(250));
            let seen = FIRST_PRESENTED.get().is_some_and(|at| at.elapsed() >= SHOWN_FOR);
            if seen && !crate::pipeline::holding_input() {
                super::hide_bottom();
                return;
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "mods: no thread to show their count");
    }
}

/// A label row and a bar for each `(label, loaded, of)`; `of` is never 0.
fn panel(counts: &[(&str, usize, usize)]) -> Panel {
    const COLUMNS: u16 = 40;
    let rows = counts
        .iter()
        .flat_map(|&(label, loaded, of)| {
            let count = format!("{loaded} / {of}");
            let filled = (loaded * usize::from(u16::MAX) / of) as u16;
            [
                Row {
                    band: Band::Plain,
                    spans: vec![
                        Span { column: 0, text: label.into(), tone: Tone::Text },
                        Span { column: COLUMNS - count.len() as u16, text: count, tone: Tone::Value },
                    ],
                },
                Row {
                    band: Band::Meter { parts: vec![(filled, super::accent_rgb())], mark: None, thick: 4 },
                    spans: Vec::new(),
                },
            ]
        })
        .collect();
    Panel { columns: COLUMNS, rows }
}
