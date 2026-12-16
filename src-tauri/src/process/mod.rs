// Process module: one headless pi child process per session (spec S3), owned and
// supervised by the Nabla host (S1, S4, S5).
//
// Design notes:
// - Spawn is std::process based: stdin/stdout/stderr are piped and no terminal is
//   ever attached, so nothing visible reaches the user (S1).
// - One process per session, keyed by the session index row (S3).
// - stdout is decoded by `rpc::FrameCodec`; request/response correlation is by
//   request id (a defect of the Stark reference, which had none).
// - Startup is `Spawning -> Ready` behind a correlated probe, with exactly one
//   retry and only for a crash, never for a timeout (FaqFirebase rule).
// - Kill is cross-platform: a whole process group on Unix (`libc::kill(-pid)`),
//   `taskkill /T` on Windows (S5, fixes the Unix-only defect of Stark
//   `process_manager.rs:409`).
// - The child is loaded with Nabla's own extensions (`nabla-ask`, the permission
//   gate) and never inherits the terminal harness's. The permission gate reads
//   the current mode from `<data_dir>/permissions.json` through the
//   `NABLA_DATA_DIR` variable: env is fixed at spawn time, so the MODE is never
//   in it (L4 of `permission-modes.md`).
//
// Wire references (read-only clones):
// - /tmp/nabla-pi-desktops.vYixxw/FaqFirebase/src/main/pi-rpc-manager.ts
//   (lifecycle, probe, retry rule, stop/kill sequencing)
// - /tmp/nabla-pi-desktops.vYixxw/StarkInternationalAI/src-tauri/src/process_manager.rs
//   (spawn args, env allowlist, per-session map, synthetic process_exit)

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::rpc::{
    AgentEvent, Frame, FrameCodec, RpcResponse, RuntimeStatus, STARTUP_PROBE_COMMAND,
    STARTUP_PROBE_ID, StopReason, UiAnswer, encode_ui_response,
};

/// Startup attempts per `spawn()`: the initial try plus one retry, used ONLY
/// when pi crashes before becoming ready. A timeout is never retried: respawning
/// would just burn another full timeout.
/// Mirror: `pi-rpc-manager.ts`, `STARTUP_MAX_ATTEMPTS`.
pub const STARTUP_MAX_ATTEMPTS: usize = 2;

/// Cap on the retained stderr lines per session (S4 "cola de stderr").
/// Mirror: `process_manager.rs` keeps the last 10 stderr lines per session.
pub const STDERR_TAIL_LINES: usize = 20;

/// Timings, injectable so lifecycle tests do not wait out real minutes.
/// Mirror: `pi-rpc-manager.ts`, `PiStartupTimeouts`.
#[derive(Debug, Clone, Copy)]
pub struct Timeouts {
    /// Deadline for the readiness probe's correlated answer.
    pub ready: Duration,
    /// Resend interval of the readiness probe (pi does not read stdin until its
    /// session is bound, so early writes can race).
    pub probe_interval: Duration,
    /// Grace for a child to exit after stdin EOF before it is signalled.
    pub stop_grace: Duration,
    /// Grace after SIGTERM (or `taskkill /T`) before the force kill.
    pub kill_grace: Duration,
    /// Deadline for a request's correlated response.
    pub response: Duration,
    /// Grace for a stopped turn to settle after `abort` (S2 of
    /// `turn-continuity.md`) before the child is killed. Two seconds: pi closes
    /// an aborted turn in-process (it marks the run aborted, unwinds its loop
    /// and answers the request), so nothing here waits on a model or on a tool
    /// to finish. It is long enough for a child that is flushing its frames
    /// through a busy pipe and short enough that a stuck one cannot hold the
    /// stop, whose kill fallback already takes up to `stop_grace + kill_grace`
    /// (2.5 s) on top of it.
    pub abort_grace: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts {
            ready: Duration::from_secs(120),
            probe_interval: Duration::from_millis(750),
            stop_grace: Duration::from_millis(1500),
            kill_grace: Duration::from_millis(1000),
            response: Duration::from_secs(60),
            abort_grace: Duration::from_secs(2),
        }
    }
}

/// Result of one `spawn()`: the startup outcome plus what the caller needs to
/// report it (pid, final status, captured stderr when it failed).
/// Mirror: `pi-rpc-manager.ts`, `spawnAndAwaitReady` outcomes
/// 'ready' | 'crashed' | 'timeout' | 'aborted'.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupOutcome {
    Ready,
    Crashed,
    Timeout,
    // 'aborted' is the deliberate-teardown outcome of the reference state
    // machine (`pi-rpc-manager.ts` `abortStartup`): a stop/shutdown while the
    // spawn is still waiting for readiness cancels the pending attempt instead
    // of leaving an orphan child behind.
    Aborted,
}

/// What one graceful stop ended up doing (S2 of `turn-continuity.md`), so the
/// caller can tell a session that survived from one that had to be killed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbortOutcome {
    /// pi closed the turn on its own: nothing was killed and the session is
    /// still alive and addressable.
    Settled,
    /// pi did not settle within `abort_grace`: the child was stopped exactly as
    /// a stop always did before this feature.
    Killed,
    /// Nothing was running under the key: nothing to abort and nothing to kill.
    NotRunning,
}

#[derive(Debug, Clone)]
pub struct SpawnReport {
    pub outcome: StartupOutcome,
    pub pid: Option<u32>,
    pub status: RuntimeStatus,
    pub stderr_tail: Vec<String>,
}

/// Live snapshot of one session process (S4 restart/status surface).
#[derive(Debug, Clone, PartialEq)]
pub struct SessionSnapshot {
    pub status: RuntimeStatus,
    pub pid: u32,
    /// Captured stderr, reported only once the process is `Crashed` — healthy
    /// pi runs log benign lines to stderr. Mirror: `pi-rpc-manager.ts` `getStatus`.
    pub error: Option<String>,
}

/// Transport failures between Nabla and the child. Plain strings cross the Tauri
/// bridge (see commands.rs); this enum keeps them typed inside Rust.
#[derive(Debug)]
pub enum ProcessError {
    AlreadyRunning(String),
    NotRunning(String),
    Transport(String),
    ResponseTimeout(String),
    /// Waiting for a cancelled pending start to clean up exceeded its bound.
    StopTimeout(String),
}

impl std::fmt::Display for ProcessError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProcessError::AlreadyRunning(key) => {
                write!(f, "a pi process is already running for session {key}")
            }
            ProcessError::NotRunning(key) => {
                write!(f, "no pi process is running for session {key}")
            }
            ProcessError::Transport(msg) => write!(f, "pi rpc transport error: {msg}"),
            ProcessError::ResponseTimeout(msg) => write!(f, "pi rpc response timeout: {msg}"),
            ProcessError::StopTimeout(key) => {
                write!(f, "timed out waiting for session {key} to stop")
            }
        }
    }
}

impl std::error::Error for ProcessError {}

/// Where every forwarded event goes: the session key it belongs to plus the
/// event itself. The command layer turns this into the Tauri `agent-event`
/// envelope (S6); tests collect it in a vector.
pub type EventSink = Arc<dyn Fn(&str, &AgentEvent) + Send + Sync>;

/// One message into the child's stdin writer thread.
enum StdinMsg {
    /// A complete NDJSON line, newline included (the codec owns the framing).
    Line(String),
    /// Close stdin so the child sees EOF (the graceful half of a stop).
    Close,
}

/// Settles the startup attempt that is waiting for readiness.
enum StartupSignal {
    /// The readiness probe's correlated answer arrived.
    Ready,
    /// The child exited before becoming ready: a startup crash.
    Exited,
    /// A stop/shutdown cancelled a spawn that had not registered yet.
    Aborted,
}

/// One-shot exit latch so any thread can wait for the child to be reaped
/// without holding the `Child` handle itself.
#[derive(Default)]
struct ExitSignal {
    code: Mutex<Option<Option<i32>>>,
    latched: Condvar,
}

impl ExitSignal {
    fn new() -> ExitSignal {
        ExitSignal::default()
    }

    /// True when the child has exited (already, or within `timeout`).
    fn wait(&self, timeout: Duration) -> bool {
        let guard = lock(&self.code);
        let (guard, _) = self
            .latched
            .wait_timeout_while(guard, timeout, |code| code.is_none())
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.is_some()
    }

    fn mark(&self, code: Option<i32>) {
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
struct TurnSettled {
    fired: Mutex<bool>,
    settled: Condvar,
}

impl TurnSettled {
    fn fire(&self) {
        *lock(&self.fired) = true;
        self.settled.notify_all();
    }

    fn reset(&self) {
        *lock(&self.fired) = false;
    }

    /// True when it fired within `timeout`.
    fn wait(&self, timeout: Duration) -> bool {
        let guard = lock(&self.fired);
        let (guard, _) = self
            .settled
            .wait_timeout_while(guard, timeout, |fired| !*fired)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard
    }
}

/// Locks without panicking: a poisoned lock in a background thread must not turn
/// into a dead session the host cannot supervise.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Appends one diagnostic line, keeping the tail bounded (S4).
fn push_stderr(tail: &Mutex<VecDeque<String>>, line: String) {
    let mut guard = lock(tail);
    while guard.len() >= STDERR_TAIL_LINES {
        guard.pop_front();
    }
    guard.push_back(line);
}

fn tail_snapshot(tail: &Mutex<VecDeque<String>>) -> Vec<String> {
    lock(tail).iter().cloned().collect()
}

/// A status from which a live session can never come back. `Crashed` and
/// `Stopped` are terminal, so a late `Ready` racing an exit watcher or a stop
/// must not resurrect the session.
fn is_terminal_status(status: RuntimeStatus) -> bool {
    matches!(status, RuntimeStatus::Crashed | RuntimeStatus::Stopped)
}

/// Publishes a lifecycle transition, emitting an event only when the status
/// actually changes so subscribers never see repeated identical states.
/// Terminal statuses are never overwritten by a non-terminal one.
fn set_status(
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

/// One decoded frame, delivered to the handles that answer for its session.
/// Bundled so the decode path takes one argument instead of eight (a new handle
/// is added in one place, not at every call site).
struct FrameRouting<'a> {
    /// Registry key of the session these frames belong to.
    key: &'a str,
    /// The only bridge from a pi process to the webview (S6).
    sink: &'a EventSink,
    /// Correlated waiters of the requests still in flight (R2).
    pending: &'a Mutex<HashMap<String, mpsc::SyncSender<RpcResponse>>>,
    /// The startup probe's answer latched: the child is live.
    ready: &'a AtomicBool,
    /// Startup outcome of this child, for `await_startup`.
    startup: &'a mpsc::Sender<StartupSignal>,
    /// Bounded stderr tail, reported when the child dies (S4).
    stderr_tail: &'a Mutex<VecDeque<String>>,
    /// Latch a stop waits on instead of killing (S2 of `turn-continuity.md`).
    settled: &'a TurnSettled,
}

/// Routes one decoded frame: responses to their waiting request (or the startup
/// probe), events to the sink, undecodable lines to the stderr tail — and it is
/// also where a stop learns that pi closed the turn it asked to abort (S2 of
/// `turn-continuity.md`).
fn dispatch_frame(frame: Frame, routing: &FrameRouting<'_>) {
    let FrameRouting {
        key,
        sink,
        pending,
        ready,
        startup,
        stderr_tail,
        settled,
    } = *routing;
    match frame {
        Frame::Response(response) => {
            if response.id.as_deref() == Some(STARTUP_PROBE_ID) {
                // Success or an "unknown command" error both prove the loop is
                // live: key off the correlated answer, not off stdout activity.
                ready.store(true, Ordering::SeqCst);
                let _ = startup.send(StartupSignal::Ready);
                return;
            }
            // A successful `abort` answer means pi is idle again (S2 of
            // `turn-continuity.md`): it is the settlement signal of a stop whose
            // turn had no `turn_end` of its own. Only success settles anything —
            // a refused abort leaves the run going, so the stop must fall through
            // to the kill instead of claiming a clean close.
            if response.success && response.command.as_deref() == Some("abort") {
                settled.fire();
            }
            // Correlation is the only consumer of responses in Nabla: a stale
            // answer (timeout already fired) has nobody left to tell.
            let Some(id) = response.id.clone() else {
                return;
            };
            if let Some(waiter) = lock(pending).remove(&id) {
                let _ = waiter.send(response);
            }
        }
        Frame::Event(event) => {
            // A turn pi closed because it was aborted is the settlement a stop
            // waits for; it is emitted before `agent_end` and `agent_settled`.
            if matches!(
                event,
                AgentEvent::TurnEnd {
                    stop_reason: Some(StopReason::Aborted),
                    ..
                }
            ) {
                settled.fire();
            }
            sink(key, &stamp_session(event, key))
        }
        Frame::InvalidLine { reason, .. } => {
            push_stderr(stderr_tail, format!("undecodable pi stdout line: {reason}"));
        }
    }
}

/// Stamps the owning session onto events that need routing (R4 mirrors it).
fn stamp_session(mut event: AgentEvent, key: &str) -> AgentEvent {
    if let AgentEvent::MessageUpdate { session_id, .. } = &mut event {
        *session_id = Some(key.to_string());
    }
    event
}

/// Graceful-then-force stop of a whole process tree (S5).
/// `exit` is waited on first so an already-dead child costs nothing.
fn force_stop(pid: u32, exit: &ExitSignal, timeouts: &Timeouts) {
    // Grace for the child to leave on its own (stdin EOF, or the abort command).
    if exit.wait(timeouts.stop_grace) {
        return;
    }
    signal_terminate(pid);
    if exit.wait(timeouts.kill_grace) {
        return;
    }
    // A child that ignores the polite signal must not outlive the host (S1).
    signal_kill(pid);
    let _ = exit.wait(timeouts.kill_grace);
}

/// What the registry holds under a key: an addressable live session, or a
/// spawn reservation that is still starting (including its single retry).
///
/// Keeping the pending entry in the registry makes the duplicate check and the
/// final registration atomic without holding the registry lock across the slow
/// startup wait: another `spawn` for the same key sees `Pending` and gets
/// `AlreadyRunning`, and a stop can cancel the reservation and wait for its
/// cleanup.
enum RegistryEntry {
    Pending(Arc<PendingSpawn>),
    Live(Arc<SessionProcess>),
}

/// A key reserved by `spawn` before a child exists and during its startup wait.
///
/// The actual attempt reports its child pid and startup channel here so a stop
/// can flag the child deliberate and wake `await_startup` immediately, while
/// the condvar lets `stop_and_wait` return only after the spawn cleaned up.
struct PendingSpawn {
    /// Thread that owns the spawn. A stop re-entered synchronously from that
    /// thread (a sink callback) must not wait for itself.
    owner: thread::ThreadId,
    cancelled: AtomicBool,
    attempt: Mutex<PendingAttempt>,
    finished: Mutex<bool>,
    finished_cv: Condvar,
}

#[derive(Default)]
struct PendingAttempt {
    pid: Option<u32>,
    startup: Option<mpsc::Sender<StartupSignal>>,
    stopping: Option<Arc<AtomicBool>>,
}

impl PendingSpawn {
    fn new() -> PendingSpawn {
        PendingSpawn {
            owner: thread::current().id(),
            cancelled: AtomicBool::new(false),
            attempt: Mutex::new(PendingAttempt::default()),
            finished: Mutex::new(false),
            finished_cv: Condvar::new(),
        }
    }

    fn is_owner_thread(&self) -> bool {
        thread::current().id() == self.owner
    }

    /// Registers the current attempt before its child is spawned. `false` when
    /// a stop cancelled the reservation first, so nothing must be started.
    fn install_attempt(
        &self,
        startup: mpsc::Sender<StartupSignal>,
        stopping: Arc<AtomicBool>,
    ) -> bool {
        let mut attempt = lock(&self.attempt);
        if self.cancelled.load(Ordering::SeqCst) {
            return false;
        }
        attempt.pid = None;
        attempt.startup = Some(startup);
        attempt.stopping = Some(stopping);
        true
    }

    fn set_pid(&self, pid: u32) {
        let mut attempt = lock(&self.attempt);
        if attempt.startup.is_some() {
            attempt.pid = Some(pid);
        }
    }

    fn clear_attempt(&self) {
        let mut attempt = lock(&self.attempt);
        attempt.pid = None;
        attempt.startup = None;
        attempt.stopping = None;
    }

    fn pid(&self) -> Option<u32> {
        lock(&self.attempt).pid
    }

    /// Marks the current attempt deliberate as soon as a stop has flagged the
    /// reservation, so the exit watcher cannot classify its exit as a crash.
    fn mark_stopping(&self) {
        let attempt = lock(&self.attempt);
        if let Some(stopping) = &attempt.stopping {
            stopping.store(true, Ordering::SeqCst);
        }
    }

    /// Wakes the attempt a stop just cancelled. Called after the registry lock
    /// has recorded `cancelled`, so the spawn's final registration can see it.
    fn wake_cancel(&self) {
        let attempt = lock(&self.attempt);
        if let Some(stopping) = &attempt.stopping {
            stopping.store(true, Ordering::SeqCst);
        }
        if let Some(startup) = &attempt.startup {
            let _ = startup.send(StartupSignal::Aborted);
        }
    }

    fn mark_finished(&self) {
        *lock(&self.finished) = true;
        self.finished_cv.notify_all();
    }

    /// Waits at most `timeout` for the spawn to release the reservation.
    /// Returns `false` when the wait timed out.
    fn wait_finished(&self, timeout: Duration) -> bool {
        let guard = lock(&self.finished);
        let (guard, _) = self
            .finished_cv
            .wait_timeout_while(guard, timeout, |done| !*done)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard
    }
}

/// The lifecycle status does not distinguish an idle child from a running turn.
fn idle_state(state: &Value) -> bool {
    state["isStreaming"] == false && state["isCompacting"] == false
        && state["pendingMessageCount"].as_u64() == Some(0)
        && state["isRetrying"] != true
}

#[test]
fn hibernation_requires_positive_idle_evidence() {
    let idle = serde_json::json!({"isStreaming":false,"isCompacting":false,"pendingMessageCount":0});
    assert!(idle_state(&idle));
    assert!(!idle_state(&Value::Null));
    for key in ["isStreaming", "isCompacting", "isRetrying", "pendingMessageCount"] {
        let mut active = idle.clone();
        active[key] = if key == "pendingMessageCount" { Value::from(1) } else { Value::Bool(true) };
        assert!(!idle_state(&active));
    }
}

fn is_live_status(status: RuntimeStatus) -> bool {
    matches!(
        status,
        RuntimeStatus::Spawning | RuntimeStatus::Ready | RuntimeStatus::Running
    )
}

/// Supervisor of all per-session pi children.
///
/// Cheap to clone: every handle shares the same registry behind the `Arc`, so a
/// command can move one onto a worker thread and still address the children the
/// host already registered.
#[derive(Clone)]
pub struct ProcessManager {
    sink: EventSink,
    timeouts: Timeouts,
    sessions: Arc<Mutex<HashMap<String, RegistryEntry>>>,
    /// The first-party extension that lets the agent ask the human a question
    /// (`agent-question-bridge.md`, S2). `None` when it could not be
    /// materialized: sessions still work, they just cannot ask anything.
    ask_extension: Option<PathBuf>,
    tool_image_context_extension: Option<PathBuf>,
    /// The permission gate (`permission-modes.md`, M2). `None` when it could not
    /// be materialized: sessions start the same, and their tools run UNGATED —
    /// that is the failure mode this field makes visible to the caller (see
    /// `lib.rs`, which reports it once at boot).
    permissions_extension: Option<PathBuf>,
    /// The subagent helpers (`subagent-helpers.md`, H2). `None` when it could not
    /// be materialized: every session still works, it simply cannot delegate.
    ///
    /// S3/S8 of `agent-profiles.md`: holding the path is not the same as loading
    /// it. Whether a spawn loads it is decided per spawn from
    /// `<data_dir>/agents.json` (`agents::extension_for_spawn`), so the materialized
    /// file can exist with the gate closed.
    subagents_extension: Option<PathBuf>,
    /// The absolute app data dir the gate reads its projection from (L4). `None`
    /// means the child never receives `NABLA_DATA_DIR`, so the gate cannot read
    /// any mode and falls back to `write` on every call — never to `yolo`.
    data_dir: Option<PathBuf>,
}

impl ProcessManager {
    pub fn new(sink: EventSink) -> ProcessManager {
        ProcessManager::with_timeouts(sink, Timeouts::default())
    }

    pub fn with_timeouts(sink: EventSink, timeouts: Timeouts) -> ProcessManager {
        ProcessManager {
            sink,
            timeouts,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            ask_extension: None,
            tool_image_context_extension: None,
            permissions_extension: None,
            subagents_extension: None,
            data_dir: None,
        }
    }

    /// Loads the question extension into every child this manager spawns. The
    /// path is the one `materialize_ask_extension` answered at boot; without it
    /// the agent has no way to ask the human anything (S1, S2).
    pub fn with_ask_extension(mut self, path: PathBuf) -> ProcessManager {
        self.ask_extension = Some(path);
        self
    }

    pub fn with_tool_image_context_extension(mut self, path: PathBuf) -> Self {
        self.tool_image_context_extension = Some(path);
        self
    }

    /// Loads the permission gate into every child this manager spawns (`-e`),
    /// next to the question extension. Without it every tool call runs ungated
    /// (`permission-modes.md`, M2).
    pub fn with_permissions_extension(mut self, path: PathBuf) -> ProcessManager {
        self.permissions_extension = Some(path);
        self
    }

    /// Loads the subagent helpers into every child this manager spawns (`-e`),
    /// next to the question extension and the gate (`subagent-helpers.md`, H2).
    /// Without it a session has no way to delegate.
    ///
    /// S3 of `agent-profiles.md`: this only makes the helpers AVAILABLE. Each
    /// spawn still asks `agents.json` whether the human opened the gate, and with
    /// it closed the flag never reaches pi's argv.
    pub fn with_subagents_extension(mut self, path: PathBuf) -> ProcessManager {
        self.subagents_extension = Some(path);
        self
    }

    /// Tells every child which absolute data dir holds `permissions.json`, so
    /// the gate can read the mode on each tool call (L4). The MODE is never
    /// forwarded: a spawn-time environment could not change without restarting
    /// the session, which is exactly what S2 forbids.
    pub fn with_data_dir(mut self, path: PathBuf) -> ProcessManager {
        self.data_dir = Some(path);
        self
    }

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

    /// Atomically claims `key` for one spawn, rejecting a live session or an
    /// in-flight start. Only this brief check takes the registry lock.
    fn reserve_start(&self, key: &str) -> Result<Arc<PendingSpawn>, ProcessError> {
        let mut sessions = lock(&self.sessions);
        let mut stale = false;
        if let Some(entry) = sessions.get(key) {
            match entry {
                RegistryEntry::Pending(_) => {
                    return Err(ProcessError::AlreadyRunning(key.to_string()));
                }
                RegistryEntry::Live(existing) => {
                    if is_live_status(*lock(&existing.status)) {
                        return Err(ProcessError::AlreadyRunning(key.to_string()));
                    }
                    stale = true;
                }
            }
        }
        if stale {
            sessions.remove(key);
        }
        let pending = Arc::new(PendingSpawn::new());
        sessions.insert(
            key.to_string(),
            RegistryEntry::Pending(Arc::clone(&pending)),
        );
        Ok(pending)
    }

    /// Releases the reservation after the spawn loop ends. A successful spawn
    /// has already replaced it with a `Live` entry, which is left untouched.
    fn release_pending(&self, key: &str, pending: &Arc<PendingSpawn>) {
        {
            let mut sessions = lock(&self.sessions);
            let still_pending = matches!(
                sessions.get(key),
                Some(RegistryEntry::Pending(existing)) if Arc::ptr_eq(existing, pending)
            );
            if still_pending {
                sessions.remove(key);
            }
        }
        pending.clear_attempt();
        pending.mark_finished();
    }

    /// Flags a pending spawn for cancellation while the registry lock still
    /// makes its final registration check see the flag. The caller wakes the
    /// attempt and waits without holding that lock.
    fn flag_pending_cancel(
        sessions: &mut HashMap<String, RegistryEntry>,
        key: &str,
    ) -> Option<Arc<PendingSpawn>> {
        match sessions.get(key) {
            Some(RegistryEntry::Pending(pending)) => {
                pending.cancelled.store(true, Ordering::SeqCst);
                pending.mark_stopping();
                Some(Arc::clone(pending))
            }
            _ => None,
        }
    }

    /// Upper bound for a cancelled pending start to finish reaping its child:
    /// the worst-case `force_stop` sequence plus scheduling margin.
    fn pending_stop_timeout(&self) -> Duration {
        self.timeouts.stop_grace + self.timeouts.kill_grace * 2 + Duration::from_millis(100)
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
        let pending: Arc<Mutex<HashMap<String, mpsc::SyncSender<RpcResponse>>>> =
            Arc::new(Mutex::new(HashMap::new()));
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

        // S3/S8 of `agent-profiles.md`: the delegation gate is decided HERE, per
        // spawn, from the file on disk — never cached at boot, so the switch the
        // human flipped a second ago is the one this session obeys. A session
        // that is already running keeps what it started with: pi loads `-e` once
        // and has no way to unload an extension.
        let delegation = delegation_for_spawn(
            self.data_dir.as_deref(),
            self.subagents_extension.as_deref(),
        );

        let mut child = match build_command(
            pi_binary,
            session_file,
            model,
            cwd,
            SpawnLayout {
                ask_extension: self.ask_extension.as_deref(),
                tool_image_context_extension: self.tool_image_context_extension.as_deref(),
                permissions_extension: self.permissions_extension.as_deref(),
                subagents_extension: delegation.extension.as_deref(),
                data_dir: self.data_dir.as_deref(),
                delegating: delegation.routing_table,
            },
        )
        .spawn()
        {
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
        let stdin_pipe = child.stdin.take();
        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();

        let (stdin_tx, stdin_rx) = mpsc::channel::<StdinMsg>();

        // stdin writer: one channel in, one pipe out, nothing else touches it.
        if let Some(mut pipe) = stdin_pipe {
            thread::spawn(move || {
                for msg in stdin_rx {
                    let StdinMsg::Line(line) = msg else {
                        break;
                    };
                    if pipe.write_all(line.as_bytes()).is_err() || pipe.flush().is_err() {
                        break;
                    }
                }
                // Dropping the pipe closes pi's stdin: it sees EOF and exits.
            });
        }

        if let Some(pipe) = stderr_pipe {
            let tail = Arc::clone(&stderr_tail);
            thread::spawn(move || {
                use std::io::BufRead;
                let mut reader = std::io::BufReader::new(pipe);
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) => break,
                        Ok(_) => push_stderr(&tail, line.trim_end().to_string()),
                        Err(_) => break,
                    }
                }
            });
        }

        // stdout reader: NDJSON in, typed frames out (S6).
        if let Some(pipe) = stdout_pipe {
            let sink = Arc::clone(&self.sink);
            let key_owned = key.to_string();
            let pending = Arc::clone(&pending);
            let ready = Arc::clone(&ready);
            let stderr_tail = Arc::clone(&stderr_tail);
            let startup = startup_tx.clone();
            let settled = Arc::clone(&settled);
            thread::spawn(move || {
                let mut pipe = pipe;
                let mut codec = FrameCodec::new();
                let mut chunk = [0u8; 8192];
                let routing = FrameRouting {
                    key: &key_owned,
                    sink: &sink,
                    pending: &pending,
                    ready: &ready,
                    startup: &startup,
                    stderr_tail: &stderr_tail,
                    settled: &settled,
                };
                loop {
                    let filled = match pipe.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(err) => {
                            push_stderr(&stderr_tail, format!("stdout read error: {err}"));
                            break;
                        }
                    };
                    for frame in codec.push_bytes(&chunk[..filled]) {
                        dispatch_frame(frame, &routing);
                    }
                }
                // A last line without its newline still belongs to the stream.
                for frame in codec.finish() {
                    dispatch_frame(frame, &routing);
                }
            });
        }

