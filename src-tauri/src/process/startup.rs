//! One reservation spans the initial startup attempt and at most one retry.

use super::launch::{SpawnLayout, build_command, delegation_for_spawn};
use super::lifecycle::watch_exit;
use super::platform::force_stop;
use super::signals::{push_stderr, set_status, tail_snapshot};
use super::transport::connect_pipes;
use super::{
    AgentEvent, ExitSignal, FrameCodec, PendingRequests, PendingSpawn, ProcessError,
    ProcessManager, RegistryEntry, RuntimeStatus, STARTUP_MAX_ATTEMPTS, SessionModel,
    SessionProcess, SpawnReport, StartupOutcome, StartupSignal, StdinMsg, TurnSettled, lock,
};
use crate::rpc::{STARTUP_PROBE_COMMAND, STARTUP_PROBE_ID};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{
    Arc, Mutex,
    mpsc::{self, RecvTimeoutError},
};
use std::time::{Duration, Instant};

impl ProcessManager {
    /// Spawns one headless pi for `key` and waits for readiness, with the single
    /// crash retry. `Err` means the spawn could not even be attempted (already
    /// running); a failed startup is reported inside `SpawnReport`.
    /// `model` is what the composer chose (S7 of `pi-runtime.md`) plus the
    /// persisted effort (S2 of `composer-inputs.md`), decided per spawn.
    pub fn spawn(
        &self,
        key: &str,
        pi_binary: &str,
        session_file: &Path,
        model: SessionModel<'_>,
        cwd: &Path,
    ) -> Result<SpawnReport, ProcessError> {
        // S3: one live process per session. Reserve the key before releasing the
        // registry lock and keep that reservation across the readiness wait and
        // the single crash retry, so a concurrent spawn (or an open racing a
        // start) can never create a second child for the same key. If a previous
        // child already crashed or stopped, evict its stale snapshot so
        // reopening recovers cleanly instead of failing forever with
        // `AlreadyRunning`.
        let pending = self.reserve_start(key)?;
        let mut attempt = 1;
        let report = loop {
            if pending.cancelled.load(Ordering::SeqCst) {
                break SpawnReport {
                    outcome: StartupOutcome::Aborted,
                    pid: None,
                    status: RuntimeStatus::Stopped,
                    stderr_tail: Vec::new(),
                };
            }
            let report = self.spawn_once(key, pi_binary, session_file, model, cwd, &pending);
            match report.outcome {
                // A crash before ready is often transient (an AV lock, a
                // momentary ENOENT): retry exactly once. A timeout is not
                // retried — respawning would just burn another full deadline.
                StartupOutcome::Crashed if attempt < STARTUP_MAX_ATTEMPTS => {
                    if pending.cancelled.load(Ordering::SeqCst) {
                        let status = Mutex::new(report.status);
                        set_status(&self.sink, key, &status, RuntimeStatus::Stopped, None);
                        break SpawnReport {
                            outcome: StartupOutcome::Aborted,
                            pid: report.pid,
                            status: RuntimeStatus::Stopped,
                            stderr_tail: report.stderr_tail,
                        };
                    }
                    attempt += 1;
                }
                _ => break report,
            }
        };
        self.release_pending(key, &pending);
        Ok(report)
    }

    fn launch_pi(
        &self,
        mcp_origin: &str,
        pi_binary: &str,
        session_file: &Path,
        model: SessionModel<'_>,
        cwd: &Path,
    ) -> std::io::Result<std::process::Child> {
        // S3/S8 of `agent-profiles.md`: the delegation gate is decided HERE, per
        // spawn, from the file on disk — never cached at boot, so the switch the
        // human flipped a second ago is the one this session obeys. A session
        // that is already running keeps what it started with: pi loads `-e` once
        // and has no way to unload an extension.
        let delegation = delegation_for_spawn(
            self.data_dir.as_deref(),
            self.subagents_extension.as_deref(),
            session_file,
        );

        build_command(
            pi_binary,
            session_file,
            model,
            cwd,
            SpawnLayout {
                ask_extension: self.ask_extension.as_deref(),
                tool_image_context_extension: self.tool_image_context_extension.as_deref(),
                compaction_extension: self.compaction_extension.as_deref(),
                permissions_extension: self.permissions_extension.as_deref(),
                task_access: self.task_access.as_ref(),
                subagents_extension: delegation.extension.as_deref(),
                data_dir: self.data_dir.as_deref(),
                session_id: Some(mcp_origin),
                delegating: delegation.routing_table,
            },
        )
        .spawn()
    }

