//! Standalone CPU benchmark: `rustc --edition=2024 -O bench/warm_submit.rs -o bench/warm_submit.exe`.
//! No game binary, GPU, D3D12 call, shader compile, pipeline lookup, or real fence wait runs here.

#[path = "../crates/larp-gpu/src/host/group_actions.rs"]
mod group_actions;

use group_actions::{GroupAction, plan_group_actions};
use std::hint::black_box;
use std::time::{Duration, Instant};

const RUNS: usize = 100;
const RESOURCES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Draw {
    order: u32,
    pipeline: u16,
    reads: [u16; 2],
    writes: u16,
}

fn warm_input(count: usize) -> Vec<Draw> {
    // These are already-resolved pipeline and resource IDs. The fixed dependency
    // pattern makes draw i read a resource written by draw i-1.
    (0..count)
        .map(|i| Draw {
            order: i as u32,
            pipeline: (i % 32) as u16,
            reads: [
                ((i + RESOURCES - 1) % RESOURCES) as u16,
                ((i + 17) % RESOURCES) as u16,
            ],
            writes: (i % RESOURCES) as u16,
        })
        .collect()
}

fn prepare(draws: &[Draw], commands: &mut Vec<Draw>) {
    // CPU mock for a warm list: copy resolved commands into submit-ready storage.
    // It does not model State::bind, descriptor heaps, or actual command recording.
    commands.clear();
    commands.extend_from_slice(draws);
    black_box(commands.as_slice());
}

fn submit(commands: &[Draw], ends: &[usize], sent: &mut Vec<Draw>, signals: &mut usize) {
    sent.clear();
    *signals = 0;
    let mut start = 0;
    for action in plan_group_actions(ends) {
        match action {
            GroupAction::ExecuteAndSignal(from, to) => {
                sent.extend_from_slice(&commands[from..to]);
                start = to;
                *signals += 1;
            }
            GroupAction::ReusePreviousMark => {}
            GroupAction::SignalEmpty => *signals += 1,
        }
    }
    sent.extend_from_slice(&commands[start..]);
    black_box(sent.as_slice());
    black_box(*signals);
}

fn verify(reference: &[Draw], submitted: &[Draw]) -> Result<(), String> {
    if reference.len() != submitted.len() {
        return Err(format!(
            "draw count {} != {}",
            submitted.len(),
            reference.len()
        ));
    }
    for (i, (expected, actual)) in reference.iter().zip(submitted).enumerate() {
        if expected != actual {
            return Err(format!("draw {i}: expected {expected:?}, got {actual:?}"));
        }
    }
    Ok(())
}

fn summarize(mut samples: Vec<Duration>) -> (Duration, Duration) {
    samples.sort_unstable();
    let len = samples.len();
    (
        samples[len.div_ceil(2) - 1],
        samples[(95 * len).div_ceil(100) - 1],
    )
}

fn run(count: usize) {
    let reference = warm_input(count);
    // A repeated boundary so the collapsed `ReusePreviousMark` arm runs in
    // the timed path, not only in the unit test.
    let ends = [count / 4, count / 4, count / 2];
    let mut commands = Vec::with_capacity(count);
    let mut submitted = Vec::with_capacity(count);
    let mut signals = 0;
    for _ in 0..20 {
        prepare(black_box(&reference), &mut commands);
        submit(black_box(&commands), &ends, &mut submitted, &mut signals);
        verify(&reference, &submitted).expect("warmup order and resource uses");
    }
    assert_eq!(signals, 2, "two executed groups, one collapsed");

    let mut prep = Vec::with_capacity(RUNS);
    let mut send = Vec::with_capacity(RUNS);
    for _ in 0..RUNS {
        let start = Instant::now();
        prepare(black_box(&reference), &mut commands);
        prep.push(start.elapsed());
        let start = Instant::now();
        submit(black_box(&commands), &ends, &mut submitted, &mut signals);
        send.push(start.elapsed());
        verify(&reference, &submitted).expect("exact order and resource uses");
    }
    let (prep_median, prep_p95) = summarize(prep);
    let (send_median, send_p95) = summarize(send);
    println!(
        "{count} draws, {RUNS} runs: CPU mock prepare {prep_median:?} median / {prep_p95:?} p95, mock submit {send_median:?} median / {send_p95:?} p95, group signals {signals}, GPU wait unavailable"
    );
}

fn main() {
    for count in [5_000, 10_000] {
        run(count);
    }
    let reference = warm_input(5_000);
    let mut corrupt = Vec::new();
    let mut signals = 0;
    submit(&reference, &[1_250, 1_250, 2_500], &mut corrupt, &mut signals);
    corrupt.swap(12, 13);
    assert!(
        verify(&reference, &corrupt).is_err(),
        "negative control must catch reordering"
    );
    println!("negative control: swapped draws 12 and 13 detected");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_action_plan_preserves_draw_order_and_resources() {
        for count in [5_000, 10_000] {
            let reference = warm_input(count);
            let ends = [count / 4, count / 4, count / 2];
            let plan: Vec<_> = plan_group_actions(&ends).collect();
            assert_eq!(
                plan,
                [
                    GroupAction::ExecuteAndSignal(0, count / 4),
                    GroupAction::ReusePreviousMark,
                    GroupAction::ExecuteAndSignal(count / 4, count / 2)
                ],
                "the timed plan must keep the collapsed boundary and both groups"
            );
            let mut prepared = Vec::new();
            let mut sent = Vec::new();
            let mut signals = 0;
            prepare(&reference, &mut prepared);
            submit(&prepared, &ends, &mut sent, &mut signals);
            assert_eq!(signals, 2);
            verify(&reference, &sent).unwrap();
        }
    }

    #[test]
    fn negative_control_catches_reordered_draws() {
        let reference = warm_input(5_000);
        let mut sent = Vec::new();
        let mut signals = 0;
        submit(&reference, &[1_250, 1_250, 2_500], &mut sent, &mut signals);
        sent.swap(12, 13);
        assert!(verify(&reference, &sent).unwrap_err().contains("draw 12"));
    }

    #[test]
    fn collapsed_group_mark_reuses_previous_signal() {
        let actions: Vec<_> = plan_group_actions(&[0, 0, 2, 2]).collect();
        assert_eq!(
            actions,
            [
                GroupAction::SignalEmpty,
                GroupAction::ReusePreviousMark,
                GroupAction::ExecuteAndSignal(0, 2),
                GroupAction::ReusePreviousMark
            ]
        );
    }
}