        // exit watcher: owns the `Child`, classifies the exit, settles waiters.
        {
            let sink = Arc::clone(&self.sink);
            let key_owned = key.to_string();
            let status = Arc::clone(&status);
            let stopping = Arc::clone(&stopping);
            let ready = Arc::clone(&ready);
            let stderr_tail = Arc::clone(&stderr_tail);
            let pending = Arc::clone(&pending);
            let exit = Arc::clone(&exit);
            let settled = Arc::clone(&settled);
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

        let outcome = self.await_startup(&startup_rx, &stdin_tx, reservation);
        match outcome {
            StartupOutcome::Ready => {
                let session = Arc::new(SessionProcess {
                    activity: AtomicU64::new(0),
                    pid,
                    stdin: stdin_tx,
                    codec: Mutex::new(FrameCodec::new()),
                    pending: Arc::clone(&pending),
                    status: Arc::clone(&status),
                    stopping,
                    stderr_tail: Arc::clone(&stderr_tail),
                    exit,
                    settled,
                });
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
                        set_status(&self.sink, key, &status, RuntimeStatus::Ready, None);
                    let outcome = match final_status {
                        RuntimeStatus::Ready => StartupOutcome::Ready,
                        RuntimeStatus::Stopped => StartupOutcome::Aborted,
                        _ => StartupOutcome::Crashed,
                    };
                    SpawnReport {
                        outcome,
                        pid: Some(pid),
                        status: final_status,
                        stderr_tail: tail_snapshot(&stderr_tail),
                    }
                } else {
                    session.stopping.store(true, Ordering::SeqCst);
                    let _ = session.stdin.send(StdinMsg::Close);
                    force_stop(pid, &session.exit, &self.timeouts);
                    let tail = tail_snapshot(&stderr_tail);
                    set_status(&self.sink, key, &status, RuntimeStatus::Stopped, None);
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
                    stopping.store(true, Ordering::SeqCst);
                }
                reservation.clear_attempt();
                // Close stdin, then reap the whole tree: a timed-out or crashed
                // attempt must leave no process behind for the retry to inherit.
                let _ = stdin_tx.send(StdinMsg::Close);
                force_stop(pid, &exit, &self.timeouts);
                let tail = tail_snapshot(&stderr_tail);
                let (outcome, final_status, error) = if cancelled {
                    (StartupOutcome::Aborted, RuntimeStatus::Stopped, None)
                } else {
                    (
                        outcome,
                        RuntimeStatus::Crashed,
                        Some(tail.join("\n")).filter(|text| !text.trim().is_empty()),
                    )
                };
                set_status(&self.sink, key, &status, final_status, error);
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

    /// Sends one request and waits for its correlated response.
    pub fn send(
        &self,
        key: &str,
        command: &str,
        fields: Map<String, Value>,
    ) -> Result<RpcResponse, ProcessError> {
        let session = {
            let sessions = lock(&self.sessions);
            match sessions.get(key) {
                Some(RegistryEntry::Live(session)) => session.clone(),
                _ => return Err(ProcessError::NotRunning(key.to_string())),
            }
        };
        if command != "get_state" && command != "get_session_stats" {
            session.activity.fetch_add(1, Ordering::SeqCst);
        }
        let encoded = lock(&session.codec).encode_request(command, fields);
        let (waiter, response) = mpsc::sync_channel::<RpcResponse>(1);
        lock(&session.pending).insert(encoded.id.clone(), waiter);
        // Reading occupancy must not make an idle session look busy.
        if !matches!(command, "get_session_stats" | "get_state") {
            set_status(&self.sink, key, &session.status, RuntimeStatus::Running, None);
        }
        if let Err(err) = session.stdin.send(StdinMsg::Line(encoded.line)) {
            lock(&session.pending).remove(&encoded.id);
            return Err(ProcessError::Transport(err.to_string()));
        }
        let timeout = match command {
            "compact" => Duration::from_secs(660),
            "get_session_stats" => Duration::from_secs(3),
            _ => self.timeouts.response,
        };
        match response.recv_timeout(timeout) {
            Ok(response) => Ok(response),
            Err(_) => {
                lock(&session.pending).remove(&encoded.id);
                Err(ProcessError::ResponseTimeout(format!(
                    "{command} (id {})",
                    encoded.id
                )))
            }
        }
    }

    /// Answers one pending extension question (S3): the exact
    /// `extension_ui_response` line goes to the child's stdin, so the agent's
    /// blocked tool returns the human's answer and the turn continues.
    ///
    /// Deliberately not `send`: that allocates one of our request ids and waits
    /// for a correlated response. pi allocates the question's id, sends no
    /// answer to an answer, and a minted id here would be a protocol lie.
    pub fn answer_ui_request(
        &self,
        key: &str,
        request_id: &str,
        answer: &UiAnswer,
    ) -> Result<(), ProcessError> {
        let session = {
            let sessions = lock(&self.sessions);
            match sessions.get(key) {
                Some(RegistryEntry::Live(session)) => session.clone(),
                _ => return Err(ProcessError::NotRunning(key.to_string())),
            }
        };
        let line = encode_ui_response(request_id, answer);
        session
            .stdin
            .send(StdinMsg::Line(line))
            .map_err(|err| ProcessError::Transport(err.to_string()))
    }

    /// Unlike an explicit stop this cannot cancel a spawn or interrupt work.
    /// A concurrent command holds an Arc during its send and advances activity
    /// even if it completes while the idle probe is still on the wire.
    pub fn hibernate_idle(&self, key: &str) -> bool {
        let session = {
            let sessions = lock(&self.sessions);
            let Some(RegistryEntry::Live(session)) = sessions.get(key) else { return false };
            if !lock(&session.pending).is_empty() { return false; }
            session.clone()
        };
        let revision = session.activity.load(Ordering::SeqCst);
        let Ok(reply) = self.send(key, "get_state", Map::new()) else { return false };
        if !reply.success || !reply.data.as_ref().is_some_and(idle_state) { return false; }
        {
            let mut sessions = lock(&self.sessions);
            let Some(RegistryEntry::Live(current)) = sessions.get(key) else { return false };
            if !Arc::ptr_eq(current, &session) || Arc::strong_count(current) != 2
                || session.activity.load(Ordering::SeqCst) != revision
                || !lock(&session.pending).is_empty() || is_terminal_status(*lock(&session.status))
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

    #[cfg(test)]
    fn contains(&self, key: &str) -> bool {
        lock(&self.sessions).contains_key(key)
    }
}

impl Drop for ProcessManager {
    fn drop(&mut self) {
        // S1: no pi outlives the host that owns it. Handles share the registry
        // through an `Arc`, so only the last one owns the children: dropping a
        // clone (a command's worker thread handle) must never kill a live pi.
        if Arc::strong_count(&self.sessions) == 1 {
            self.stop_all();
        }
    }
}

/// One managed child process and the channels into its threads.
struct SessionProcess {
    activity: AtomicU64,
    pid: u32,
    stdin: mpsc::Sender<StdinMsg>,
    codec: Mutex<FrameCodec>,
    pending: Arc<Mutex<HashMap<String, mpsc::SyncSender<RpcResponse>>>>,
    status: Arc<Mutex<RuntimeStatus>>,
    stopping: Arc<AtomicBool>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    exit: Arc<ExitSignal>,
    /// Settlement latch of the current run: what `abort_and_wait` waits on
    /// instead of killing the child (S2 of `turn-continuity.md`).
    settled: Arc<TurnSettled>,
}

/// What pi is started with, model-wise: the provider and model the composer
/// chose (S7) and the thinking level the effort selector left on (S2 of
/// `composer-inputs.md`). One value because the three travel together and are
/// read from the same settings file on every spawn; `thinking` is already
/// validated by the caller, so an unknown word is `None` here and never reaches
/// pi's argv.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionModel<'a> {
    pub provider: &'a str,
    pub model: &'a str,
    /// `--thinking <level>`: a NEW session starts where the human left the
    /// selector; `None` omits the flag and leaves pi on its own default.
    pub thinking: Option<&'a str>,
}

/// What a child needs to find Nabla's own extensions and the data dir the
/// permission gate reads its projection from (L4 of `permission-modes.md`).
/// Bundled in one value so `spawn_args`/`build_command` stay readable instead of
/// carrying three more positional `Option`s each.
#[derive(Debug, Clone, Copy, Default)]
struct SpawnLayout<'a> {
    ask_extension: Option<&'a Path>,
    tool_image_context_extension: Option<&'a Path>,
    permissions_extension: Option<&'a Path>,
    /// The subagent helpers (`subagent-helpers.md`, H2), ALREADY decided for this
    /// spawn: `None` when the master switch of `agent-profiles.md` is off or no
    /// profile is enabled (S3, S8).
    subagents_extension: Option<&'a Path>,
    /// Absolute `<data_dir>`; the MODE itself is never part of it.
    data_dir: Option<&'a Path>,
    /// S7: whether the delegating routing table joins the system prompt. Same
    /// decision as the extension, so the two can never disagree.
    delegating: bool,
}

/// S3/S7/S8 of `agent-profiles.md`: what one spawn takes from the profile store.
#[derive(Debug, Clone, Default)]
struct Delegation {
    /// The helpers to load, or `None` for no delegation tools at all.
    extension: Option<PathBuf>,
    /// Whether the routing table joins the system prompt.
    routing_table: bool,
}

/// Reads `<data_dir>/agents.json` at spawn time and answers what this child
/// gets. The read is fresh on purpose (S3): a cached decision would keep a gate
/// the human closed open, or a gate they opened shut, for the life of the app.
fn delegation_for_spawn(data_dir: Option<&Path>, materialized: Option<&Path>) -> Delegation {
    let config = crate::agents::config_for_spawn(data_dir);
    Delegation {
        extension: materialized.and_then(|path| crate::agents::extension_for_spawn(&config, path)),
        routing_table: crate::agents::routing_table_enabled(&config),
    }
}

/// Arguments of the pi RPC invocation. Mirror: Stark `process_manager.rs`
/// (steps 3 wrongly pin provider/model for every project, so only the two flags
/// Nabla needs are kept) and `pi-rpc-manager.ts` `buildPiArgs`.
/// S7 adds the explicit provider/model pair: the model selector decides them per
/// spawn, so pi never falls back to whatever provider it would pick itself.
///
/// The Nabla identity rides along as an appended system prompt so every session
/// knows what it is and what it can (and cannot) do; the text is versioned in
/// `resources/nabla-system-prompt.md` and embedded at compile time.
///
/// `layout.ask_extension` is the materialized `nabla-ask.ts` (see
/// `materialize_ask_extension`) and `layout.permissions_extension` the
/// materialized `nabla-permissions.ts` (`materialize_permissions_extension`):
/// `--no-extensions` turns off discovery, and `-e` loads only the extensions
/// explicitly selected by Nabla.
fn spawn_args(
    session_file: &Path,
    model: SessionModel<'_>,
    layout: SpawnLayout<'_>,
) -> Vec<String> {
    let mut args = vec![
        "--mode".to_string(),
        "rpc".to_string(),
        "--session".to_string(),
        session_file.to_string_lossy().to_string(),
        "--provider".to_string(),
        model.provider.to_string(),
        "--model".to_string(),
        model.model.to_string(),
    ];
    if let Some(level) = model.thinking {
        // S2 of `composer-inputs.md`: a NEW session starts at the persisted
        // level. A live session changes through `set_thinking_level` instead (no
        // respawn), which is why this is a startup flag and not a settings file
        // pi reads later.
        args.push("--thinking".to_string());
        args.push(level.to_string());
    }
    // Nabla is its own harness: it must not inherit the user's terminal harness
    // extensions (gentle-ai injects an "el Gentleman" identity via
    // appendSystemPrompt), so extension discovery is disabled and only the
    // extensions Nabla itself needs are loaded back explicitly.
    args.push("--no-extensions".to_string());
    args.push("-e".to_string());
    args.push("builtin:mcp".to_string());
    if let Some(path) = layout.tool_image_context_extension {
        args.push("-e".to_string());
        args.push(path.to_string_lossy().to_string());
    }
    if let Some(path) = layout.ask_extension {
        // S1/S2 of `agent-question-bridge.md`: the three ask tools exist only
        // because this extension is loaded (`-e` survives `--no-extensions`).
        args.push("-e".to_string());
        args.push(path.to_string_lossy().to_string());
    }
    if let Some(path) = layout.permissions_extension {
        // M2 of `permission-modes.md`: the gate. Without this flag the agent's
        // tools run ungated, which is the one failure this feature must make
        // loud instead of silent.
        args.push("-e".to_string());
        args.push(path.to_string_lossy().to_string());
    }
    if let Some(path) = layout.subagents_extension {
        // H2 of `subagent-helpers.md`: the four delegation tools. Without this
        // flag the agent simply cannot delegate — nothing else breaks, which is
        // why the caller reports a failed materialization instead of failing the
        // start. S3 of `agent-profiles.md`: the caller only passes this when the
        // human opened the gate, so a closed gate means no `run_agent` at all.
        args.push("-e".to_string());
        args.push(path.to_string_lossy().to_string());
    }
    args.push("--append-system-prompt".to_string());
    // S7/S8 of `agent-profiles.md`: with the gate closed this is the identity
    // byte for byte; open, it carries the routing table that tells the model
    // which profile answers which question. A session file left with an
    // unanswered tool call appends one honest note (see below).
    args.push(compose_spawn_prompt(
        layout.delegating,
        session_file,
        layout.data_dir,
    ));
    args
}

/// The Nabla identity, embedded at build time from the versioned markdown file
/// so it never depends on a runtime path or a packaged resource.
const NABLA_SYSTEM_PROMPT: &str = include_str!("../../../resources/nabla-system-prompt.md");

/// S7 of `agent-profiles.md`: the delegating routing table is part of the same
/// versioned file, between these two markers, so it can never drift from the
/// identity that introduces it.
const DELEGATING_OPEN: &str = "<!-- nabla:delegating:start -->";
const DELEGATING_CLOSE: &str = "<!-- nabla:delegating:end -->";

/// The system prompt of one spawn.
///
/// S7: the routing table only travels when the human opened the gate. S8: with
/// the gate closed the answer is the identity exactly as the file holds it before
/// the marker — the same bytes every session received before delegation existed.
///
/// This is also the base a reopened session's resume note appends to (see
/// `compose_spawn_prompt` below): a note, never a replacement for these bytes.
pub(crate) fn compose_system_prompt(delegating: bool) -> String {
    let Some((identity, rest)) = NABLA_SYSTEM_PROMPT.split_once(DELEGATING_OPEN) else {
        // A hand edit that dropped the marker: the identity is used whole instead
        // of inventing a split nobody wrote.
        return NABLA_SYSTEM_PROMPT.to_string();
    };
    if !delegating {
        return identity.to_string();
    }
    let section = rest
        .split_once(DELEGATING_CLOSE)
        .map_or(rest, |(section, _)| section);
    // One blank line between the identity and the section, whichever way the
    // markers are spaced in the file.
    format!("{identity}\n{}", section.trim_start())
}

/// Where the subagent extension writes each child's own pi session file
/// (`resources/nabla-subagents.ts`): what the resume note points at when the call
/// that never returned was `run_agent`.
fn subagent_transcripts_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("sessions").join("subagents")
}

/// Marker the resume note opens with: unique enough that a test (or a human
/// reading the prompt) can tell the note from the identity.
const RESUME_NOTE_TITLE: &str = "## This session was reopened after the app closed unexpectedly";

/// Name reported for a `toolCall` block that carries none.
const UNKNOWN_TOOL_NAME: &str = "unknown tool";

/// One line of a pi session file, reduced to what a dangling call leaves behind.
///
/// Deliberately tolerant, because pi owns the format: only the role of an
/// assistant message, the ids of its `toolCall` blocks and the `toolCallId` of a
/// result are depended on. A line that is not JSON, or JSON of another shape, is
/// skipped without a word.
fn scan_session_line(line: &str, pending: &mut Vec<(String, String)>) {
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return;
    };
    // pi wraps a stored message as `{"type":"message","message":{..}}`; a bare
    // message object is accepted too, so an older or degraded file still reads.
    let message = value
        .get("message")
        .filter(|message| message.is_object())
        .unwrap_or(&value);
    let Some(object) = message.as_object() else {
        return;
    };
    // A result answers its call wherever the result sits in the tree.
    for field in ["toolCallId", "tool_call_id"] {
        if let Some(id) = object.get(field).and_then(Value::as_str) {
            pending.retain(|(call, _)| call.as_str() != id);
        }
    }
    let role = object
        .get("role")
        .or_else(|| value.get("role"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    // Only an assistant message STARTS a call; a result that happens to mention
    // one is history that already answered.
    if !role.eq_ignore_ascii_case("assistant") {
        return;
    }
    let Some(parts) = object.get("content").and_then(Value::as_array) else {
        return;
    };
    for part in parts {
        let Some(block) = part.as_object() else {
            continue;
        };
        let kind = block
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !matches!(kind, "toolCall" | "tool_call" | "tool_use") {
            continue;
        }
        let Some(id) = ["id", "toolCallId", "tool_call_id"]
            .iter()
            .find_map(|field| block.get(*field).and_then(Value::as_str))
        else {
            continue;
        };
        let name = ["name", "toolName", "tool_name"]
            .iter()
            .find_map(|field| block.get(*field).and_then(Value::as_str))
            .unwrap_or(UNKNOWN_TOOL_NAME);
        if !pending.iter().any(|(call, _)| call.as_str() == id) {
            pending.push((id.to_string(), name.to_string()));
        }
    }
}

/// Every tool call of `session_file` that never received a result, as
/// `(toolName, count)`: deduplicated, in the order the calls appear.
///
/// The file is streamed line by line — session files reach ~12 MB, so nothing
/// here slurps it. Ids are collected as calls appear and dropped when their result
/// shows up, which is what makes a call answered LATER not dangling; a call from
/// any earlier turn that never came back counts too, because old poison is still
/// poison. A missing file is a NEW session and answers nothing.
fn pending_tool_calls(session_file: &Path) -> Vec<(String, usize)> {
    use std::io::BufRead;
    let Ok(file) = std::fs::File::open(session_file) else {
        return Vec::new();
    };
    let mut reader = std::io::BufReader::new(file);
    let mut pending: Vec<(String, String)> = Vec::new();
    let mut line: Vec<u8> = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => break,
            // Lossy on purpose: a byte a hard kill tore into the file must not
            // take the rest of the history with it.
            Ok(_) => scan_session_line(&String::from_utf8_lossy(&line), &mut pending),
            // An unreadable file still lets the session open: report what was
            // found instead of failing the spawn.
            Err(_) => break,
        }
    }
    let mut tools: Vec<(String, usize)> = Vec::new();
    for (_, name) in pending {
        match tools.iter_mut().find(|(seen, _)| *seen == name) {
            Some((_, count)) => *count += 1,
            None => tools.push((name, 1)),
        }
    }
    tools
}