    /// One spawn attempt: start the child, wait for readiness, and either
    /// register the live session or reap what is left of it.
    fn spawn_once(
        &self,
        key: &str,
        pi_binary: &str,
        session_file: &Path,
        model: SessionModel<'_>,
        cwd: &Path,
        reservation: &Arc<PendingSpawn>,
    ) -> SpawnReport {
        // Announce the attempt before anything can fail (S4).
        (self.sink)(
            key,
            &AgentEvent::ProcessStatus {
                status: RuntimeStatus::Spawning,
                error: None,
            },
        );
        let status = Arc::new(Mutex::new(RuntimeStatus::Spawning));
        let stopping = Arc::new(AtomicBool::new(false));
        let ready = Arc::new(AtomicBool::new(false));
        let stderr_tail = Arc::new(Mutex::new(VecDeque::<String>::new()));
        let exit = Arc::new(ExitSignal::new());
        // S2 of `turn-continuity.md`: the latch a stop waits on. It belongs to the
        // child, so a stop that settles never has to kill it.
        let settled = Arc::new(TurnSettled::default());
        let pending = Arc::new(PendingRequests::default());
        let (startup_tx, startup_rx) = mpsc::channel::<StartupSignal>();
        if !reservation.install_attempt(startup_tx.clone(), Arc::clone(&stopping)) {
            reservation.clear_attempt();
            set_status(&self.sink, key, &status, RuntimeStatus::Stopped, None);
            return SpawnReport {
                outcome: StartupOutcome::Aborted,
                pid: None,
                status: RuntimeStatus::Stopped,
                stderr_tail: tail_snapshot(&stderr_tail),
            };
        }

        let mcp_origin = crate::privilege::origin::issue(key);
        let mut child = match self.launch_pi(&mcp_origin, pi_binary, session_file, model, cwd) {
            Ok(child) => child,
            Err(err) => {
                reservation.clear_attempt();
                let canceled = reservation.cancelled.load(Ordering::SeqCst);
                let message = format!("failed to spawn pi ({pi_binary}): {err}");
                push_stderr(&stderr_tail, message.clone());
                let (outcome, final_status, error) = if canceled {
                    (StartupOutcome::Aborted, RuntimeStatus::Stopped, None)
                } else {
                    (
                        StartupOutcome::Crashed,
                        RuntimeStatus::Crashed,
                        Some(message),
                    )
                };
                set_status(&self.sink, key, &status, final_status, error);
                return SpawnReport {
                    outcome,
                    pid: None,
                    status: final_status,
                    stderr_tail: tail_snapshot(&stderr_tail),
                };
            }
        };
        let pid = child.id();
        reservation.set_pid(pid);
        let (stdin_tx, stdin_rx) = mpsc::channel::<StdinMsg>();
        let session = SessionProcess {
            mcp_origin,
            activity: AtomicU64::new(0),
            pid,
            stdin: stdin_tx,
            codec: Mutex::new(FrameCodec::new()),
            pending,
            status,
            stopping,
            stderr_tail,
            exit,
            settled,
        };
        connect_pipes(
            &mut child,
            &session,
            key,
            &self.sink,
            stdin_rx,
            &startup_tx,
            &ready,
        );
        watch_exit(
            child,
            &session,
            key,
            &self.sink,
            reservation,
            startup_tx,
            ready,
        );
        let outcome = self.await_startup(&startup_rx, &session.stdin, reservation);
        self.finish_startup(key, session, reservation, outcome)
    }

