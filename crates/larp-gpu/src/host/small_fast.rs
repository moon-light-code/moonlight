//! Submission-local scratch for full-buffer uploads. Readbacks stay on graphics.

use super::{CopyClass, CopySpan, FastMap, Host, PreludeSends, Reuse};
use crate::shadow::{self, OwnedSend};
use std::collections::VecDeque;
use std::sync::OnceLock;
use windows::core::Interface;

pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VODKA_SMALL_FAST").is_some_and(|v| v == "1"))
}

/// The submit lock serializes pushes. Release every newly completed lease
/// before opening a list, even when more than one allocator can now reset.
pub(super) struct Pool<T> {
    lists: VecDeque<T>,
    ready: usize,
}

impl<T> Pool<T> {
    pub(super) const fn new() -> Self {
        Self {
            lists: VecDeque::new(),
            ready: 0,
        }
    }

    pub(super) fn push(&mut self, entry: T) {
        self.lists.push_back(entry);
    }

    pub(super) fn take(
        &mut self,
        finished: u64,
        fast: bool,
        tag: impl Fn(&T) -> u64,
        release: impl Fn(&mut T),
    ) -> Option<T> {
        if !fast {
            for entry in self.lists.iter_mut().filter(|e| tag(e) <= finished) {
                release(entry);
            }
            let i = self.lists.iter().position(|e| tag(e) <= finished)?;
            return self.lists.swap_remove_back(i);
        }
        while let Some(entry) = self.lists.get_mut(self.ready) {
            if tag(entry) > finished {
                break;
            }
            release(entry);
            self.ready += 1;
        }
        self.ready = self.ready.checked_sub(1)?;
        self.lists.pop_front()
    }
}

#[derive(Default)]
struct Scratch {
    sends: Vec<OwnedSend>,
    covered: FastMap<usize, u64>,
    spans: Vec<CopySpan>,
}

/// Each write starts at zero. Later writes therefore cover a single prefix
/// per resource. Walk backwards and emit only the remaining tails, in the
/// original order. This assumption does not hold for heap or piece uploads.
fn plan_prefixes(
    uploads: impl ExactSizeIterator<Item = (usize, u64)> + DoubleEndedIterator,
    covered: &mut FastMap<usize, u64>,
    spans: &mut Vec<CopySpan>,
) {
    covered.clear();
    spans.clear();
    spans.reserve(uploads.len());
    for (copy, (dest, to)) in uploads.enumerate().rev() {
        let from = covered.entry(dest).or_default();
        if *from < to {
            spans.push(CopySpan {
                copy,
                from: *from,
                to,
            });
            *from = to;
        }
    }
}

impl Host {
    pub(super) fn small_send_fast(&self, number: u64, coalesce: Option<&mut PreludeSends>) {
        thread_local! {
            static SCRATCH: std::cell::RefCell<Scratch> = std::cell::RefCell::default();
        }
        let mut scratch = SCRATCH.take();
        let mut up = shadow::owned_sends_swap(number, scratch.sends);
        if !up.is_empty() {
            let readbacks = up.extract_if(.., |s| s.copy.readback().is_some()).collect();
            crate::poolheap::send(self);
            if !up.is_empty() {
                self.copies_behind_tiles();
                {
                    let _zone = larp_tracy::zone!("copy_send");
                    plan_prefixes(
                        up.iter().map(|s| (s.copy.buffer.as_raw() as usize, s.len)),
                        &mut scratch.covered,
                        &mut scratch.spans,
                    );
                    if !scratch.spans.is_empty() {
                        // Object and Taken share one CopyGroup target.
                        self.record_copies(number, CopyClass::Object, |open| {
                            for span in scratch.spans.iter().rev() {
                                let s = &up[span.copy];
                                let class = if s.copy.uploaded() {
                                    CopyClass::Object
                                } else {
                                    CopyClass::Taken
                                };
                                open.copy(
                                    class,
                                    &s.copy.buffer,
                                    span.from,
                                    &s.upload,
                                    s.offset + span.from,
                                    span.to - span.from,
                                );
                            }
                        });
                    }
                }
                retire_uploads(number, &mut up);
            }
            self.readback_up_send(number, readbacks, coalesce);
        }
        up.reuse();
        scratch.sends = up;
        scratch.covered.reuse();
        scratch.spans.reuse();
        SCRATCH.set(scratch);
    }
}

/// Called under the submit lock, outside sweeps, after STARTED and before
/// this submission can land. Keep the shadows in one box. Standalone uploads
/// still need individual raw entries for drop_retired's resource reaper.
fn retire_uploads(number: u64, up: &mut Vec<OwnedSend>) {
    use super::{RETIRED, RETIREMENTS, Retired};
    debug_assert_eq!(super::started(), number);
    debug_assert!(super::finished() < number);
    let mut shadows = Vec::with_capacity(up.len());
    let mut raw = Vec::new();
    for send in up.drain(..) {
        if send.own_buffer() {
            raw.push((number, Retired(Box::new(send.upload))));
        }
        shadows.push(send.copy);
    }
    RETIREMENTS[1].fetch_add(
        (raw.len() + shadows.len()) as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
    let batch = Retired(Box::new(shadows));
    let mut retired = RETIRED.lock().unwrap_or_else(|e| e.into_inner());
    retired.extend(raw);
    retired.push((number, batch));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_tails_match_last_writer_and_reuse_storage() {
        let mut covered = FastMap::default();
        let mut spans = Vec::new();
        let mut uploads: Vec<_> = (0..257).rev().map(|i| (i, 10)).collect();
        uploads.extend([(9, 7), (8, 12), (9, 4), (9, 0), (9, 5)]);
        for slice in [uploads.as_slice(), &uploads[257..], &[]] {
            plan_prefixes(slice.iter().copied(), &mut covered, &mut spans);
            let mut actual = vec![[None; 12]; 257];
            let mut expected = actual.clone();
            for (i, &(dest, len)) in slice.iter().enumerate() {
                expected[dest][..len as usize].fill(Some(i));
            }
            for span in &spans {
                let (dest, len) = slice[span.copy];
                assert_eq!(span.to, len);
                for byte in &mut actual[dest][span.from as usize..span.to as usize] {
                    assert!(byte.replace(span.copy).is_none());
                }
            }
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn disabled_pool_keeps_first_match_and_swap_remove_order() {
        let mut pool = Pool::new();
        for id in 0..4 {
            pool.push((id, true));
        }
        for expected in [0, 3, 2, 1] {
            let got = pool.take(3, false, |e| e.0, |e| e.1 = false);
            assert_eq!(got, Some((expected, false)));
        }
    }

    #[test]
    fn leases_release_once_at_completion_before_reuse() {
        let mut pool = Pool::new();
        for tag in [1, 1, 3] {
            pool.push((tag, true));
        }
        let mut take = |done| pool.take(done, true, |e| e.0, |e| assert!(std::mem::take(&mut e.1)));
        assert_eq!(take(0), None);
        assert_eq!(take(1), Some((1, false)));
        assert_eq!(take(2), Some((1, false)));
        assert_eq!(take(2), None);
        assert_eq!(take(3), Some((3, false)));
    }
}