/// The honest note one spawn appends when its session file carries a call the
/// app's death left unanswered, or `None` when every call came back.
///
/// The four facts are the whole point: the session was reopened after an
/// unexpected close, these calls never returned, nothing of that turn is running
/// now, and a rerun needs the human. Without them a model reads a pending call as
/// work in flight and invents its progress.
fn resume_note(pending: &[(String, usize)], data_dir: Option<&Path>) -> Option<String> {
    if pending.is_empty() {
        return None;
    }
    let mut note = String::from(RESUME_NOTE_TITLE);
    note.push_str(
        "\n\nNabla reopened this session after the app closed unexpectedly. An earlier turn of \
         this session started the tool calls below and they never returned: their results were \
         lost when the app stopped.\n\n",
    );
    for (name, count) in pending {
        let calls = if *count == 1 {
            "1 call".to_string()
        } else {
            format!("{count} calls")
        };
        note.push_str(&format!("- `{name}` ({calls})\n"));
    }
    note.push_str(
        "\nNothing from that turn is still running: no tool and no subagent is alive now, so \
         there is nothing to wait for, nothing to collect and no report to read. Do not assume \
         pending work, a queued job or a child that is finishing something. If the interrupted \
         work still matters, tell the human what you were doing and ask the human before \
         redoing it.\n",
    );
    // A lost `run_agent` lost the child's report, not the child's own session
    // file: point at it in case the human wants what it actually did.
    if pending.iter().any(|(name, _)| name == "run_agent")
        && let Some(dir) = data_dir
    {
        note.push_str(&format!(
            "\nWhat a child of that `run_agent` actually did is on disk under `{}`; open those \
             files with the human instead of guessing.\n",
            subagent_transcripts_dir(dir).display()
        ));
    }
    Some(note)
}

/// The system prompt of one spawn: the identity (plus the routing table when the
/// delegation gate is open) and, when the session was reopened with an unanswered
/// tool call, the resume note.
///
/// The note lives ONLY in this spawn's prompt. The session file belongs to pi and
/// is never written here: the next spawn rescans it and reaches the same answer.
fn compose_spawn_prompt(delegating: bool, session_file: &Path, data_dir: Option<&Path>) -> String {
    let mut prompt = compose_system_prompt(delegating);
    if let Some(note) = resume_note(&pending_tool_calls(session_file), data_dir) {
        // One blank line between the identity and the note, the same spacing the
        // routing table already uses.
        prompt.push_str("\n\n");
        prompt.push_str(&note);
    }
    prompt
}

/// The first-party pi extension that gives the agent its three ask tools (S1,
/// S2), embedded at build time like the identity above.
const ASK_EXTENSION_SOURCE: &str = include_str!("../../../resources/nabla-ask.ts");

/// The first-party pi extension that gates every tool call by the human's
/// permission mode (`permission-modes.md`, M2), embedded the same way.
const PERMISSIONS_EXTENSION_SOURCE: &str = include_str!("../../../resources/nabla-permissions.ts");

/// The first-party pi extension that lets a session delegate to subagent
/// sessions (`subagent-helpers.md`, H2), embedded the same way: `-e` must always
/// point at a file that matches this build.
const SUBAGENTS_EXTENSION_SOURCE: &str = include_str!("../../../resources/nabla-subagents.ts");

/// S1 of `agent-profiles-defaults.md`: where the built-in templates are written,
/// beside the extension that reads them. The name is part of the contract between
/// the two, so it lives here once.
pub const AGENT_DEFAULTS_FILE: &str = "agent-profile-defaults.json";

/// Writes the embedded extension into `<data_dir>/extensions/nabla-ask.ts` and
/// answers its absolute path, which is what `-e` receives at spawn.
///
/// Idempotent by content: the file is only rewritten when it differs from the
/// source embedded in this binary, so an app update replaces a stale copy and a
/// plain restart touches nothing. The returned path always exists when this
/// succeeds.
pub fn materialize_ask_extension(data_dir: &Path) -> std::io::Result<PathBuf> {
    materialize_extension(data_dir, "nabla-ask.ts", ASK_EXTENSION_SOURCE)
}

/// Loads a model-context budget without touching Pi's saved session files.
pub fn materialize_tool_image_context_extension(data_dir: &Path) -> std::io::Result<PathBuf> {
    materialize_extension(
        data_dir,
        "nabla-tool-image-context.ts",
        include_str!("../../../resources/nabla-tool-image-context.ts"),
    )
}

/// Writes the permission gate into `<data_dir>/extensions/nabla-permissions.ts`
/// and answers its absolute path, with the same content-idempotent rule as the
/// question extension above. On failure the session's tools are UNGATED (there
/// is no gate to load), so the caller must report it rather than ignore it.
pub fn materialize_permissions_extension(data_dir: &Path) -> std::io::Result<PathBuf> {
    materialize_extension(
        data_dir,
        "nabla-permissions.ts",
        PERMISSIONS_EXTENSION_SOURCE,
    )
}

/// Writes the subagent helpers into `<data_dir>/extensions/nabla-subagents.ts`
/// and answers its absolute path, with the same content-idempotent rule as the
/// two extensions above. On failure sessions run the same, without delegation.
///
/// S1 of `agent-profiles-defaults.md`: the five built-in templates travel with it,
/// as `<data_dir>/extensions/agent-profile-defaults.json` — the same bytes
/// `agents.rs` embeds, never a second copy of the prose. The extension reads that
/// file on every tool call, which is how an empty store offers the defaults to
/// `run_agent`/`run_agents`. Writing the extension first is deliberate: a data dir
/// that cannot hold the JSON still gets the helpers, and the empty-store case then
/// answers honestly instead of offering profiles it cannot describe.
pub fn materialize_subagents_extension(data_dir: &Path) -> std::io::Result<PathBuf> {
    let extension =
        materialize_extension(data_dir, "nabla-subagents.ts", SUBAGENTS_EXTENSION_SOURCE)?;
    materialize_extension(
        data_dir,
        AGENT_DEFAULTS_FILE,
        crate::agents::defaults_source(),
    )?;
    Ok(extension)
}

/// The one materializer both extensions use: `extensions/<name>` under the data
/// dir, rewritten only when the embedded bytes differ.
fn materialize_extension(data_dir: &Path, name: &str, source: &str) -> std::io::Result<PathBuf> {
    let dir = data_dir.join("extensions");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(name);
    let current = std::fs::read_to_string(&path).ok();
    if current.as_deref() != Some(source) {
        std::fs::write(&path, source)?;
    }
    Ok(path)
}

/// Exact variable names the engine needs to reach its providers and to run
/// (interpreter lookups, `~`, node modules).
const FORWARDED_ENV_EXACT: &[&str] = &[
    "PATH",
    "HOME",
    // Windows equivalents of the two above; the child would not start without them.
    "USERPROFILE",
    "SYSTEMROOT",
    "NODE_PATH",
    "COLORTERM",
    // pi's agent directory. Without it the child falls back to ~/.pi/agent, which
    // may not be where the user's pi keeps mcp.json, auth.json or models.json —
    // the symptom is an MCP list that answers "no servers configured" while the
    // user's own terminal sees them. Forwarding it also makes sessions and CLI
    // commands read the same configuration the user's pi reads.
    "PI_CODING_AGENT_DIR",
    "OPENAI_API_KEY",
    "CLAUDE_CODE_USE_VERTEX",
    "CLOUD_ML_REGION",
    "GCLOUD_PROJECT",
];

/// Provider families forwarded by prefix, whichever model the workspace uses.
const FORWARDED_ENV_PREFIXES: &[&str] = &["ANTHROPIC_", "GOOGLE_"];

/// Environment allowlist forwarded to pi. The child never inherits the whole
/// parent environment: only what the engine needs to reach its providers.
/// Mirror: Stark `process_manager.rs` `forwarded_env_vars`.
/// Shared with `cli.rs` (S1, S2 of `pi-cli-bridge.md`): the CLI bridge forwards
/// the very same allowlist instead of duplicating it.
pub(crate) fn forwarded_env<I>(vars: I) -> Vec<(String, String)>
where
    I: IntoIterator<Item = (String, String)>,
{
    vars.into_iter()
        .filter(|(name, _)| {
            FORWARDED_ENV_EXACT
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(name))
                || FORWARDED_ENV_PREFIXES
                    .iter()
                    .any(|prefix| name.starts_with(prefix))
        })
        .collect()
}

