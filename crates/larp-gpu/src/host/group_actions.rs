//! Pure queue action plan shared by the D3D12 send path and the CPU benchmark.
//! It keeps the per-boundary `Signal` calls apart from the list submissions,
//! so a boundary with no lists reuses the previous fence mark instead of
//! signalling again.

/// Action for one group boundary in `Host::send_groups`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum GroupAction {
    /// Submit `lists[start..end]` and signal a fresh fence value.
    ExecuteAndSignal(usize, usize),
    /// No lists ran since the previous group boundary: reuse its fence mark.
    ReusePreviousMark,
    /// Leading empty boundary before any list ran: signal the queue as-is.
    SignalEmpty,
}

/// Plan queue slices and fence signals, including collapsed empty boundaries.
pub(super) fn plan_group_actions(ends: &[usize]) -> impl Iterator<Item = GroupAction> + '_ {
    let mut start = 0;
    ends.iter().enumerate().map(move |(group, &end)| {
        if start != end {
            let action = GroupAction::ExecuteAndSignal(start, end);
            start = end;
            action
        } else if group != 0 {
            GroupAction::ReusePreviousMark
        } else {
            GroupAction::SignalEmpty
        }
    })
}
