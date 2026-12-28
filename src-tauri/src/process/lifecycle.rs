//! Stop, abort and idle retirement. Only the exit watcher reaps the child.

use super::platform::force_stop;
use super::signals::{is_terminal_status, push_stderr, set_status, tail_snapshot};
use super::{
    AbortOutcome, AgentEvent, EventSink, PendingSpawn, ProcessError, ProcessManager, RegistryEntry,
    RuntimeStatus, SessionProcess, SessionSnapshot, StartupSignal, StdinMsg, is_live_status, lock,
};
use serde_json::{Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

/// The lifecycle status does not distinguish an idle child from a running turn.
fn idle_state(state: &Value) -> bool {
    state["isStreaming"] == false
        && state["isCompacting"] == false
        && state["pendingMessageCount"].as_u64() == Some(0)
        && state["isRetrying"] != true
}

#[test]
fn hibernation_requires_positive_idle_evidence() {
    let idle =
        serde_json::json!({"isStreaming":false,"isCompacting":false,"pendingMessageCount":0});
    assert!(idle_state(&idle));
    assert!(!idle_state(&Value::Null));
    for key in [
        "isStreaming",
        "isCompacting",
        "isRetrying",
        "pendingMessageCount",
    ] {
        let mut active = idle.clone();
        active[key] = if key == "pendingMessageCount" {
            Value::from(1)
        } else {
            Value::Bool(true)
        };
        assert!(!idle_state(&active));
    }
}

impl ProcessManager {
    /// Unlike an explicit stop this cannot cancel a spawn or interrupt work.
    /// A concurrent command holds an Arc during its send and advances activity
    /// even if it completes while the idle probe is still on the wire.
    pub fn hibernate_idle(&self, key: &str) -> bool {
        let session = {
            let sessions = lock(&self.sessions);
            let Some(RegistryEntry::Live(session)) = sessions.get(key) else {
                return false;
            };
            if !lock(&session.pending).is_empty() {
                return false;
            }
            session.clone()
        };
        let revision = session.activity.load(Ordering::SeqCst);
        let Ok(reply) = self.send(key, "get_state", Map::new()) else {
            return false;
        };
        if !reply.success || !reply.data.as_ref().is_some_and(idle_state) {
            return false;
        }
        {
            let mut sessions = lock(&self.sessions);
            let Some(RegistryEntry::Live(current)) = sessions.get(key) else {
                return false;
            };
            if !Arc::ptr_eq(current, &session)
                || Arc::strong_count(current) != 2
                || session.activity.load(Ordering::SeqCst) != revision
                || !lock(&session.pending).is_empty()
                || is_terminal_status(*lock(&session.status))
            {
                return false;
            }
            sessions.remove(key);
        }
        self.close_live(key, &session);
        true
    }

    /// Stops the session's child: stdin EOF, then signal the whole process tree
    /// after the grace periods. Idempotent, like `stopAndWait` for a dead child.
    pub fn stop_and_wait(&self, key: &str) -> Result<(), ProcessError> {
        enum Target {
            Live(Arc<SessionProcess>),
            Pending(Arc<PendingSpawn>),
            None,
        }
        let target = {
            let mut sessions = lock(&self.sessions);
            if let Some(pending) = Self::flag_pending_cancel(&mut sessions, key) {
                Target::Pending(pending)
            } else {
                match sessions.remove(key) {
                    Some(RegistryEntry::Live(session)) => Target::Live(session),
                    _ => Target::None,
                }
            }
        };
        let session = match target {
            Target::None => return Ok(()),
            Target::Pending(pending) => {
                // The spawn owns cleanup; wait (bounded) until it has killed its
                // child and left the registry so a stop cannot race a late
                // registration. A synchronous stop from the spawn owner's own
                // sink callback cannot wait for itself: the owner is guaranteed
                // to see the flag and clean up as soon as the callback returns.
                pending.wake_cancel();
                if !pending.is_owner_thread() && !pending.wait_finished(self.pending_stop_timeout())
                {
                    return Err(ProcessError::StopTimeout(key.to_string()));
                }
                return Ok(());
            }
            Target::Live(session) => session,
        };
        self.close_live(key, &session);
        Ok(())
    }

    fn close_live(&self, key: &str, session: &SessionProcess) {
        // Set before closing stdin: the exit watcher reads it to tell a deliberate
        // stop (Stopped) from an unexpected exit (Crashed).
        session.stopping.store(true, Ordering::SeqCst);
        lock(&session.pending).clear();
        let _ = session.stdin.send(StdinMsg::Close);
        force_stop(session.pid, &session.exit, &self.timeouts);
        if !session.exit.wait(Duration::from_millis(0)) {
            // The child ignored even the force kill. It is no longer addressable
            // through the manager, so report the terminal state explicitly.
            set_status(
                &self.sink,
                key,
                &session.status,
                RuntimeStatus::Stopped,
                None,
            );
        }
    }

    /// S2 of `turn-continuity.md`: stops the current turn through pi's own
    /// `abort`, so the turn lands in the transcript with its own stop reason
    /// instead of dying with the process.
    ///
    /// Order, and every step matters:
    ///
    /// 1. Reset the settlement latch, so only this stop can release it.
    /// 2. Write the `abort` frame — one correlated request, like every other
    ///    command; pi answers it only once the session is idle
    ///    (`docs/rpc-commands.md`), which is the settlement signal of a stop with
    ///    no turn in flight.
    /// 3. Wait up to `abort_grace` (2 s) for the latch: `turn_end` with
    ///    `stopReason: "aborted"`, the successful `abort` answer, or the child's
    ///    exit. Two seconds because pi closes an aborted turn in-process — no
    ///    model call, no tool wait — so the grace only covers flushing its
    ///    frames; the kill fallback below them costs up to 2.5 s more, and a stop
    ///    that never returned would be worse than a kill.
    /// 4. On settlement the child is *not* touched: it keeps its transcript, its
    ///    registry entry and its stdin, and reads `Ready` again. That is the
    ///    point of S2 — a stop is a pause, not the end of the session.
    /// 5. On timeout, or on a child that died while waiting, fall through to
    ///    `stop_and_wait`: today's kill, unchanged.
    ///
    /// Idempotent like `stop_and_wait`: a key with no child is nothing to abort
    /// and nothing to kill.
    pub fn abort_and_wait(&self, key: &str) -> Result<AbortOutcome, ProcessError> {
        enum Target {
            Live(Arc<SessionProcess>),
            Pending(Arc<PendingSpawn>),
            None,
        }
        let target = {
            let mut sessions = lock(&self.sessions);
            if let Some(pending) = Self::flag_pending_cancel(&mut sessions, key) {
                Target::Pending(pending)
            } else {
                match sessions.get(key) {
                    Some(RegistryEntry::Live(session)) => Target::Live(session.clone()),
                    _ => Target::None,
                }
            }
        };
        let session = match target {
            Target::None => return Ok(AbortOutcome::NotRunning),
            Target::Pending(pending) => {
                // There is no turn to settle yet; a stop during startup must
                // cancel the pending child rather than report NotRunning and
                // leave it to register afterwards.
                pending.wake_cancel();
                if !pending.is_owner_thread() && !pending.wait_finished(self.pending_stop_timeout())
                {
                    return Err(ProcessError::StopTimeout(key.to_string()));
                }
                return Ok(AbortOutcome::Killed);
            }
            Target::Live(session) => session,
        };
        session.settled.reset();
        let encoded = lock(&session.codec).encode_request("abort", Map::new());
        if session.stdin.send(StdinMsg::Line(encoded.line)).is_err() {
            // stdin is gone: the child cannot settle anything any more, so the
            // only honest answer is the kill path (which also unregisters it).
            self.stop_and_wait(key)?;
            return Ok(AbortOutcome::Killed);
        }
        if !session.settled.wait(self.timeouts.abort_grace)
            || session.exit.wait(Duration::from_millis(0))
        {
            // No settlement in time, or the child left while we waited: kill it
            // exactly as a stop always did.
            self.stop_and_wait(key)?;
            return Ok(AbortOutcome::Killed);
        }
        // The turn closed on pi's terms: the session stays alive and idle.
        set_status(&self.sink, key, &session.status, RuntimeStatus::Ready, None);
        Ok(AbortOutcome::Settled)
    }

    pub(crate) fn owns_approval(&self, key: &str, header: &str) -> bool {
        let current = {
            let sessions = lock(&self.sessions);
            let Some(RegistryEntry::Live(child)) = sessions.get(key) else {
                return false;
            };
            child.clone()
        };
        current.mcp_origin == header
            && !current.stopping.load(Ordering::Acquire)
            && matches!(
                *lock(&current.status),
                RuntimeStatus::Ready | RuntimeStatus::Running
            )
    }

    /// Status of a live session, `None` when nothing is running under `key`.
    pub fn status(&self, key: &str) -> Option<SessionSnapshot> {
        enum EntrySnapshot {
            Live(Arc<SessionProcess>),
            Pending(Arc<PendingSpawn>),
        }
        let entry = {
            let sessions = lock(&self.sessions);
            match sessions.get(key) {
                Some(RegistryEntry::Live(session)) => EntrySnapshot::Live(session.clone()),
                Some(RegistryEntry::Pending(pending)) => EntrySnapshot::Pending(pending.clone()),
                None => return None,
            }
        };
        match entry {
            EntrySnapshot::Pending(pending) => Some(SessionSnapshot {
                status: RuntimeStatus::Spawning,
                pid: pending.pid().unwrap_or(0),
                error: None,
            }),
            EntrySnapshot::Live(session) => {
                let status = *lock(&session.status);
                let error = if status == RuntimeStatus::Crashed {
                    Some(tail_snapshot(&session.stderr_tail).join("\n"))
                        .filter(|text| !text.is_empty())
                } else {
                    None
                };
                Some(SessionSnapshot {
                    status,
                    pid: session.pid,
                    error,
                })
            }
        }
    }

    /// Stops every session. Called when the app exits: the children die with
    /// the host (S1).
    pub fn stop_all(&self) {
        let keys: Vec<String> = lock(&self.sessions).keys().cloned().collect();
        for key in keys {
            let _ = self.stop_and_wait(&key);
        }
    }

    /// Ids of the sessions that currently have a live child (`Spawning`,
    /// `Ready` or `Running`), sorted so the answer is stable across calls. Reads
    /// the registry only: this never spawns or touches a process (S5,
    /// `live_session_ids`). A pending start counts until a stop cancels it.
    pub fn live_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = lock(&self.sessions)
            .iter()
            .filter_map(|(key, entry)| match entry {
                RegistryEntry::Live(session) => {
                    is_live_status(*lock(&session.status)).then(|| key.clone())
                }
                RegistryEntry::Pending(pending) => {
                    (!pending.cancelled.load(Ordering::SeqCst)).then(|| key.clone())
                }
            })
            .collect();
        ids.sort();
        ids
    }
}