/// Builds the headless child: piped stdio, no terminal, allowlisted env, own
/// process group on Unix (S1, S5).
fn build_command(
    pi_binary: &str,
    session_file: &Path,
    model: SessionModel<'_>,
    cwd: &Path,
    layout: SpawnLayout<'_>,
) -> Command {
    let resolved = crate::pi_runtime::resolve_pi(pi_binary);
    let mut command = Command::new(&resolved.program);
    command.args(&resolved.prefix_args);
    command.args(spawn_args(session_file, model, layout));
    command.current_dir(cwd);
    command.stdin(Stdio::piped());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    command.env_clear();
    for (name, value) in forwarded_env(std::env::vars()) {
        command.env(name, value);
    }
    if let Some(node_path) = resolved.node_path {
        command.env("NODE_PATH", node_path);
    }
    if let Some(agent_dir) = crate::pi_runtime::agent_dir() {
        command.env("PI_CODING_AGENT_DIR", agent_dir);
    }
    if let Some(dir) = layout.data_dir {
        // L4 of `permission-modes.md`: the gate reads `<data_dir>/permissions.json`
        // on every tool call, so a mode change affects the very next call of a
        // live session. Only the DIRECTORY travels: the mode itself never does,
        // because the environment is fixed at spawn time.
        command.env("NABLA_DATA_DIR", dir);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Its own process group (pgid == child pid) makes kill(-pid) reach pi
        // AND every descendant it spawned.
        // Mirror: `pi-rpc-manager.ts` `detached: !IS_WINDOWS`.
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // S1: no console window, ever.
        // SAFETY: a documented creation flag, no memory or pointer effects.
        unsafe {
            command.creation_flags(CREATE_NO_WINDOW);
        }
    }
    command
}

/// Windows creation flag: run without a console window (S1).
/// Shared with `cli.rs` so a CLI call never flashes a console either.
#[cfg(windows)]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Windows force-kill invocation for a whole process tree (S5). Built here,
/// unconditionally, so the shape is unit-tested on every platform; only executed
/// under `cfg(windows)`.
#[cfg_attr(not(windows), allow(dead_code))]
fn kill_tree_args(pid: u32, force: bool) -> Vec<String> {
    let mut args = vec!["/T".to_string()];
    if force {
        args.push("/F".to_string());
    }
    args.push("/PID".to_string());
    args.push(pid.to_string());
    args
}

#[cfg(unix)]
fn signal_group(pid: u32, signal: i32) {
    // SAFETY: kill() only reads its two integer arguments. A pid that is already
    // gone (or a group already empty) returns ESRCH, which is the desired state.
    unsafe {
        libc::kill(-(pid as i32), signal);
    }
}

// The terminate/kill pair is shared with `cli.rs`: one process-group kill path
// for every child Nabla owns, never a second, weaker one.
#[cfg(unix)]
pub(crate) fn signal_terminate(pid: u32) {
    signal_group(pid, libc::SIGTERM);
}

#[cfg(unix)]
pub(crate) fn signal_kill(pid: u32) {
    signal_group(pid, libc::SIGKILL);
}

#[cfg(windows)]
pub(crate) fn signal_terminate(pid: u32) {
    run_taskkill(pid, false);
}

#[cfg(windows)]
pub(crate) fn signal_kill(pid: u32) {
    run_taskkill(pid, true);
}

