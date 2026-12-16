//! One-shot process exit, per-turn settlement and terminal status ordering.

use super::{AgentEvent, EventSink, RuntimeStatus, STDERR_TAIL_LINES, lock};
use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

/// One-shot exit latch so any thread can wait for the child to be reaped
/// without holding the `Child` handle itself.
#[derive(Default)]
pub(super) struct ExitSignal {
    code: Mutex<Option<Option<i32>>>,
    latched: Condvar,
}

impl ExitSignal {
    pub(super) fn new() -> ExitSignal {
        ExitSignal::default()
    }

    /// True when the child has exited (already, or within `timeout`).
    pub(super) fn wait(&self, timeout: Duration) -> bool {
        let guard = lock(&self.code);
        let (guard, _) = self
            .latched
            .wait_timeout_while(guard, timeout, |code| code.is_none())
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.is_some()
    }

    pub(super) fn mark(&self, code: Option<i32>) {
        *lock(&self.code) = Some(code);
        self.latched.notify_all();
    }
}

/// Settlement latch of one session's current run (S2 of `turn-continuity.md`).
///
/// A stop asks pi to `abort` and then waits here instead of killing the child.
/// pi is what fires it, and it fires on any of the three frames that mean the
/// run this stop asked about is over:
///
/// - `turn_end` with `stopReason: "aborted"` — the turn closed on pi's terms,
///   carrying the reason the UI announces;
/// - a successful `abort` response — pi answers that request only once the
///   session is idle (`docs/rpc-commands.md`), which also covers a stop with no
///   turn in flight;
/// - the child's exit — a dead child has nothing left to settle.
///
/// It is reset before every stop, so only the settlement of *this* stop can
/// release it.
#[derive(Default)]
pub(super) struct TurnSettled {
    fired: Mutex<bool>,
    settled: Condvar,
}

impl TurnSettled {
    pub(super) fn fire(&self) {
        *lock(&self.fired) = true;
        self.settled.notify_all();
    }

    pub(super) fn reset(&self) {
        *lock(&self.fired) = false;
    }

    /// True when it fired within `timeout`.
    pub(super) fn wait(&self, timeout: Duration) -> bool {
        let guard = lock(&self.fired);
        let (guard, _) = self
            .settled
            .wait_timeout_while(guard, timeout, |fired| !*fired)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard
    }
}

/// Appends one diagnostic line, keeping the tail bounded (S4).
pub(super) fn push_stderr(tail: &Mutex<VecDeque<String>>, line: String) {
    let mut guard = lock(tail);
    while guard.len() >= STDERR_TAIL_LINES {
        guard.pop_front();
    }
    guard.push_back(line);
}

pub(super) fn tail_snapshot(tail: &Mutex<VecDeque<String>>) -> Vec<String> {
    lock(tail).iter().cloned().collect()
}

/// A status from which a live session can never come back. `Crashed` and
/// `Stopped` are terminal, so a late `Ready` racing an exit watcher or a stop
/// must not resurrect the session.
pub(super) fn is_terminal_status(status: RuntimeStatus) -> bool {
    matches!(status, RuntimeStatus::Crashed | RuntimeStatus::Stopped)
}

/// Publishes a lifecycle transition, emitting an event only when the status
/// actually changes so subscribers never see repeated identical states.
/// Terminal statuses are never overwritten by a non-terminal one.
pub(super) fn set_status(
    sink: &EventSink,
    key: &str,
    status: &Mutex<RuntimeStatus>,
    next: RuntimeStatus,
    error: Option<String>,
) -> RuntimeStatus {
    let (changed, current) = {
        let mut guard = lock(status);
        if *guard == next || (is_terminal_status(*guard) && !is_terminal_status(next)) {
            (false, *guard)
        } else {
            *guard = next;
            (true, next)
        }
    };
    if changed {
        sink(
            key,
            &AgentEvent::ProcessStatus {
                status: next,
                error,
            },
        );
    }
    current
}