/// The watcher owns the child but only the individual signals of a session:
/// holding the session itself here would make idle retirement impossible.
pub(super) fn watch_exit(
    mut child: std::process::Child,
    session: &SessionProcess,
    key: &str,
    sink: &EventSink,
    reservation: &Arc<PendingSpawn>,
    startup_tx: mpsc::Sender<StartupSignal>,
    ready: Arc<AtomicBool>,
) {
    let sink = Arc::clone(sink);
    let key_owned = key.to_string();
    let status = Arc::clone(&session.status);
    let stopping = Arc::clone(&session.stopping);
    let stderr_tail = Arc::clone(&session.stderr_tail);
    let pending = Arc::clone(&session.pending);
    let exit = Arc::clone(&session.exit);
    let settled = Arc::clone(&session.settled);
    let reservation = Arc::clone(reservation);
    thread::spawn(move || {
        let code = child.wait().ok().and_then(|status| status.code());
        // Nobody can answer a pending request once the child is gone.
        lock(&pending).clear();
        // A cancelled reservation is a deliberate stop even if the exit
        // beats the stop's `stopping` store; never call it a crash.
        let deliberate =
            stopping.load(Ordering::SeqCst) || reservation.cancelled.load(Ordering::SeqCst);
        let final_status = if deliberate {
            RuntimeStatus::Stopped
        } else {
            RuntimeStatus::Crashed
        };
        // A child that never became ready has no running session to
        // report an exit for: its startup owner decides the outcome.
        if deliberate || ready.load(Ordering::SeqCst) {
            set_status(&sink, &key_owned, &status, final_status, None);
            sink(
                &key_owned,
                &AgentEvent::ProcessExit {
                    code,
                    stderr_tail: tail_snapshot(&stderr_tail),
                },
            );
        } else {
            // A child that never became ready has no running session to
            // report an exit for: its startup owner decides the outcome,
            // but the exit code still explains the failure.
            push_stderr(
                &stderr_tail,
                format!(
                    "pi exited before ready (code {})",
                    code.map_or_else(|| "none".to_string(), |code| code.to_string())
                ),
            );
        }
        exit.mark(code);
        // A dead child settles nothing any more: releasing a stop that is
        // waiting on it here is what keeps a crash from costing the whole
        // abort grace.
        settled.fire();
        let _ = startup_tx.send(StartupSignal::Exited);
    });
}