    fn finish_startup(
        &self,
        key: &str,
        session: SessionProcess,
        reservation: &Arc<PendingSpawn>,
        outcome: StartupOutcome,
    ) -> SpawnReport {
        let pid = session.pid;
        match outcome {
            StartupOutcome::Ready => {
                let session = Arc::new(session);
                // Swap the reservation for the live session atomically. If a
                // stop cancelled the reservation while readiness was arriving,
                // do not register it: tear the child down and report Aborted.
                let registered = {
                    let mut sessions = lock(&self.sessions);
                    let ours = matches!(
                        sessions.get(key),
                        Some(RegistryEntry::Pending(existing))
                            if Arc::ptr_eq(existing, reservation)
                    );
                    if ours && !reservation.cancelled.load(Ordering::SeqCst) {
                        sessions.insert(key.to_string(), RegistryEntry::Live(Arc::clone(&session)));
                        true
                    } else {
                        false
                    }
                };
                reservation.clear_attempt();
                if registered {
                    let final_status =
                        set_status(&self.sink, key, &session.status, RuntimeStatus::Ready, None);
                    let outcome = match final_status {
                        RuntimeStatus::Ready => StartupOutcome::Ready,
                        RuntimeStatus::Stopped => StartupOutcome::Aborted,
                        _ => StartupOutcome::Crashed,
                    };
                    SpawnReport {
                        outcome,
                        pid: Some(pid),
                        status: final_status,
                        stderr_tail: tail_snapshot(&session.stderr_tail),
                    }
                } else {
                    session.stopping.store(true, Ordering::SeqCst);
                    let _ = session.stdin.send(StdinMsg::Close);
                    force_stop(pid, &session.exit, &self.timeouts);
                    let tail = tail_snapshot(&session.stderr_tail);
                    set_status(
                        &self.sink,
                        key,
                        &session.status,
                        RuntimeStatus::Stopped,
                        None,
                    );
                    SpawnReport {
                        outcome: StartupOutcome::Aborted,
                        pid: Some(pid),
                        status: RuntimeStatus::Stopped,
                        stderr_tail: tail,
                    }
                }
            }
            _ => {
                // A stop that raced the failure wins: cancellation is never
                // reported as a crash.
                let cancelled = outcome == StartupOutcome::Aborted
                    || reservation.cancelled.load(Ordering::SeqCst);
                if cancelled {
                    session.stopping.store(true, Ordering::SeqCst);
                }
                reservation.clear_attempt();
                // Close stdin, then reap the whole tree: a timed-out or crashed
                // attempt must leave no process behind for the retry to inherit.
                let _ = session.stdin.send(StdinMsg::Close);
                force_stop(pid, &session.exit, &self.timeouts);
                let tail = tail_snapshot(&session.stderr_tail);
                let (outcome, final_status, error) = if cancelled {
                    (StartupOutcome::Aborted, RuntimeStatus::Stopped, None)
                } else {
                    (
                        outcome,
                        RuntimeStatus::Crashed,
                        Some(tail.join("\n")).filter(|text| !text.trim().is_empty()),
                    )
                };
                set_status(&self.sink, key, &session.status, final_status, error);
                SpawnReport {
                    outcome,
                    pid: Some(pid),
                    status: final_status,
                    stderr_tail: tail,
                }
            }
        }
    }

    /// Waits for the readiness probe's correlated answer until the deadline,
    /// resending the probe because early stdin writes can race pi's reader.
    fn await_startup(
        &self,
        startup: &mpsc::Receiver<StartupSignal>,
        stdin: &mpsc::Sender<StdinMsg>,
        reservation: &PendingSpawn,
    ) -> StartupOutcome {
        let probe =
            format!("{{\"type\":\"{STARTUP_PROBE_COMMAND}\",\"id\":\"{STARTUP_PROBE_ID}\"}}\n");
        let tick = self.timeouts.probe_interval.max(Duration::from_millis(1));
        let deadline = Instant::now() + self.timeouts.ready;
        let mut next_probe = Instant::now();
        loop {
            if reservation.cancelled.load(Ordering::SeqCst) {
                return StartupOutcome::Aborted;
            }
            let now = Instant::now();
            if now >= next_probe {
                if stdin.send(StdinMsg::Line(probe.clone())).is_err() {
                    // stdin is already gone: the child cannot answer any more.
                    return if reservation.cancelled.load(Ordering::SeqCst) {
                        StartupOutcome::Aborted
                    } else {
                        StartupOutcome::Crashed
                    };
                }
                next_probe = now + tick;
            }
            if now >= deadline {
                return StartupOutcome::Timeout;
            }
            match startup.recv_timeout((deadline - now).min(tick)) {
                Ok(StartupSignal::Ready) => {
                    return if reservation.cancelled.load(Ordering::SeqCst) {
                        StartupOutcome::Aborted
                    } else {
                        StartupOutcome::Ready
                    };
                }
                Ok(StartupSignal::Exited) => {
                    return if reservation.cancelled.load(Ordering::SeqCst) {
                        StartupOutcome::Aborted
                    } else {
                        StartupOutcome::Crashed
                    };
                }
                Ok(StartupSignal::Aborted) => return StartupOutcome::Aborted,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    return if reservation.cancelled.load(Ordering::SeqCst) {
                        StartupOutcome::Aborted
                    } else {
                        StartupOutcome::Crashed
                    };
                }
            }
        }
    }
}