#[cfg(windows)]
fn run_taskkill(pid: u32, force: bool) {
    let _ = Command::new("taskkill")
        .args(kill_tree_args(pid, force))
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::{AgentEvent, StopReason};
    use serde_json::json;
    use std::path::PathBuf;
    use std::sync::Mutex as StdMutex;
    use std::thread;
    use std::time::Instant;

    /// Scratch directory outside the worktree, removed on drop.
    struct Scratch {
        dir: PathBuf,
    }

    impl Scratch {
        fn new(tag: &str) -> Scratch {
            let mut dir = std::env::temp_dir();
            dir.push(format!(
                "nabla_pi_{}_{}_{tag}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&dir).expect("create scratch dir");
            Scratch { dir }
        }

        fn path(&self, name: &str) -> PathBuf {
            self.dir.join(name)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// Events collected from the manager's sink.
    #[derive(Default)]
    struct Collected {
        events: StdMutex<Vec<(String, AgentEvent)>>,
    }

    impl Collected {
        fn sink(self: &Arc<Self>) -> EventSink {
            let collected = Arc::clone(self);
            Arc::new(move |key: &str, event: &AgentEvent| {
                collected
                    .events
                    .lock()
                    .unwrap()
                    .push((key.to_string(), event.clone()))
            })
        }

        fn snapshot(&self) -> Vec<(String, AgentEvent)> {
            self.events.lock().unwrap().clone()
        }

        /// Waits until `check` accepts the collected events, so the test never
        /// races the reader thread. Panics with what it saw on timeout.
        fn wait_for(
            &self,
            what: &str,
            check: impl Fn(&[(String, AgentEvent)]) -> bool,
        ) -> Vec<(String, AgentEvent)> {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let events = self.snapshot();
                if check(&events) {
                    return events;
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for {what}: {events:#?}"
                );
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    fn message_updates(events: &[(String, AgentEvent)]) -> Vec<(Option<String>, Option<String>)> {
        events
            .iter()
            .filter_map(|(_, event)| match event {
                AgentEvent::MessageUpdate {
                    session_id,
                    assistant_message_event,
                    ..
                } => Some((session_id.clone(), assistant_message_event.delta.clone())),
                _ => None,
            })
            .collect()
    }

    fn statuses(events: &[(String, AgentEvent)]) -> Vec<RuntimeStatus> {
        events
            .iter()
            .filter_map(|(_, event)| match event {
                AgentEvent::ProcessStatus { status, .. } => Some(*status),
                _ => None,
            })
            .collect()
    }

    /// Provider/model used by lifecycle tests that do not care about S7: the
    /// spawn signature requires them, and any real pair works for a fake engine.
    const TEST_PROVIDER: &str = "nan";
    const TEST_MODEL: &str = "deepseek-v4-flash";

    fn test_timeouts() -> Timeouts {
        Timeouts {
            ready: Duration::from_millis(400),
            probe_interval: Duration::from_millis(50),
            stop_grace: Duration::from_millis(800),
            kill_grace: Duration::from_millis(400),
            response: Duration::from_secs(5),
            abort_grace: Duration::from_millis(600),
        }
    }

    /// The happy-path fake engine: answers the readiness probe, then for every
    /// `prompt` frame emits two text deltas and a correlated response. No real pi,
    /// no network (S8). It first records its own argv, one argument per line, so
    /// a test can prove which flags reached the child.
    const FAKE_PI: &str = r#"#!/bin/sh
printf '%s\n' "$@" >> '@ARGS@'
printf 'attempt\n' >> '@ATTEMPTS@'
printf '%s\n' '{"type":"response","id":"__startup_probe__","command":"get_state","success":true,"data":{}}'
while IFS= read -r line; do
  case "$line" in
    *'"type":"prompt"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '%s\n' '{"type":"agent_start"}'
      printf '%s\n' '{"type":"message_update","message":{"role":"assistant"},"assistantMessageEvent":{"type":"text_delta","delta":"Hel","contentIndex":0}}'
      printf '%s\n' '{"type":"message_update","message":{"role":"assistant"},"assistantMessageEvent":{"type":"text_delta","delta":"lo","contentIndex":0}}'
      printf '{"type":"response","id":"%s","command":"prompt","success":true,"data":null}\n' "$id"
      ;;
  esac
done
printf 'exited\n' >> '@MARKER@'
"#;

    /// Crash-before-ready: records the attempt and exits non-zero at once.
    const FAKE_PI_CRASH: &str = r#"#!/bin/sh
printf 'attempt\n' >> '@ATTEMPTS@'
exit 3
"#;

    /// Silent child: never answers the probe, so startup can only time out.
    const FAKE_PI_SILENT: &str = r#"#!/bin/sh
printf 'attempt\n' >> '@ATTEMPTS@'
sleep 30
"#;

    /// Slow-ready child: answers the probe after a short delay, leaving a wide
    /// window for a concurrent spawn or stop to race the pending reservation.
    const FAKE_PI_SLOW_READY: &str = r#"#!/bin/sh
printf 'attempt\n' >> '@ATTEMPTS@'
sleep 0.3
printf '%s\n' '{"type":"response","id":"__startup_probe__","command":"get_state","success":true,"data":{}}'
while IFS= read -r line; do :; done
printf 'exited\n' >> '@MARKER@'
"#;

    /// Starting child: reads stdin but never answers the probe, so it stays
    /// pending until a stop cancels the startup.
    const FAKE_PI_SLOW_START: &str = r#"#!/bin/sh
printf 'attempt\n' >> '@ATTEMPTS@'
while IFS= read -r line; do :; done
printf 'exited\n' >> '@MARKER@'
"#;

    /// Crashes once, then stays pending on the retry so a concurrent spawn can
    /// prove the key stays reserved across the retry.
    const FAKE_PI_CRASH_THEN_SLOW_READY: &str = r#"#!/bin/sh
count=0
if [ -f '@ATTEMPTS@' ]; then count=$(wc -l < '@ATTEMPTS@' | tr -d ' '); fi
printf 'attempt\n' >> '@ATTEMPTS@'
if [ "$count" -eq 0 ]; then exit 3; fi
sleep 0.3
printf '%s\n' '{"type":"response","id":"__startup_probe__","command":"get_state","success":true,"data":{}}'
while IFS= read -r line; do :; done
printf 'exited\n' >> '@MARKER@'
"#;

    /// Crashes once, then waits without answering the retry probe so a stop can
    /// cancel the startup during the retry.
    const FAKE_PI_CRASH_THEN_WAIT: &str = r#"#!/bin/sh
count=0
if [ -f '@ATTEMPTS@' ]; then count=$(wc -l < '@ATTEMPTS@' | tr -d ' '); fi
printf 'attempt\n' >> '@ATTEMPTS@'
if [ "$count" -eq 0 ]; then exit 3; fi
while IFS= read -r line; do :; done
printf 'exited\n' >> '@MARKER@'
"#;

    /// A child that asks the human one question and records every answer line it
    /// receives on stdin, so the response path is asserted on the bytes the child
    /// actually read, not on the builder.
    const FAKE_PI_UI: &str = r#"#!/bin/sh
printf '%s\n' "$@" >> '@ARGS@'
printf 'attempt\n' >> '@ATTEMPTS@'
printf '%s\n' '{"type":"response","id":"__startup_probe__","command":"get_state","success":true,"data":{}}'
printf '%s\n' '{"type":"extension_ui_request","id":"ui-1","method":"select","title":"Which one?","options":["A","B"]}'
while IFS= read -r line; do
  case "$line" in
    *'"type":"extension_ui_response"'*) printf '%s\n' "$line" >> '@ANSWERS@' ;;
  esac
done
printf 'exited\n' >> '@MARKER@'
"#;

    /// A child that honours `abort` the way pi documents it: it closes the turn
    /// with `stopReason:"aborted"`, ends the run, settles, answers the request —
    /// and keeps reading stdin, which is the whole point of S2 (the session
    /// survives the stop).
    const FAKE_PI_ABORT: &str = r#"#!/bin/sh
printf '%s\n' "$@" >> '@ARGS@'
printf 'attempt\n' >> '@ATTEMPTS@'
printf '%s\n' '{"type":"response","id":"__startup_probe__","command":"get_state","success":true,"data":{}}'
while IFS= read -r line; do
  case "$line" in
    *'"type":"prompt"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '%s\n' '{"type":"agent_start"}'
      printf '%s\n' '{"type":"turn_start"}'
      printf '%s\n' '{"type":"message_update","message":{"role":"assistant"},"assistantMessageEvent":{"type":"text_delta","delta":"working","contentIndex":0}}'
      printf '{"type":"response","id":"%s","command":"prompt","success":true,"data":null}\n' "$id"
      ;;
    *'"type":"abort"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '%s\n' "$line" >> '@ABORTED@'
      printf '%s\n' '{"type":"turn_end","message":{"role":"assistant","stopReason":"aborted"},"toolResults":[]}'
      printf '%s\n' '{"type":"agent_end","messages":[],"willRetry":false}'
      printf '%s\n' '{"type":"agent_settled","aborted":true}'
      printf '{"type":"response","id":"%s","command":"abort","success":true}\n' "$id"
      ;;
  esac
done
printf 'exited\n' >> '@MARKER@'
"#;

    /// A child that ignores `abort` completely: it records that the request
    /// arrived and emits nothing else, so only the bounded wait and the kill can
    /// end the stop.
    const FAKE_PI_ABORT_DEAF: &str = r#"#!/bin/sh
printf 'attempt\n' >> '@ATTEMPTS@'
printf '%s\n' '{"type":"response","id":"__startup_probe__","command":"get_state","success":true,"data":{}}'
while IFS= read -r line; do
  case "$line" in
    *'"type":"abort"'*) printf '%s\n' "$line" >> '@ABORTED@' ;;
  esac
done
printf 'exited\n' >> '@MARKER@'
"#;

    #[cfg(unix)]
    fn write_script(
        scratch: &Scratch,
        name: &str,
        attempts: &Path,
        marker: &Path,
        body: &str,
    ) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = scratch.path(name);
        // Every fake script can log its argv here: the file sits next to the
        // script, outside the worktree, and only exists when the script writes it.
        let args_log = path.with_extension("args");
        // And every script that answers a question logs the lines it read here.
        let answers_log = path.with_extension("answers");
        // Every script that receives `abort` logs the request line here.
        let aborted_log = path.with_extension("aborted");
        let script = body
            .replace("@ATTEMPTS@", &attempts.display().to_string())
            .replace("@MARKER@", &marker.display().to_string())
            .replace("@ARGS@", &args_log.display().to_string())
            .replace("@ANSWERS@", &answers_log.display().to_string())
            .replace("@ABORTED@", &aborted_log.display().to_string());
        std::fs::write(&path, script).expect("write fake pi");
        let mut perms = std::fs::metadata(&path)
            .expect("stat fake pi")
            .permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).expect("chmod fake pi");
        path
    }

    /// Arguments the fake engine recorded for `name`, waiting briefly because the
    /// writer is the child process, not the test thread.
    #[cfg(unix)]
    fn recorded_args(scratch: &Scratch, name: &str) -> Vec<String> {
        recorded_lines(&scratch.path(name).with_extension("args"), "arguments")
    }

    /// Answer lines the fake engine read on stdin, in arrival order.
    #[cfg(unix)]
    fn recorded_answers(scratch: &Scratch, name: &str) -> Vec<String> {
        recorded_lines(&scratch.path(name).with_extension("answers"), "answers")
    }

    /// Abort request lines the fake engine received, in arrival order.
    #[cfg(unix)]
    fn recorded_aborts(scratch: &Scratch, name: &str) -> Vec<String> {
        recorded_lines(&scratch.path(name).with_extension("aborted"), "aborts")
    }

    /// Lines a fake engine wrote to its side log, waiting for the child to flush.
    #[cfg(unix)]
    fn recorded_lines(path: &Path, what: &str) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(raw) = std::fs::read_to_string(path)
                && !raw.trim().is_empty()
            {
                return raw.lines().map(|line| line.to_string()).collect();
            }
            assert!(
                Instant::now() < deadline,
                "fake pi never recorded its {what} at {}",
                path.display()
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(unix)]
    fn attempts_count(path: &Path) -> usize {
        std::fs::read_to_string(path)
            .map(|s| s.lines().count())
            .unwrap_or(0)
    }

    // S2/S3/S7: the invocation shape. Provider and model are passed per spawn
    // (S7), so pi can never fall back to the provider it would pick on its own.
    // B1 of `agent-question-bridge.md`: the question extension is loaded with a
    // second `-e`, next to the built-in MCP support, because `--no-extensions`
    // leaves pi without any way to ask the human anything. M2 of
    // `permission-modes.md`: the permission gate is the third `-e`, loaded right
    // after it — a gate nobody loads is a gate that blocks nothing. H2 of
    // `subagent-helpers.md`: the subagent helpers are the fourth, because a
    // session that cannot be loaded with them cannot delegate at all — and S7 of
    // `agent-profiles.md`: that fourth entry and the routing table only travel
    // when the human opened the delegation gate.
    #[test]
    fn spawn_args_match_the_pi_rpc_invocation() {
        let args = spawn_args(
            Path::new("/tmp/sessions/1-1700000000.jsonl"),
            SessionModel {
                provider: "nan",
                model: "deepseek-v4-flash",
                thinking: Some("high"),
            },
            SpawnLayout {
                ask_extension: Some(Path::new("/tmp/nabla/extensions/nabla-ask.ts")),
                tool_image_context_extension: Some(Path::new(
                    "/tmp/nabla/extensions/nabla-tool-image-context.ts",
                )),
                permissions_extension: Some(Path::new(
                    "/tmp/nabla/extensions/nabla-permissions.ts",
                )),
                subagents_extension: Some(Path::new("/tmp/nabla/extensions/nabla-subagents.ts")),
                data_dir: Some(Path::new("/tmp/nabla")),
                delegating: true,
            },
        );
        assert_eq!(
            args,
            vec![
                "--mode".to_string(),
                "rpc".to_string(),
                "--session".to_string(),
                "/tmp/sessions/1-1700000000.jsonl".to_string(),
                "--provider".to_string(),
                "nan".to_string(),
                "--model".to_string(),
                "deepseek-v4-flash".to_string(),
                // S2 of `composer-inputs.md`: a NEW session starts at the
                // persisted effort, right after the model it applies to.
                "--thinking".to_string(),
                "high".to_string(),
                "--no-extensions".to_string(),
                "-e".to_string(),
                "builtin:mcp".to_string(),
                "-e".to_string(),
                "/tmp/nabla/extensions/nabla-tool-image-context.ts".to_string(),
                "-e".to_string(),
                "/tmp/nabla/extensions/nabla-ask.ts".to_string(),
                "-e".to_string(),
                "/tmp/nabla/extensions/nabla-permissions.ts".to_string(),
                "-e".to_string(),
                "/tmp/nabla/extensions/nabla-subagents.ts".to_string(),
                "--append-system-prompt".to_string(),
                // S7 of `agent-profiles.md`: with the gate open the identity
                // carries the routing table.
                compose_system_prompt(true),
            ]
        );
        // The identity actually says who we are: it is not an empty placeholder.
        assert!(NABLA_SYSTEM_PROMPT.contains("Nabla"));
        // And it must never claim the terminal harness's identity.
        assert!(!NABLA_SYSTEM_PROMPT.contains("el Gentleman"));
    }

    // Without a materialized extension the session still has to start: the agent
    // simply has no ask tools, no gate and no delegation, and the flag list must
    // not carry a dangling `-e`.
    #[test]
    fn spawn_args_omit_the_extra_flag_when_no_extension_was_materialized() {
        let args = spawn_args(
            Path::new("/tmp/1.jsonl"),
            SessionModel {
                provider: "nan",
                model: "m",
                thinking: None,
            },
            SpawnLayout::default(),
        );
        // Only the built-in MCP support is loaded back: one `-e` pair, no second.
        assert_eq!(
            args.iter().filter(|arg| *arg == "-e").count(),
            1,
            "a missing extension must not leave a dangling flag: {args:?}"
        );
        assert_eq!(
            args.iter().filter(|arg| *arg == "builtin:mcp").count(),
            1,
            "the MCP flag rides with its own -e: {args:?}"
        );
        // The identity is the last flag pair either way.
        assert_eq!(args.last(), Some(&compose_system_prompt(false)));
        // S2 of `composer-inputs.md`: no level chosen means no flag at all, so pi
        // keeps its own `defaultThinkingLevel` instead of receiving a word this
        // build could not validate.
        assert!(
            !args.iter().any(|arg| arg == "--thinking"),
            "a session with no level must not carry --thinking: {args:?}"
        );
    }

    // S8 of `agent-profiles.md`: with the gate closed the invocation is today's,
    // exactly — the helpers exist on disk and are simply not loaded, and the
    // prompt is the identity with no routing table.
    #[test]
    fn spawn_args_with_the_gate_closed_are_the_invocation_without_delegation() {
        let args = spawn_args(
            Path::new("/tmp/1.jsonl"),
            SessionModel {
                provider: "nan",
                model: "m",
                thinking: None,
            },
            SpawnLayout {
                ask_extension: Some(Path::new("/d/nabla-ask.ts")),
                tool_image_context_extension: None,
                permissions_extension: Some(Path::new("/d/nabla-permissions.ts")),
                // The helpers were materialized; this spawn decided not to load
                // them, which is the whole point of the gate.
                subagents_extension: None,
                data_dir: Some(Path::new("/d")),
                delegating: false,
            },
        );
        assert_eq!(
            args,
            vec![
                "--mode".to_string(),
                "rpc".to_string(),
                "--session".to_string(),
                "/tmp/1.jsonl".to_string(),
                "--provider".to_string(),
                "nan".to_string(),
                "--model".to_string(),
                "m".to_string(),
                "--no-extensions".to_string(),
                "-e".to_string(),
                "builtin:mcp".to_string(),
                "-e".to_string(),
                "/d/nabla-ask.ts".to_string(),
                "-e".to_string(),
                "/d/nabla-permissions.ts".to_string(),
                "--append-system-prompt".to_string(),
                compose_system_prompt(false),
            ]
        );
    }

    // S3/S7: opening the gate adds exactly one `-e` pair and one prompt section,
    // at the same positions every other extension and the identity already have.
    #[test]
    fn opening_the_gate_adds_only_the_helpers_and_the_routing_table() {
        let layout = |subagents: Option<&'static Path>, delegating: bool| SpawnLayout {
            ask_extension: Some(Path::new("/d/nabla-ask.ts")),
            tool_image_context_extension: None,
            permissions_extension: Some(Path::new("/d/nabla-permissions.ts")),
            subagents_extension: subagents,
            data_dir: Some(Path::new("/d")),
            delegating,
        };
        let model = SessionModel {
            provider: "nan",
            model: "m",
            thinking: None,
        };
        let closed = spawn_args(Path::new("/tmp/1.jsonl"), model, layout(None, false));
        let open = spawn_args(
            Path::new("/tmp/1.jsonl"),
            model,
            layout(Some(Path::new("/d/nabla-subagents.ts")), true),
        );

        assert_eq!(
            open.len(),
            closed.len() + 2,
            "one flag and one path, and nothing else: {open:?} vs {closed:?}"
        );
        assert_eq!(open[open.len() - 4], "-e");
        assert_eq!(open[open.len() - 3], "/d/nabla-subagents.ts");
        assert_eq!(open.last(), Some(&compose_system_prompt(true)));
        // The flags before that pair are the same ones the closed spawn used.
        assert_eq!(
            open[..open.len() - 4],
            closed[..closed.len() - 2],
            "only the helpers flag is new: {open:?} vs {closed:?}"
        );
    }

    // S7/S8: the composition itself, both ways. Closed is the identity byte for
    // byte — the file before the marker, which is what every session received
    // before delegation existed — and open is that same text plus one section.
    #[test]
    fn compose_system_prompt_is_gated_by_the_master_switch() {
        let (identity, _) = NABLA_SYSTEM_PROMPT
            .split_once(DELEGATING_OPEN)
            .expect("the routing table lives behind its marker");
        let closed = compose_system_prompt(false);
        assert_eq!(
            closed, identity,
            "S8: closed, the prompt is the bytes before the marker"
        );
        assert!(
            closed.ends_with("Be direct and concise.\n"),
            "S8: no trailing drift either: {closed:?}"
        );
        assert!(!closed.contains("## Delegating"));
        assert!(!closed.contains("nabla:delegating"));

        let open = compose_system_prompt(true);
        assert!(
            open.starts_with(&closed),
            "open is the same identity plus a section"
        );
        assert!(open.contains("## Delegating"));
        // Phrase checks run on the whitespace-flattened text, so re-wrapping the
        // markdown can never break them.
        let flat = open.split_whitespace().collect::<Vec<_>>().join(" ");
        // S7: the four questions, one line each.
        for role in ["explorer", "researcher", "worker", "judge"] {
            assert!(flat.contains(role), "S7 routes through `{role}`: {flat}");
        }
        // S7: the thresholds and the two judges of different families.
        assert!(flat.contains("more than one read batch"));
        assert!(flat.contains("different model families"));
        // S7: the honest limits.
        assert!(flat.contains("cannot ask the person anything"));
        assert!(flat.contains("cannot delegate further"));
        assert!(flat.contains("at most 4 children"));
        // The markers are for the split, never for the model.
        assert!(!open.contains("<!--"), "{open}");
    }

    // The browser pane became drivable when the MCP server landed, and this
    // prompt went on claiming the opposite for long enough that the agent
    // answered "no puedo ver esa pestaña" while ten `nabla-browser` tools were
    // connected in the same session. The prompt is the only place that can draw
    // the line between "the drawer is the human's" and "this one tab is yours".
    #[test]
    fn the_identity_tells_the_agent_it_can_drive_the_browser_pane() {
        assert!(
            NABLA_SYSTEM_PROMPT.contains("nabla-browser"),
            "without the server name the agent cannot find its browser tools"
        );
        for tool in ["navigate", "eval", "click", "list_targets"] {
            assert!(
                NABLA_SYSTEM_PROMPT.contains(tool),
                "the identity must name `{tool}`"
            );
        }
        // The sentence that caused the denial. The drawer is still the human's,
        // but stating it as "not yours" also denies the browser tools.
        assert!(
            !NABLA_SYSTEM_PROMPT.contains("not yours"),
            "a blanket claim over the drawer also denies the browser tools"
        );
        // The honest limits stay stated: no screenshot, no other tabs.
        assert!(NABLA_SYSTEM_PROMPT.contains("screenshots"));
        // And what to do when there is nothing to drive. Asserted on a fragment
        // that cannot be split by re-wrapping the file.
        assert!(NABLA_SYSTEM_PROMPT.contains("no view is open"));
    }

    // B1: the tool list a user can only trust if it is really in the extension.
    #[test]
    fn the_question_extension_registers_the_three_ask_tools() {
        for tool in ["ask_select", "ask_confirm", "ask_input"] {
            assert!(
                ASK_EXTENSION_SOURCE.contains(tool),
                "the extension must register `{tool}`"
            );
        }
        // S2: the tools are dialogs that defer to pi's UI sub-protocol, never a
        // paraphrase of it.
        for dialog in ["ctx.ui.select(", "ctx.ui.confirm(", "ctx.ui.input("] {
            assert!(
                ASK_EXTENSION_SOURCE.contains(dialog),
                "the extension must call `{dialog}`"
            );
        }
        // S4: no question carries a timeout, in code or as a field. The word in
        // prose is fine; the `timeout:` field is what pi would honour.
        assert!(
            !ASK_EXTENSION_SOURCE.contains("timeout:"),
            "a question must never carry a timeout (S4)"
        );
        // S2: there is no built-in ask extension, and the identity must never
        // claim otherwise (L3 of the task doc).
        assert!(!ASK_EXTENSION_SOURCE.contains("builtin:ask"));
    }

    // S5: the identity announces the capability, because a capability the prompt
    // never mentions is half a feature (L8 of `webview-control.md`).
    #[test]
    fn the_identity_announces_the_ask_tools() {
        for tool in ["ask_select", "ask_confirm", "ask_input"] {
            assert!(
                NABLA_SYSTEM_PROMPT.contains(tool),
                "the identity must name `{tool}`"
            );
        }
    }

    // B1: the extension is embedded and written to the data dir at boot, so `-e`
    // always points at a file that matches this binary.
    #[test]
    fn materialize_ask_extension_writes_the_embedded_source_idempotently() {
        let scratch = Scratch::new("ask_extension");
        let path = materialize_ask_extension(&scratch.dir).expect("materialize");
        assert_eq!(path, scratch.dir.join("extensions").join("nabla-ask.ts"));
        assert_eq!(
            std::fs::read_to_string(&path).expect("read back"),
            ASK_EXTENSION_SOURCE
        );
        // A second boot answers the same path and rewrites the same bytes.
        let again = materialize_ask_extension(&scratch.dir).expect("materialize again");
        assert_eq!(again, path);
        assert_eq!(
            std::fs::read_to_string(&path).expect("read back"),
            ASK_EXTENSION_SOURCE
        );
    }

    // M2: the gate is embedded next to the question extension, and a stale copy
    // under the data dir is replaced (an app update must not keep an old gate).
    #[test]
    fn materialize_permissions_extension_writes_the_embedded_source_idempotently() {
        let scratch = Scratch::new("permissions_extension");
        let path = materialize_permissions_extension(&scratch.dir).expect("materialize");
        assert_eq!(
            path,
            scratch.dir.join("extensions").join("nabla-permissions.ts")
        );
        assert_eq!(
            std::fs::read_to_string(&path).expect("read back"),
            PERMISSIONS_EXTENSION_SOURCE
        );
        std::fs::write(&path, "// stale gate\n").expect("write stale copy");
        let again = materialize_permissions_extension(&scratch.dir).expect("rematerialize");
        assert_eq!(again, path);
        assert_eq!(
            std::fs::read_to_string(&path).expect("read back"),
            PERMISSIONS_EXTENSION_SOURCE,
            "a stale gate must be replaced by the embedded one"
        );
    }

    // M2: the gate is only a gate if it really reads the mode per call, asks
    // before a command, and never degrades to `yolo` when it cannot read the
    // projection (L4: the fail-safe direction is `write`).
    #[test]
    fn the_permissions_extension_reads_the_mode_on_every_tool_call() {
        for needle in [
            "pi.on(\"tool_call\"",
            "NABLA_DATA_DIR",
            "permissions.json",
            "ctx.hasUI",
            "ctx.ui.confirm(",
        ] {
            assert!(
                PERMISSIONS_EXTENSION_SOURCE.contains(needle),
                "the gate must contain `{needle}`"
            );
        }
        // The three modes and the four tools S3 names, spelled out.
        for word in ["\"read\"", "\"write\"", "\"yolo\""] {
            assert!(PERMISSIONS_EXTENSION_SOURCE.contains(word), "{word}");
        }
        for tool in ["bash", "powershell", "edit", "write"] {
            assert!(PERMISSIONS_EXTENSION_SOURCE.contains(tool), "{tool}");
        }
        // L4: a read failure answers `write`, never `yolo`.
        assert!(
            !PERMISSIONS_EXTENSION_SOURCE.contains("return \"yolo\""),
            "an unreadable projection must never fall back to yolo"
        );
        // The sibling-preflight effect is documented where it can be read.
        assert!(PERMISSIONS_EXTENSION_SOURCE.contains("preflight"));
    }

    // H2 of `subagent-helpers.md`: the four tools a session can only have if this
    // extension is loaded, and the two facts the feature would be dishonest
    // without — no recursion, and the permission gate applied to the child's
    // allowlist (H1.1: the parent's `tool_call` hook never sees a child).
    // S1 of `agent-profiles.md`: and the profiles are Nabla's file, never a
    // markdown convention inside the project.
    #[test]
    fn the_subagents_extension_registers_the_four_tools() {
        for tool in [
            "run_agent",
            "agent_status",
            "agent_cancel",
            "agent_send_message",
        ] {
            assert!(
                SUBAGENTS_EXTENSION_SOURCE.contains(tool),
                "the extension must register `{tool}`"
            );
        }
        // H1.1: the gate is applied while the allowlist is built, reading the
        // same projection the gate itself reads on every tool call.
        assert!(SUBAGENTS_EXTENSION_SOURCE.contains("permissions.json"));
        assert!(SUBAGENTS_EXTENSION_SOURCE.contains("NABLA_DATA_DIR"));
        // H1.2/H1.3: the SDK is the runner, and the child's file is ours to place.
        for needle in ["createAgentSession", "SessionManager.open", "excludeTools"] {
            assert!(
                SUBAGENTS_EXTENSION_SOURCE.contains(needle),
                "the extension must use `{needle}`"
            );
        }
        // H2: the host contract is the manifest, keyed by the parent's own path.
        assert!(SUBAGENTS_EXTENSION_SOURCE.contains("getSessionFile()"));
        assert!(SUBAGENTS_EXTENSION_SOURCE.contains("parentSessionPath"));
        assert!(SUBAGENTS_EXTENSION_SOURCE.contains("\"subagents\""));
        // S6: a child never asks the human anything, so the extension must not
        // reach for the ask dialogs the question bridge owns.
        assert!(!SUBAGENTS_EXTENSION_SOURCE.contains("ctx.ui.select("));
        assert!(!SUBAGENTS_EXTENSION_SOURCE.contains("ctx.ui.input("));
    }

    // S1 of `agent-profiles.md`: the defect this feature exists to fix. The
    // extension read `<cwd>/<CONFIG_DIR_NAME>/agents`, i.e. `.pi/agents` inside
    // the project, and parsed frontmatter from it. Profiles are Nabla's now: one
    // JSON file under the data dir, and nothing else.
    #[test]
    fn the_subagents_extension_reads_nablas_profile_store_and_not_the_project() {
        for needle in ["agents.json", "loadProfiles", "raw.enabled === true"] {
            assert!(
                SUBAGENTS_EXTENSION_SOURCE.contains(needle),
                "the extension must read Nabla's store: `{needle}` is missing"
            );
        }
        // The read-from-the-project path and its parser are gone, not disabled.
        for gone in [
            "splitFrontmatter",
            "readdirSync",
            "fieldTools",
            "`${join(cwd, CONFIG_DIR_NAME, \"agents\")}",
        ] {
            assert!(
                !SUBAGENTS_EXTENSION_SOURCE.contains(gone),
                "`{gone}` belongs to the retired `.pi/agents` reader"
            );
        }
        // S3: with nothing enabled, the answer is honest and points at Settings.
        assert!(SUBAGENTS_EXTENSION_SOURCE.contains("Settings → Subagents"));
        // S6: the model resolution order, in the order the spec names.
        assert!(SUBAGENTS_EXTENSION_SOURCE.contains("definition.model || store.defaultModel"));
    }

    // H2: the extension is embedded and written at boot, so `-e` always points at
    // a file that matches this binary — same rule as the two extensions above.
    #[test]
    fn materialize_subagents_extension_writes_the_embedded_source_idempotently() {
        let scratch = Scratch::new("subagents_extension");
        let path = materialize_subagents_extension(&scratch.dir).expect("materialize");
        assert_eq!(
            path,
            scratch.dir.join("extensions").join("nabla-subagents.ts")
        );
        assert_eq!(
            std::fs::read_to_string(&path).expect("read back"),
            SUBAGENTS_EXTENSION_SOURCE
        );
        std::fs::write(&path, "// stale helpers\n").expect("write stale copy");
        let again = materialize_subagents_extension(&scratch.dir).expect("rematerialize");
        assert_eq!(again, path);
        assert_eq!(
            std::fs::read_to_string(&path).expect("read back"),
            SUBAGENTS_EXTENSION_SOURCE,
            "a stale copy must be replaced by the embedded one"
        );
        // S1: the built-in templates land beside the extension, byte for byte the
        // asset the Rust mirror embeds — no second copy of the prose.
        let defaults = scratch.dir.join("extensions").join(AGENT_DEFAULTS_FILE);
        assert_eq!(
            std::fs::read_to_string(&defaults).expect("the defaults travel with the extension"),
            crate::agents::defaults_source(),
            "the extension reads the same bytes `agents.rs` embeds"
        );
    }

    // L4: the child learns WHERE the projection is (`NABLA_DATA_DIR`), never WHAT
    // the mode is — an environment is fixed at spawn time, so a mode in it could
    // not change without restarting the session (S2).
    #[test]
    fn build_command_forwards_the_data_dir_and_never_the_mode() {
        let command = build_command(
            "pi",
            Path::new("/tmp/1.jsonl"),
            SessionModel {
                provider: "nan",
                model: "m",
                thinking: None,
            },
            Path::new("/tmp"),
            SpawnLayout {
                ask_extension: None,
                tool_image_context_extension: None,
                permissions_extension: Some(Path::new("/data/extensions/nabla-permissions.ts")),
                subagents_extension: None,
                data_dir: Some(Path::new("/data")),
                delegating: false,
            },
        );
        let envs: Vec<(String, String)> = command
            .get_envs()
            .map(|(name, value)| {
                (
                    name.to_string_lossy().to_string(),
                    value
                        .map(|value| value.to_string_lossy().to_string())
                        .unwrap_or_default(),
                )
            })
            .collect();
        let data_dir = envs
            .iter()
            .find(|(name, _)| name == "NABLA_DATA_DIR")
            .expect("the child must learn where the projection lives");
        assert_eq!(data_dir.1, "/data");
        assert!(
            !envs
                .iter()
                .any(|(name, _)| name.to_uppercase().contains("PERMISSION")),
            "the mode itself must never travel in the environment: {envs:?}"
        );
    }

    // B2 end to end: a request from the child reaches the sink typed, and the
    // answer reaches the child's stdin as the exact protocol line.
    #[cfg(unix)]
    #[test]
    fn extension_ui_request_is_forwarded_then_answered_on_stdin() {
        let scratch = Scratch::new("ui_answer");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI_UI);
        let collected = Arc::new(Collected::default());
        let extension = scratch.path("nabla-ask.ts");
        let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts())
            .with_ask_extension(extension.clone());

        let report = manager
            .spawn(
                "s1",
                script.to_str().unwrap(),
                &scratch.path("s1.jsonl"),
                SessionModel {
                    provider: TEST_PROVIDER,
                    model: TEST_MODEL,
                    thinking: None,
                },
                &scratch.dir,
            )
            .expect("spawn");
        assert_eq!(
            report.outcome,
            StartupOutcome::Ready,
            "stderr: {:?}",
            report.stderr_tail
        );

        // The extension path reached the child as a second `-e`.
        let args = recorded_args(&scratch, "fake-pi.sh");
        let extension_flag = args
            .iter()
            .position(|arg| arg == extension.to_string_lossy().as_ref());
        let extension_at = extension_flag.expect("-e <path> must reach the child");
        assert_eq!(args.get(extension_at - 1).map(String::as_str), Some("-e"));

        // The question is typed on the way to the webview.
        let events = collected.wait_for("extension ui request", |events| {
            events.iter().any(|(key, event)| {
                key == "s1" && matches!(event, AgentEvent::ExtensionUiRequest { .. })
            })
        });
        let request = events
            .iter()
            .find_map(|(_, event)| match event {
                AgentEvent::ExtensionUiRequest {
                    id,
                    method,
                    title,
                    options,
                    message,
                    placeholder,
                } => Some((
                    id.clone(),
                    method.clone(),
                    title.clone(),
                    options.clone(),
                    message.clone(),
                    placeholder.clone(),
                )),
                _ => None,
            })
            .expect("typed request");
        assert_eq!(request.0, "ui-1");
        assert_eq!(request.1, "select");
        assert_eq!(request.2.as_deref(), Some("Which one?"));
        assert_eq!(request.3, Some(vec!["A".to_string(), "B".to_string()]));
        assert_eq!(request.4, None);
        assert_eq!(request.5, None);

        // The answer reaches the child as one exact line, not as a request.
        manager
            .answer_ui_request("s1", "ui-1", &UiAnswer::Value { value: "A".into() })
            .expect("answer");
        let answers = recorded_answers(&scratch, "fake-pi.sh");
        assert_eq!(
            answers,
            vec![r#"{"type":"extension_ui_response","id":"ui-1","value":"A"}"#.to_string()]
        );

        // A session with no child cannot be answered: it is an error, never silence.
        assert!(matches!(
            manager.answer_ui_request("ghost", "ui-1", &UiAnswer::Cancelled { cancelled: true }),
            Err(ProcessError::NotRunning(_))
        ));
        manager.stop_all();
    }

    // S7: the configured provider and model reach the child process, in the
    // exact flag order pi expects. Asserted on the child's own argv, not on the
    // builder, so a broken pipe of the setting would show up here.
    #[cfg(unix)]
    #[test]
    fn spawn_forwards_the_configured_provider_and_model() {
        let scratch = Scratch::new("provider_args");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI);
        let collected = Arc::new(Collected::default());
        let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());

        let report = manager
            .spawn(
                "s1",
                script.to_str().unwrap(),
                &scratch.path("s1.jsonl"),
                SessionModel {
                    provider: "nan",
                    model: "glm5.3",
                    thinking: Some("high"),
                },
                &scratch.dir,
            )
            .expect("spawn");
        assert_eq!(
            report.outcome,
            StartupOutcome::Ready,
            "stderr: {:?}",
            report.stderr_tail
        );

        let args = recorded_args(&scratch, "fake-pi.sh");
        let provider_at = args.iter().position(|arg| arg == "--provider");
        let model_at = args.iter().position(|arg| arg == "--model");
        assert_eq!(
            provider_at
                .and_then(|at| args.get(at + 1))
                .map(String::as_str),
            Some("nan"),
            "the child must receive --provider nan, got {args:?}"
        );
        assert_eq!(
            model_at.and_then(|at| args.get(at + 1)).map(String::as_str),
            Some("glm5.3"),
            "the child must receive --model glm5.3, got {args:?}"
        );
        let session_at = args
            .iter()
            .position(|arg| arg == "--session")
            .expect("--session");
        assert!(
            session_at < provider_at.unwrap_or(0) && provider_at.unwrap() < model_at.unwrap(),
            "flags follow --session in provider-then-model order: {args:?}"
        );
        // S2 of `composer-inputs.md`: the persisted effort rides along, so a NEW
        // session starts where the effort selector was left.
        let thinking_at = args.iter().position(|arg| arg == "--thinking");
        assert_eq!(
            thinking_at
                .and_then(|at| args.get(at + 1))
                .map(String::as_str),
            Some("high"),
            "the child must receive --thinking high, got {args:?}"
        );
        manager.stop_all();
    }

    // S1/S5: the child never inherits the host environment wholesale.
    #[test]
    fn env_allowlist_forwards_only_engine_variables() {
        let vars: Vec<(String, String)> = vec![
            ("PATH", "/usr/bin:/bin"),
            ("HOME", "/home/user"),
            ("NODE_PATH", "/node/modules"),
            ("PI_CODING_AGENT_DIR", "/home/user/.omp/agent"),
            ("PI_SESSION_FILE", "must-not-leak"),
            ("ANTHROPIC_API_KEY", "anthropic-token"),
            ("GOOGLE_CLOUD_PROJECT", "project"),
            ("OPENAI_API_KEY", "openai-token"),
            ("AWS_SECRET_ACCESS_KEY", "must-not-leak"),
            ("SECRET_TOKEN", "must-not-leak"),
            ("RANDOM_THING", "must-not-leak"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();

        let kept = forwarded_env(vars);
        let names: Vec<&str> = kept.iter().map(|(k, _)| k.as_str()).collect();
        assert!(names.contains(&"PATH"));
        assert!(names.contains(&"HOME"));
        assert!(names.contains(&"NODE_PATH"));
        // The user's agent dir must travel with the child, or it reads another
        // pi's configuration (the MCP list came back empty without it).
        assert!(names.contains(&"PI_CODING_AGENT_DIR"));
        // But never our own session identity: the child must not inherit it.
        assert!(!names.contains(&"PI_SESSION_FILE"));
        assert!(names.contains(&"ANTHROPIC_API_KEY"));
        assert!(names.contains(&"GOOGLE_CLOUD_PROJECT"));
        assert!(names.contains(&"OPENAI_API_KEY"));
        assert!(
            !names
                .iter()
                .any(|n| n.starts_with("AWS_") || n.contains("SECRET") || n.starts_with("RANDOM_")),
            "allowlist leaked a non-engine variable: {names:?}"
        );
        // Values are forwarded untouched.
        let path = kept.iter().find(|(k, _)| k == "PATH").expect("PATH");
        assert_eq!(path.1, "/usr/bin:/bin");
    }

    // S5: the Windows kill targets the whole tree, not just the child (the
    // defect the Stark reference has, and the opposite of libc's Unix-only kill).
    #[test]
    fn windows_kill_command_targets_the_process_tree() {
        assert_eq!(
            kill_tree_args(4242, false),
            vec!["/T".to_string(), "/PID".to_string(), "4242".to_string()]
        );
        assert_eq!(
            kill_tree_args(4242, true),
            vec![
                "/T".to_string(),
                "/F".to_string(),
                "/PID".to_string(),
                "4242".to_string()
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn retirement_vetoes_streaming_then_releases_only_the_idle_child() {
        let scratch = Scratch::new("hibernate");
        let script = write_script(&scratch, "idle.sh", &scratch.path("tries"), &scratch.path("done"), r#"#!/bin/sh
printf '%s\n' '{"type":"response","id":"__startup_probe__","success":true}'
active=true
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([0-9]*\)".*/\1/p')
  [ -n "$id" ] || continue
  printf '{"type":"response","id":"%s","success":true,"data":{"isStreaming":%s,"isCompacting":false,"pendingMessageCount":0}}\n' "$id" "$active"
  active=false
done
"#);
        let manager = ProcessManager::with_timeouts(Arc::new(|_, _| {}), test_timeouts());
        let model = SessionModel { provider: TEST_PROVIDER, model: TEST_MODEL, thinking: None };
        let report = manager.spawn("1", script.to_str().unwrap(), &scratch.path("one.jsonl"), model, &scratch.dir).unwrap();
        assert_eq!(report.status, RuntimeStatus::Ready);
        assert!(!manager.hibernate_idle("1"));
        assert!(manager.hibernate_idle("1"));
        assert!(manager.live_ids().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn spawn_reaches_ready_then_forwards_streamed_events() {
        let scratch = Scratch::new("ready");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI);
        let collected = Arc::new(Collected::default());
        let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());

        let report = manager
            .spawn(
                "s1",
                script.to_str().unwrap(),
                &scratch.path("s1.jsonl"),
                SessionModel {
                    provider: TEST_PROVIDER,
                    model: TEST_MODEL,
                    thinking: None,
                },
                &scratch.dir,
            )
            .expect("spawn");
        assert_eq!(
            report.outcome,
            StartupOutcome::Ready,
            "stderr: {:?}",
            report.stderr_tail
        );
        assert_eq!(report.status, RuntimeStatus::Ready);
        assert!(report.pid.unwrap_or(0) > 0);
        assert_eq!(
            attempts_count(&attempts),
            1,
            "identical process must not respawn"
        );

        // Readiness is a state transition the webview can observe (S4).
        collected.wait_for("ready status", |events| {
            statuses(events).contains(&RuntimeStatus::Ready)
        });
        assert_eq!(
            manager.status("s1").map(|s| s.status),
            Some(RuntimeStatus::Ready)
        );

        // S6: pi's streamed assistant text is decoded and forwarded per session.
        let response = manager
            .send("s1", "prompt", {
                let mut map = Map::new();
                map.insert("message".to_string(), json!("hi"));
                map
            })
            .expect("prompt response");
        assert_eq!(
            response.id.as_deref(),
            Some("1"),
            "response must echo our request id"
        );
        assert_eq!(response.command.as_deref(), Some("prompt"));
        assert!(response.success);
        assert_eq!(
            manager.status("s1").map(|s| s.status),
            Some(RuntimeStatus::Running)
        );

        let events = collected.wait_for("streamed deltas", |events| {
            message_updates(events).len() >= 2
        });
        assert_eq!(
            message_updates(&events),
            vec![
                (Some("s1".to_string()), Some("Hel".to_string())),
                (Some("s1".to_string()), Some("lo".to_string())),
            ],
            "deltas arrive in order and are stamped with their session"
        );
        let ordering = statuses(&events);
        assert_eq!(
            ordering.first(),
            Some(&RuntimeStatus::Spawning),
            "spawn announces Spawning before Ready: {ordering:?}"
        );
        assert!(ordering.contains(&RuntimeStatus::Running), "{ordering:?}");
        assert!(
            events
                .iter()
                .any(|(key, event)| key == "s1" && matches!(event, AgentEvent::AgentStart)),
            "agent_start forwarded"
        );

        // S4: a graceful stop terminates the child and reports Stopped.
        manager.stop_and_wait("s1").expect("stop");
        assert!(
            !manager.contains("s1"),
            "a stopped session must not stay registered"
        );
        assert_eq!(manager.status("s1"), None);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !marker.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        let log = std::fs::read_to_string(&marker).unwrap_or_default();
        assert!(
            log.contains("exited"),
            "fake pi never reached its exit path: {log:?}"
        );
        let events = collected.wait_for("stopped status", |events| {
            statuses(events).contains(&RuntimeStatus::Stopped)
        });
        assert!(
            events.iter().any(|(key, event)| key == "s1"
                && matches!(event, AgentEvent::ProcessExit { code: Some(0), .. })),
            "synthetic process_exit with a clean code: {events:#?}"
        );
    }

    // S2 of `turn-continuity.md`: a stop goes through pi's own `abort` and waits
    // for the turn to settle, so the session — and the turn it just closed —
    // survive instead of dying with the pipe.
    #[cfg(unix)]
    #[test]
    fn abort_settles_the_turn_and_keeps_the_session_alive() {
        let scratch = Scratch::new("abort_settles");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI_ABORT);
        let collected = Arc::new(Collected::default());
        let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());

        let report = manager
            .spawn(
                "s1",
                script.to_str().unwrap(),
                &scratch.path("s1.jsonl"),
                SessionModel {
                    provider: TEST_PROVIDER,
                    model: TEST_MODEL,
                    thinking: None,
                },
                &scratch.dir,
            )
            .expect("spawn");
        assert_eq!(
            report.outcome,
            StartupOutcome::Ready,
            "stderr: {:?}",
            report.stderr_tail
        );

        // A turn really is running, so the abort has something to close.
        let prompt = manager
            .send("s1", "prompt", {
                let mut map = Map::new();
                map.insert("message".to_string(), json!("hi"));
                map
            })
            .expect("prompt response");
        assert!(prompt.success);
        assert_eq!(
            manager.status("s1").map(|s| s.status),
            Some(RuntimeStatus::Running)
        );

        let started = Instant::now();
        let outcome = manager.abort_and_wait("s1").expect("abort");
        let waited = started.elapsed();

        assert_eq!(outcome, AbortOutcome::Settled, "pi closed the turn itself");
        assert!(
            waited < test_timeouts().abort_grace,
            "a settled abort returns inside the grace instead of waiting it out: {waited:?}"
        );
        // S2: the session survives, addressable, with no kill behind the stop.
        assert!(
            manager.contains("s1"),
            "a settled stop must not unregister the session"
        );
        assert_eq!(
            manager.status("s1").map(|s| s.status),
            Some(RuntimeStatus::Ready),
            "the process is idle again, not stopped"
        );
        let events = collected.snapshot();
        assert!(
            !events
                .iter()
                .any(|(_, event)| matches!(event, AgentEvent::ProcessExit { .. })),
            "nothing was killed, so nothing exited: {events:#?}"
        );
        // The turn ended through the protocol, with the reason the UI needs.
        assert!(
            events.iter().any(|(key, event)| key == "s1"
                && matches!(
                    event,
                    AgentEvent::TurnEnd {
                        stop_reason: Some(StopReason::Aborted),
                        ..
                    }
                )),
            "the aborted turn is forwarded with its reason: {events:#?}"
        );
        // The request reached the child as the protocol's own frame, once, with
        // our id and no empty payload fields.
        let aborts = recorded_aborts(&scratch, "fake-pi.sh");
        assert_eq!(aborts.len(), 1, "exactly one abort frame: {aborts:?}");
        let frame: Value = serde_json::from_str(&aborts[0]).expect("one JSON line");
        assert_eq!(frame["type"], json!("abort"));
        assert_eq!(
            frame["id"],
            json!("2"),
            "the id is ours, minted like every other request"
        );
        assert_eq!(
            frame.as_object().map(Map::len),
            Some(2),
            "nothing but the type and the id travels: {}",
            aborts[0]
        );

        // And the session still takes work: the same child answers a new turn.
        let again = manager
            .send("s1", "prompt", {
                let mut map = Map::new();
                map.insert("message".to_string(), json!("again"));
                map
            })
            .expect("the session must stay usable after a settled stop");
        assert!(again.success);
        assert_eq!(
            attempts_count(&attempts),
            1,
            "the stop never respawned the child"
        );
        manager.stop_all();
    }

    // S2: the fallback is today's behaviour, unchanged. A child that ignores the
    // abort is killed after the bounded wait, unregistered, and reported Stopped
    // with its synthetic exit — exactly what a stop did before this feature.
    #[cfg(unix)]
    #[test]
    fn a_child_that_never_settles_is_killed_after_the_grace() {
        let scratch = Scratch::new("abort_deaf");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(
            &scratch,
            "fake-pi.sh",
            &attempts,
            &marker,
            FAKE_PI_ABORT_DEAF,
        );
        let collected = Arc::new(Collected::default());
        let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());

        let report = manager
            .spawn(
                "s1",
                script.to_str().unwrap(),
                &scratch.path("s1.jsonl"),
                SessionModel {
                    provider: TEST_PROVIDER,
                    model: TEST_MODEL,
                    thinking: None,
                },
                &scratch.dir,
            )
            .expect("spawn");
        assert_eq!(
            report.outcome,
            StartupOutcome::Ready,
            "stderr: {:?}",
            report.stderr_tail
        );

        let started = Instant::now();
        let outcome = manager.abort_and_wait("s1").expect("abort");
        let waited = started.elapsed();

        assert_eq!(
            outcome,
            AbortOutcome::Killed,
            "a child that never settles is killed"
        );
        assert!(
            waited >= test_timeouts().abort_grace,
            "the abort is given its whole grace before the kill: {waited:?}"
        );
        assert_eq!(
            recorded_aborts(&scratch, "fake-pi.sh").len(),
            1,
            "the abort was really sent before the kill"
        );
        assert!(
            !manager.contains("s1"),
            "a killed session is no longer registered"
        );
        assert_eq!(manager.status("s1"), None);
        let events = collected.wait_for("stopped status", |events| {
            statuses(events).contains(&RuntimeStatus::Stopped)
        });
        assert!(
            events.iter().any(|(key, event)| key == "s1"
                && matches!(event, AgentEvent::ProcessExit { code: Some(0), .. })),
            "the kill still reports the synthetic exit: {events:#?}"
        );
    }

    // S2 keeps `stop_and_wait`'s contract on this new path too: a stop for a key
    // nothing runs under is nothing to abort and nothing to kill, not an error.
    #[test]
    fn abort_without_a_session_reports_nothing_running() {
        let collected = Arc::new(Collected::default());
        let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());
        assert_eq!(
            manager.abort_and_wait("ghost").expect("idempotent"),
            AbortOutcome::NotRunning
        );
        assert!(
            collected.snapshot().is_empty(),
            "nothing to stop, nothing announced"
        );
    }

    #[cfg(unix)]
    #[test]
    fn crash_before_ready_is_retried_exactly_once() {
        let scratch = Scratch::new("crash");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI_CRASH);
        let collected = Arc::new(Collected::default());
        let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());

        let report = manager
            .spawn(
                "s1",
                script.to_str().unwrap(),
                &scratch.path("s1.jsonl"),
                SessionModel {
                    provider: TEST_PROVIDER,
                    model: TEST_MODEL,
                    thinking: None,
                },
                &scratch.dir,
            )
            .expect("spawn attempt");
        assert_eq!(report.outcome, StartupOutcome::Crashed);
        assert_eq!(report.status, RuntimeStatus::Crashed);
        assert_eq!(
            attempts_count(&attempts),
            STARTUP_MAX_ATTEMPTS,
            "a crash before ready is retried exactly once"
        );
        assert!(
            !manager.contains("s1"),
            "a crashed startup leaves no session"
        );

        let events = collected.wait_for("crashed status", |events| {
            statuses(events).contains(&RuntimeStatus::Crashed)
        });
        assert!(
            statuses(&events).contains(&RuntimeStatus::Spawning),
            "the leading Spawning transition is reported: {events:#?}"
        );
        // The startup failure is not a post-ready exit, so no process_exit is
        // invented for it.
        assert!(
            !events
                .iter()
                .any(|(_, event)| matches!(event, AgentEvent::ProcessExit { .. })),
            "startup failure must not fake a running session's exit: {events:#?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn startup_timeout_is_never_retried() {
        let scratch = Scratch::new("timeout");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI_SILENT);
        let collected = Arc::new(Collected::default());
        let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());

        let started = Instant::now();
        let report = manager
            .spawn(
                "s1",
                script.to_str().unwrap(),
                &scratch.path("s1.jsonl"),
                SessionModel {
                    provider: TEST_PROVIDER,
                    model: TEST_MODEL,
                    thinking: None,
                },
                &scratch.dir,
            )
            .expect("spawn attempt");
        assert_eq!(report.outcome, StartupOutcome::Timeout);
        assert_eq!(report.status, RuntimeStatus::Crashed);
        assert_eq!(
            attempts_count(&attempts),
            1,
            "a timeout is never retried: respawning would burn another full deadline"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the injected deadline must bound the wait, took {:?}",
            started.elapsed()
        );
        assert_eq!(manager.status("s1"), None);
    }

    #[cfg(unix)]
    #[test]
    fn spawn_is_one_process_per_session() {
        let scratch = Scratch::new("duplicate");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI);
        let collected = Arc::new(Collected::default());
        let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());

        manager
            .spawn(
                "s1",
                script.to_str().unwrap(),
                &scratch.path("s1.jsonl"),
                SessionModel {
                    provider: TEST_PROVIDER,
                    model: TEST_MODEL,
                    thinking: None,
                },
                &scratch.dir,
            )
            .expect("first spawn");
        let second = manager.spawn(
            "s1",
            script.to_str().unwrap(),
            &scratch.path("s1.jsonl"),
            SessionModel {
                provider: TEST_PROVIDER,
                model: TEST_MODEL,
                thinking: None,
            },
            &scratch.dir,
        );
        assert!(
            matches!(second, Err(ProcessError::AlreadyRunning(_))),
            "S3: one process per session, got {second:?}"
        );
        // A second session gets its own process.
        manager
            .spawn(
                "s2",
                script.to_str().unwrap(),
                &scratch.path("s2.jsonl"),
                SessionModel {
                    provider: TEST_PROVIDER,
                    model: TEST_MODEL,
                    thinking: None,
                },
                &scratch.dir,
            )
            .expect("second session spawn");
        assert!(manager.contains("s1") && manager.contains("s2"));
        assert_eq!(attempts_count(&attempts), 2);

        manager.stop_all();
        assert!(!manager.contains("s1") && !manager.contains("s2"));
    }

    // Concurrency: two spawns racing while the first is still starting must
    // reserve the key atomically, so only one child is ever started.
    #[cfg(unix)]
    #[test]
    fn concurrent_spawns_for_one_key_start_a_single_child() {
        let scratch = Scratch::new("concurrent_spawn");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(
            &scratch,
            "fake-pi.sh",
            &attempts,
            &marker,
            FAKE_PI_SLOW_READY,
        );
        let collected = Arc::new(Collected::default());
        let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());
        let binary = script.to_string_lossy().to_string();
        let session_file = scratch.path("s1.jsonl");
        let cwd = scratch.dir.clone();
        let barrier = Arc::new(std::sync::Barrier::new(2));

        let results: Vec<Result<SpawnReport, ProcessError>> = std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for _ in 0..2 {
                let manager = manager.clone();
                let binary = binary.clone();
                let session_file = session_file.clone();
                let cwd = cwd.clone();
                let barrier = Arc::clone(&barrier);
                handles.push(scope.spawn(move || {
                    barrier.wait();
                    manager.spawn(
                        "s1",
                        &binary,
                        &session_file,
                        SessionModel {
                            provider: TEST_PROVIDER,
                            model: TEST_MODEL,
                            thinking: None,
                        },
                        &cwd,
                    )
                }));
            }
            handles
                .into_iter()
                .map(|handle| handle.join().expect("spawn thread panicked"))
                .collect()
        });

        assert_eq!(
            results.iter().filter(|result| result.is_ok()).count(),
            1,
            "exactly one spawn wins the key: {results:?}"
        );
        assert_eq!(
            results
                .iter()
                .filter(|result| matches!(result, Err(ProcessError::AlreadyRunning(_))))
                .count(),
            1,
            "the losing spawn is rejected, never a second child: {results:?}"
        );
        assert_eq!(
            attempts_count(&attempts),
            1,
            "only one pi child may be started for the key"
        );
        assert_eq!(
            manager.status("s1").map(|snapshot| snapshot.status),
            Some(RuntimeStatus::Ready)
        );
        assert_eq!(manager.live_ids(), vec!["s1".to_string()]);
        manager.stop_all();
    }

    // Concurrency across the retry: the reservation outlives a crashed first
    // attempt, so a spawn arriving while the retry is starting is rejected.
    #[cfg(unix)]
    #[test]
    fn concurrent_spawn_during_retry_is_rejected() {
        let scratch = Scratch::new("retry_reserved");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(
            &scratch,
            "fake-pi.sh",
            &attempts,
            &marker,
            FAKE_PI_CRASH_THEN_SLOW_READY,
        );
        let collected = Arc::new(Collected::default());
        let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());
        let binary = script.to_string_lossy().to_string();
        let session_file = scratch.path("s1.jsonl");
        let cwd = scratch.dir.clone();

        let spawner = {
            let manager = manager.clone();
            let binary = binary.clone();
            let session_file = session_file.clone();
            let cwd = cwd.clone();
            thread::spawn(move || {
                manager.spawn(
                    "s1",
                    &binary,
                    &session_file,
                    SessionModel {
                        provider: TEST_PROVIDER,
                        model: TEST_MODEL,
                        thinking: None,
                    },
                    &cwd,
                )
            })
        };

        let deadline = Instant::now() + Duration::from_secs(5);
        while attempts_count(&attempts) < 2 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            attempts_count(&attempts),
            2,
            "the crashed attempt must have reached its retry"
        );
        let duplicate = manager.spawn(
            "s1",
            &binary,
            &session_file,
            SessionModel {
                provider: TEST_PROVIDER,
                model: TEST_MODEL,
                thinking: None,
            },
            &cwd,
        );
        assert!(
            matches!(duplicate, Err(ProcessError::AlreadyRunning(_))),
            "a spawn during the retry must be rejected: {duplicate:?}"
        );

        let report = spawner
            .join()
            .expect("spawn thread panicked")
            .expect("spawn");
        assert_eq!(
            report.outcome,
            StartupOutcome::Ready,
            "stderr: {:?}",
            report.stderr_tail
        );
        assert_eq!(
            attempts_count(&attempts),
            2,
            "one initial try plus one retry"
        );
        assert_eq!(manager.live_ids(), vec!["s1".to_string()]);
        manager.stop_all();
    }

    // A Running session is still live: it must be reported by live_ids and block
    // a duplicate spawn just like Ready/Spawning.
    #[cfg(unix)]
    #[test]
    fn running_session_counts_as_live_and_blocks_duplicate_spawn() {
        let scratch = Scratch::new("running_live");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI);
        let collected = Arc::new(Collected::default());
        let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());

        let report = manager
            .spawn(
                "s1",
                script.to_str().unwrap(),
                &scratch.path("s1.jsonl"),
                SessionModel {
                    provider: TEST_PROVIDER,
                    model: TEST_MODEL,
                    thinking: None,
                },
                &scratch.dir,
            )
            .expect("spawn");
        assert_eq!(report.outcome, StartupOutcome::Ready);
        let pid = report.pid.expect("ready child has a pid");
        let response = manager
            .send("s1", "prompt", {
                let mut map = Map::new();
                map.insert("message".to_string(), json!("hi"));
                map
            })
            .expect("prompt response");
        assert!(response.success);
        assert_eq!(
            manager.status("s1").map(|snapshot| snapshot.status),
            Some(RuntimeStatus::Running)
        );
        assert_eq!(
            manager.live_ids(),
            vec!["s1".to_string()],
            "Running must count as a live session"
        );

        let duplicate = manager.spawn(
            "s1",
            script.to_str().unwrap(),
            &scratch.path("s1.jsonl"),
            SessionModel {
                provider: TEST_PROVIDER,
                model: TEST_MODEL,
                thinking: None,
            },
            &scratch.dir,
        );
        assert!(
            matches!(duplicate, Err(ProcessError::AlreadyRunning(_))),
            "a Running session must not be replaced by a competing spawn: {duplicate:?}"
        );
        assert_eq!(
            manager.status("s1"),
            Some(SessionSnapshot {
                status: RuntimeStatus::Running,
                pid,
                error: None,
            }),
            "the live Running process stays registered untouched"
        );
        assert_eq!(attempts_count(&attempts), 1);
        manager.stop_all();
    }

    // A late Ready must never resurrect a terminal status published by the exit
    // watcher or by a stop.
    #[test]
    fn terminal_status_is_not_resurrected_by_late_ready() {
        let collected = Arc::new(Collected::default());
        let sink = collected.sink();
        for terminal in [RuntimeStatus::Crashed, RuntimeStatus::Stopped] {
            let status = Mutex::new(RuntimeStatus::Ready);
            let error = (terminal == RuntimeStatus::Crashed).then(|| "boom".to_string());
            set_status(&sink, "s1", &status, terminal, error);
            let final_status = set_status(&sink, "s1", &status, RuntimeStatus::Ready, None);
            assert_eq!(
                final_status, terminal,
                "a late Ready must not overwrite {terminal:?}"
            );
            assert_eq!(*lock(&status), terminal);
        }
        let seen = statuses(&collected.snapshot());
        assert!(
            !seen.contains(&RuntimeStatus::Ready),
            "no Ready event may follow a terminal one: {seen:?}"
        );
    }

    // A sink callback that synchronously stops its own in-flight spawn must not
    // wait for the spawn owner thread (itself) or panic: it flags cancellation
    // and the owner cleans up as soon as the callback returns.
    #[cfg(unix)]
    #[test]
    fn reentrant_stop_from_spawn_sink_cancels_without_deadlock() {
        let scratch = Scratch::new("reentrant_stop");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI);
        let manager_slot: Arc<StdMutex<Option<ProcessManager>>> = Arc::new(StdMutex::new(None));
        let stop_ok = Arc::new(StdMutex::new(None));
        let reentered = Arc::new(AtomicBool::new(false));
        let sink: EventSink = {
            let manager_slot = Arc::clone(&manager_slot);
            let stop_ok = Arc::clone(&stop_ok);
            let reentered = Arc::clone(&reentered);
            Arc::new(move |key: &str, event: &AgentEvent| {
                if matches!(
                    event,
                    AgentEvent::ProcessStatus {
                        status: RuntimeStatus::Spawning,
                        ..
                    }
                ) && !reentered.swap(true, Ordering::SeqCst)
                {
                    let manager = manager_slot
                        .lock()
                        .unwrap()
                        .clone()
                        .expect("manager installed before spawn");
                    let ok = manager.stop_and_wait(key).is_ok();
                    *stop_ok.lock().unwrap() = Some(ok);
                }
            })
        };
        let manager = ProcessManager::with_timeouts(sink, test_timeouts());
        *manager_slot.lock().unwrap() = Some(manager.clone());
        let binary = script.to_string_lossy().to_string();
        let session_file = scratch.path("s1.jsonl");
        let cwd = scratch.dir.clone();
        let (done_tx, done_rx) = mpsc::channel();
        let spawner = {
            let manager = manager.clone();
            thread::spawn(move || {
                let report = manager.spawn(
                    "s1",
                    &binary,
                    &session_file,
                    SessionModel {
                        provider: TEST_PROVIDER,
                        model: TEST_MODEL,
                        thinking: None,
                    },
                    &cwd,
                );
                let _ = done_tx.send(report);
            })
        };

        let report = done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("reentrant stop must not deadlock the spawn owner")
            .expect("spawn");
        assert_eq!(report.outcome, StartupOutcome::Aborted);
        assert_eq!(report.status, RuntimeStatus::Stopped);
        assert_eq!(
            *stop_ok.lock().unwrap(),
            Some(true),
            "owner-thread cancellation is accepted without waiting"
        );
        assert_eq!(attempts_count(&attempts), 0, "no child may be started");
        assert!(!manager.contains("s1"));
        spawner.join().expect("spawn thread panicked");
        manager.stop_all();
    }

    // A stop for a pending start whose owner is blocked must time out bounded
    // and return an error instead of claiming success or hanging.
    #[cfg(unix)]
    #[test]
    fn stop_of_stuck_pending_spawn_is_bounded_and_not_success() {
        let scratch = Scratch::new("pending_timeout");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI);
        let entered = Arc::new(AtomicBool::new(false));
        let gate = Arc::new((StdMutex::new(false), Condvar::new()));
        let sink: EventSink = {
            let entered = Arc::clone(&entered);
            let gate = Arc::clone(&gate);
            Arc::new(move |_, event: &AgentEvent| {
                if matches!(
                    event,
                    AgentEvent::ProcessStatus {
                        status: RuntimeStatus::Spawning,
                        ..
                    }
                ) && !entered.swap(true, Ordering::SeqCst)
                {
                    let (released, cv) = &*gate;
                    let mut guard = released.lock().unwrap();
                    while !*guard {
                        guard = cv.wait(guard).unwrap();
                    }
                }
            })
        };
        let timeouts = Timeouts {
            stop_grace: Duration::from_millis(40),
            kill_grace: Duration::from_millis(40),
            ..test_timeouts()
        };
        let manager = ProcessManager::with_timeouts(sink, timeouts);
        let binary = script.to_string_lossy().to_string();
        let session_file = scratch.path("s1.jsonl");
        let cwd = scratch.dir.clone();
        let spawner = {
            let manager = manager.clone();
            thread::spawn(move || {
                manager.spawn(
                    "s1",
                    &binary,
                    &session_file,
                    SessionModel {
                        provider: TEST_PROVIDER,
                        model: TEST_MODEL,
                        thinking: None,
                    },
                    &cwd,
                )
            })
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while !entered.load(Ordering::SeqCst) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            entered.load(Ordering::SeqCst),
            "spawn never reached its sink"
        );

        let (stop_tx, stop_rx) = mpsc::channel();
        let stopper = {
            let manager = manager.clone();
            thread::spawn(move || {
                let _ = stop_tx.send(manager.stop_and_wait("s1"));
            })
        };
        let stopped = stop_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("stop must return within its bound");
        {
            let (released, cv) = &*gate;
            *released.lock().unwrap() = true;
            cv.notify_all();
        }
        assert!(
            matches!(stopped, Err(ProcessError::StopTimeout(_))),
            "a timed-out pending stop must not report success: {stopped:?}"
        );
        let report = spawner
            .join()
            .expect("spawn thread panicked")
            .expect("spawn");
        assert_eq!(report.outcome, StartupOutcome::Aborted);
        assert_eq!(attempts_count(&attempts), 0);
        stopper.join().expect("stop thread panicked");
        assert!(!manager.contains("s1"));
    }

    // Stop during the startup wait cancels the pending spawn, kills its child and
    // returns only after the reservation is gone; the spawn reports Aborted.
    #[cfg(unix)]
    #[test]
    fn stop_during_pending_spawn_cancels_it_and_leaves_no_child() {
        let scratch = Scratch::new("stop_pending");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(
            &scratch,
            "fake-pi.sh",
            &attempts,
            &marker,
            FAKE_PI_SLOW_START,
        );
        let collected = Arc::new(Collected::default());
        let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());
        let binary = script.to_string_lossy().to_string();
        let session_file = scratch.path("s1.jsonl");
        let cwd = scratch.dir.clone();

        let spawner = {
            let manager = manager.clone();
            thread::spawn(move || {
                manager.spawn(
                    "s1",
                    &binary,
                    &session_file,
                    SessionModel {
                        provider: TEST_PROVIDER,
                        model: TEST_MODEL,
                        thinking: None,
                    },
                    &cwd,
                )
            })
        };

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let snapshot = manager.status("s1");
            if matches!(&snapshot, Some(snapshot) if snapshot.status == RuntimeStatus::Spawning && snapshot.pid > 0)
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the pending child never became visible: {snapshot:?}"
            );
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            manager.live_ids(),
            vec!["s1".to_string()],
            "a pending start is live until cancelled"
        );

        let started = Instant::now();
        manager.stop_and_wait("s1").expect("stop pending");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "stopping a pending startup must not wait out the whole ready deadline: {:?}",
            started.elapsed()
        );
        let report = spawner
            .join()
            .expect("spawn thread panicked")
            .expect("spawn");
        assert_eq!(report.outcome, StartupOutcome::Aborted);
        assert_eq!(report.status, RuntimeStatus::Stopped);
        assert!(!statuses(&collected.snapshot()).contains(&RuntimeStatus::Crashed));
        assert_eq!(attempts_count(&attempts), 1, "no retry after cancellation");
        assert!(!manager.contains("s1"), "the reservation must be gone");
        assert!(manager.status("s1").is_none());
        assert!(manager.live_ids().is_empty());
        let deadline = Instant::now() + Duration::from_secs(5);
        while !marker.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            std::fs::read_to_string(&marker)
                .unwrap_or_default()
                .contains("exited"),
            "the cancelled child must be reaped"
        );
    }

    // Shutdown uses the same pending coordination: stop_all cancels a start that
    // has not registered yet instead of leaving it to become ready afterwards.
    #[cfg(unix)]
    #[test]
    fn stop_all_during_pending_spawn_cancels_it() {
        let scratch = Scratch::new("stop_all_pending");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(
            &scratch,
            "fake-pi.sh",
            &attempts,
            &marker,
            FAKE_PI_SLOW_START,
        );
        let collected = Arc::new(Collected::default());
        let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());
        let binary = script.to_string_lossy().to_string();
        let session_file = scratch.path("s1.jsonl");
        let cwd = scratch.dir.clone();

        let spawner = {
            let manager = manager.clone();
            thread::spawn(move || {
                manager.spawn(
                    "s1",
                    &binary,
                    &session_file,
                    SessionModel {
                        provider: TEST_PROVIDER,
                        model: TEST_MODEL,
                        thinking: None,
                    },
                    &cwd,
                )
            })
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while attempts_count(&attempts) == 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(attempts_count(&attempts), 1);

        manager.stop_all();
        let report = spawner
            .join()
            .expect("spawn thread panicked")
            .expect("spawn");
        assert_eq!(report.outcome, StartupOutcome::Aborted);
        assert!(manager.status("s1").is_none());
        assert!(manager.live_ids().is_empty());
        assert_eq!(attempts_count(&attempts), 1);
    }

    // Stop during the retry cancels the second attempt too and never starts a
    // third one.
    #[cfg(unix)]
    #[test]
    fn stop_during_retry_cancels_the_pending_spawn() {
        let scratch = Scratch::new("stop_retry");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(
            &scratch,
            "fake-pi.sh",
            &attempts,
            &marker,
            FAKE_PI_CRASH_THEN_WAIT,
        );
        let collected = Arc::new(Collected::default());
        let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());
        let binary = script.to_string_lossy().to_string();
        let session_file = scratch.path("s1.jsonl");
        let cwd = scratch.dir.clone();

        let spawner = {
            let manager = manager.clone();
            thread::spawn(move || {
                manager.spawn(
                    "s1",
                    &binary,
                    &session_file,
                    SessionModel {
                        provider: TEST_PROVIDER,
                        model: TEST_MODEL,
                        thinking: None,
                    },
                    &cwd,
                )
            })
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while attempts_count(&attempts) < 2 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(attempts_count(&attempts), 2, "retry must have started");

        manager.stop_and_wait("s1").expect("stop retry");
        let report = spawner
            .join()
            .expect("spawn thread panicked")
            .expect("spawn");
        assert_eq!(report.outcome, StartupOutcome::Aborted);
        assert_eq!(
            attempts_count(&attempts),
            2,
            "no third attempt after cancellation"
        );
        assert!(manager.status("s1").is_none());
        assert!(manager.live_ids().is_empty());
    }

    // Handles are cheap to clone so a Tauri command can move one onto a worker
    // thread instead of blocking the IPC thread on a spawn. Every handle shares
    // the one registry, and only the last one owns the children (S1): dropping a
    // clone must never kill a live pi.
    #[cfg(unix)]
    #[test]
    fn cloning_the_manager_shares_the_registry_and_never_stops_the_children() {
        let scratch = Scratch::new("clone");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI);
        let collected = Arc::new(Collected::default());
        let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());

        let report = manager
            .spawn(
                "s1",
                script.to_str().unwrap(),
                &scratch.path("s1.jsonl"),
                SessionModel {
                    provider: TEST_PROVIDER,
                    model: TEST_MODEL,
                    thinking: None,
                },
                &scratch.dir,
            )
            .expect("spawn");
        assert_eq!(
            report.outcome,
            StartupOutcome::Ready,
            "stderr: {:?}",
            report.stderr_tail
        );
        let pid = report.pid.expect("a ready child has a pid");

        let worker = manager.clone();
        assert_eq!(
            worker.live_ids(),
            vec!["s1".to_string()],
            "a clone addresses the same registry, not a second one"
        );
        assert_eq!(
            worker.status("s1"),
            manager.status("s1"),
            "both handles report the same live child"
        );

        drop(worker);
        assert_eq!(
            manager.status("s1").map(|snapshot| snapshot.pid),
            Some(pid),
            "dropping a clone must not stop the child it did not start"
        );
        assert_eq!(
            manager.status("s1").map(|snapshot| snapshot.status),
            Some(RuntimeStatus::Ready),
            "the registry entry survives the clone's drop"
        );

        manager.stop_and_wait("s1").expect("stop");
        assert!(manager.live_ids().is_empty());
    }

    // S5: the live-id list is read from the registry, so it reflects a spawned
    // session without spawning anything and drops the id once the child is
    // stopped. The ids must never be empty for a live child (the list paints
    // the per-session state in the UI).
    #[cfg(unix)]
    #[test]
    fn live_ids_lists_a_spawned_session_and_drops_it_after_stop() {
        let scratch = Scratch::new("live_ids");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI);
        let collected = Arc::new(Collected::default());
        let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());
        assert_eq!(
            manager.live_ids(),
            Vec::<String>::new(),
            "nothing spawned yet"
        );

        manager
            .spawn(
                "s1",
                script.to_str().unwrap(),
                &scratch.path("s1.jsonl"),
                SessionModel {
                    provider: TEST_PROVIDER,
                    model: TEST_MODEL,
                    thinking: None,
                },
                &scratch.dir,
            )
            .expect("first spawn");
        manager
            .spawn(
                "s2",
                script.to_str().unwrap(),
                &scratch.path("s2.jsonl"),
                SessionModel {
                    provider: TEST_PROVIDER,
                    model: TEST_MODEL,
                    thinking: None,
                },
                &scratch.dir,
            )
            .expect("second spawn");
        assert_eq!(
            manager.live_ids(),
            vec!["s1".to_string(), "s2".to_string()],
            "live ids come from the registry and are stable"
        );
        assert_eq!(
            attempts_count(&attempts),
            2,
            "reading live ids never spawns"
        );

        manager.stop_and_wait("s1").expect("stop s1");
        assert_eq!(manager.live_ids(), vec!["s2".to_string()]);
        manager.stop_all();
        assert!(
            manager.live_ids().is_empty(),
            "a stopped session is not live"
        );
    }

    // ── the master gate (S3, S8 of `agent-profiles.md`) ──────────────────────

    /// Writes the profile store the spawn reads: the master switch plus one
    /// profile. Only those two booleans decide the `-e` list and the prompt
    /// section, so only those two are written here.
    #[cfg(unix)]
    fn write_agents_json(dir: &Path, enabled: bool, profile_enabled: bool) {
        let body = serde_json::json!({
            "enabled": enabled,
            "profiles": [{
                "name": "explorer",
                "description": "where it is",
                "tools": ["read"],
                "instructions": "Find things.",
                "enabled": profile_enabled,
            }],
        });
        std::fs::write(dir.join("agents.json"), body.to_string()).expect("write agents.json");
    }

    /// The `--append-system-prompt` value the child received, rebuilt from the
    /// argv the fake engine logged (one argument per line, so the prompt is every
    /// line from the flag on). `None` when the flag never reached the child.
    #[cfg(unix)]
    fn spawned_prompt(args: &[String]) -> Option<String> {
        let at = args
            .iter()
            .position(|arg| arg == "--append-system-prompt")?;
        Some(args.get(at + 1..)?.join("\n"))
    }

    // S8: with the master switch off the spawn is exactly today's — no helper
    // extension in `-e` and no routing table in the prompt. Asserted on the
    // child's own argv, not on the builder.
    #[cfg(unix)]
    #[test]
    fn the_master_switch_off_spawns_without_any_delegation() {
        let scratch = Scratch::new("agents_off");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI);
        let collected = Arc::new(Collected::default());
        let helpers = scratch.path("nabla-subagents.ts");
        write_agents_json(&scratch.dir, false, true);
        let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts())
            .with_subagents_extension(helpers.clone())
            .with_data_dir(scratch.dir.clone());

        let report = manager
            .spawn(
                "s1",
                script.to_str().unwrap(),
                &scratch.path("s1.jsonl"),
                SessionModel {
                    provider: TEST_PROVIDER,
                    model: TEST_MODEL,
                    thinking: None,
                },
                &scratch.dir,
            )
            .expect("spawn");
        assert_eq!(
            report.outcome,
            StartupOutcome::Ready,
            "stderr: {:?}",
            report.stderr_tail
        );

        let args = recorded_args(&scratch, "fake-pi.sh");
        let helper_arg = helpers.to_string_lossy().to_string();
        assert!(
            !args.contains(&helper_arg),
            "S3/S8: the master switch off must not load the helpers: {args:?}"
        );
        let prompt = spawned_prompt(&args).expect("--append-system-prompt still reaches pi");
        assert!(
            !prompt.contains("## Delegating"),
            "S7/S8: no routing table without the master switch: {prompt}"
        );
        manager.stop_all();
    }

    // S3/S7: switched on with one enabled profile, the helpers are loaded and the
    // routing table joins the prompt — the other half of the same decision.
    #[cfg(unix)]
    #[test]
    fn the_master_switch_on_loads_the_helpers_and_the_routing_table() {
        let scratch = Scratch::new("agents_on");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI);
        let collected = Arc::new(Collected::default());
        let helpers = scratch.path("nabla-subagents.ts");
        write_agents_json(&scratch.dir, true, true);
        let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts())
            .with_subagents_extension(helpers.clone())
            .with_data_dir(scratch.dir.clone());

        let report = manager
            .spawn(
                "s1",
                script.to_str().unwrap(),
                &scratch.path("s1.jsonl"),
                SessionModel {
                    provider: TEST_PROVIDER,
                    model: TEST_MODEL,
                    thinking: None,
                },
                &scratch.dir,
            )
            .expect("spawn");
        assert_eq!(
            report.outcome,
            StartupOutcome::Ready,
            "stderr: {:?}",
            report.stderr_tail
        );

        let args = recorded_args(&scratch, "fake-pi.sh");
        let helper_arg = helpers.to_string_lossy().to_string();
        let at = args
            .iter()
            .position(|arg| *arg == helper_arg)
            .unwrap_or_else(|| panic!("S3: an enabled profile loads the helpers: {args:?}"));
        assert_eq!(args.get(at - 1).map(String::as_str), Some("-e"));
        let prompt = spawned_prompt(&args).expect("--append-system-prompt still reaches pi");
        assert!(
            prompt.contains("## Delegating"),
            "S7: the routing table only exists when the master switch is on: {prompt}"
        );
        manager.stop_all();
    }

    // S3: switched on with no enabled profile there is nothing to offer, so the
    // helpers stay out of the spawn and the prompt stays today's: a tool the
    // model cannot use is worse than no tool at all.
    #[cfg(unix)]
    #[test]
    fn the_master_switch_on_without_enabled_profiles_spawns_without_delegation() {
        let scratch = Scratch::new("agents_no_profiles");
        let attempts = scratch.path("attempts");
        let marker = scratch.path("marker");
        let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI);
        let collected = Arc::new(Collected::default());
        let helpers = scratch.path("nabla-subagents.ts");
        write_agents_json(&scratch.dir, true, false);
        let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts())
            .with_subagents_extension(helpers.clone())
            .with_data_dir(scratch.dir.clone());

        let report = manager
            .spawn(
                "s1",
                script.to_str().unwrap(),
                &scratch.path("s1.jsonl"),
                SessionModel {
                    provider: TEST_PROVIDER,
                    model: TEST_MODEL,
                    thinking: None,
                },
                &scratch.dir,
            )
            .expect("spawn");
        assert_eq!(
            report.outcome,
            StartupOutcome::Ready,
            "stderr: {:?}",
            report.stderr_tail
        );

        let args = recorded_args(&scratch, "fake-pi.sh");
        assert!(
            !args.contains(&helpers.to_string_lossy().to_string()),
            "S3: nothing to offer means no helpers: {args:?}"
        );
        let prompt = spawned_prompt(&args).expect("--append-system-prompt still reaches pi");
        assert!(!prompt.contains("## Delegating"), "{prompt}");
        manager.stop_all();
    }

    // ── the resume note for an interrupted session ───────────────────────────
    //
    // A hard app kill (or a stop whose grace expires mid-call) leaves a
    // `toolCall` in the session file with no `toolResult`. Reopened, the model
    // reads that as work still in flight and invents its progress: it hallucinated
    // a subagent "finishing the last checks", nudged it with four `bash` calls and
    // finally asked the human to open a browser. The note below is the only place
    // that can say the truth at spawn time; nothing is written to the file.

    /// One pi session file line: the entry envelope plus the message it carries,
    /// in the shape pi persists (upstream `docs/session-format.md`).
    fn message_line(message: serde_json::Value) -> String {
        json!({
            "type": "message",
            "id": "e1",
            "parentId": null,
            "timestamp": "2026-01-01T00:00:00.000Z",
            "message": message,
        })
        .to_string()
    }

    /// An assistant message that asked for `name` under `id`: pi's own content
    /// block shape (`type: "toolCall"`, `id`, `name`).
    fn tool_call_line(id: &str, name: &str) -> String {
        message_line(json!({
            "role": "assistant",
            "content": [{"type": "toolCall", "id": id, "name": name, "arguments": {}}],
            "stopReason": "toolUse",
        }))
    }

    /// The message pi persists when a call comes back.
    fn tool_result_line(id: &str, name: &str) -> String {
        message_line(json!({
            "role": "toolResult",
            "toolCallId": id,
            "toolName": name,
            "content": [{"type": "text", "text": "ok"}],
            "isError": false,
        }))
    }

    fn write_session(scratch: &Scratch, name: &str, lines: &[String]) -> PathBuf {
        let path = scratch.path(name);
        let body: String = lines.iter().map(|line| format!("{line}\n")).collect();
        std::fs::write(&path, body).expect("write session file");
        path
    }

    /// The prompt one spawn would hand pi for `session_file`.
    fn prompt_for(session_file: &Path, data_dir: Option<&Path>) -> String {
        let args = spawn_args(
            session_file,
            SessionModel {
                provider: TEST_PROVIDER,
                model: TEST_MODEL,
                thinking: None,
            },
            SpawnLayout {
                data_dir,
                ..SpawnLayout::default()
            },
        );
        args.last()
            .cloned()
            .expect("the prompt is the last argument")
    }

    // The incident this note exists for: `run_agent` was in flight when the app
    // died, so its result is gone and the child is gone with it.
    #[test]
    fn a_dangling_run_agent_call_adds_a_resume_note_to_the_prompt() {
        let scratch = Scratch::new("resume_note_run_agent");
        let path = write_session(
            &scratch,
            "s.jsonl",
            &[tool_call_line("call-1", "run_agent")],
        );
        let prompt = prompt_for(&path, Some(&scratch.dir));
        // Appended, never a replacement: the identity stays whole.
        assert!(
            prompt.starts_with(&compose_system_prompt(false)),
            "the note only appends to the identity: {prompt}"
        );
        let flat = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
        // The four facts the model needs to stop inventing progress.
        assert!(flat.contains("reopened"), "it was reopened: {flat}");
        assert!(flat.contains("`run_agent`"), "the tool is named: {flat}");
        assert!(
            flat.contains("never returned"),
            "the result was lost: {flat}"
        );
        assert!(
            flat.contains("no tool and no subagent is alive now"),
            "nothing is still running: {flat}"
        );
        assert!(
            flat.contains("ask the human before redoing it"),
            "a rerun needs the human: {flat}"
        );
        // A `run_agent` that never returned also points at the children's files,
        // which is the only record of what a child actually did.
        let transcripts = scratch.dir.join("sessions").join("subagents");
        assert!(
            flat.contains(&transcripts.display().to_string()),
            "the subagent transcripts directory is named: {flat}"
        );
        // The note only ever appends, on one blank line, and it is not wrapped by
        // continuation artefacts: what the model reads is a clean paragraph.
        let note = prompt
            .strip_prefix(&compose_system_prompt(false))
            .expect("the note follows the identity");
        assert!(
            note.starts_with("\n\n## "),
            "one blank line, then a heading: {note:?}"
        );
        assert!(
            !note.contains("  "),
            "no double space from wrapping: {note:?}"
        );
    }

    // S8-style regression: nothing was interrupted, so the spawn is today's —
    // the same prompt bytes and the same argv.
    #[test]
    fn a_clean_session_file_produces_todays_prompt_byte_for_byte() {
        let scratch = Scratch::new("resume_note_clean");
        let identity = compose_system_prompt(false);
        let clean = write_session(
            &scratch,
            "clean.jsonl",
            &[
                tool_call_line("call-1", "read"),
                tool_result_line("call-1", "read"),
            ],
        );
        assert_eq!(prompt_for(&clean, Some(&scratch.dir)), identity);
        // A session pi has not written yet (a NEW session) is today's too.
        let fresh = scratch.path("fresh.jsonl");
        assert!(!fresh.exists());
        assert_eq!(prompt_for(&fresh, Some(&scratch.dir)), identity);
        // And the argv, not just the prompt: the note adds no flag.
        let model = SessionModel {
            provider: TEST_PROVIDER,
            model: TEST_MODEL,
            thinking: None,
        };
        let clean_args = spawn_args(&clean, model, SpawnLayout::default());
        let fresh_args = spawn_args(&fresh, model, SpawnLayout::default());
        assert_eq!(clean_args.last(), Some(&identity));
        assert_eq!(fresh_args.last(), Some(&identity));
        // Only the `--session` path differs, as it must (index 3 holds it).
        let without_session_path = |mut args: Vec<String>| {
            args.remove(3);
            args
        };
        assert_eq!(
            without_session_path(clean_args),
            without_session_path(fresh_args),
        );
    }

    // A result that appears later in the file answers its call: old history is
    // only "poison" when no result ever followed.
    #[test]
    fn a_tool_call_answered_later_is_not_dangling() {
        let scratch = Scratch::new("resume_note_later");
        let path = write_session(
            &scratch,
            "later.jsonl",
            &[
                tool_call_line("call-1", "bash"),
                message_line(json!({"role": "user", "content": "keep going"})),
                tool_result_line("call-1", "bash"),
            ],
        );
        assert_eq!(
            prompt_for(&path, Some(&scratch.dir)),
            compose_system_prompt(false)
        );
    }

    // Several calls can be in flight when the app dies, and a call from any
    // earlier turn that never came back counts too.
    #[test]
    fn every_dangling_tool_call_is_named_in_the_resume_note() {
        let scratch = Scratch::new("resume_note_many");
        let path = write_session(
            &scratch,
            "many.jsonl",
            &[
                tool_call_line("call-0", "read"),
                tool_result_line("call-0", "read"),
                tool_call_line("call-1", "run_agent"),
                tool_call_line("call-2", "bash"),
                tool_call_line("call-3", "bash"),
            ],
        );
        let prompt = prompt_for(&path, Some(&scratch.dir));
        let flat = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
        for name in ["run_agent", "bash"] {
            assert!(
                flat.contains(&format!("`{name}`")),
                "`{name}` is named: {flat}"
            );
        }
        // Deduplicated with a count, and the answered `read` is not reported.
        assert!(
            flat.contains("`bash` (2 calls)"),
            "counted once per tool: {flat}"
        );
        assert!(
            flat.contains("`run_agent` (1 call)"),
            "singular when one: {flat}"
        );
        assert!(
            !flat.contains("`read`"),
            "an answered call is not reported: {flat}"
        );
    }

    // The real world: a hard kill can tear the last line, and a hand-edited file
    // can hold anything. Neither may stop the session from opening.
    #[test]
    fn malformed_session_lines_are_skipped_not_fatal() {
        let scratch = Scratch::new("resume_note_malformed");
        let path = write_session(
            &scratch,
            "malformed.jsonl",
            &[
                "not json at all".to_string(),
                "{\"type\":\"message\",\"message\":{\"role\":\"assis".to_string(),
                String::new(),
                tool_call_line("call-1", "bash"),
                "[]".to_string(),
                "{\"type\":\"message\",\"message\":42}".to_string(),
            ],
        );
        let prompt = prompt_for(&path, Some(&scratch.dir));
        assert!(
            prompt.contains("`bash`"),
            "the readable call is reported: {prompt}"
        );
        // A file of nothing but garbage composes today's prompt, unchanged.
        let garbage = write_session(
            &scratch,
            "garbage.jsonl",
            &["}{".to_string(), "null".to_string()],
        );
        assert_eq!(prompt_for(&garbage, None), compose_system_prompt(false));
    }
}
