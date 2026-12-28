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

mod extensions;
mod launch;
mod lifecycle;
mod platform;
mod prompt;
mod signals;
mod startup;
mod transport;

#[cfg(test)]
mod tests;

/// Filename shared by the embedded profiles and the extension that loads them.
pub const AGENT_DEFAULTS_FILE: &str = "agent-profile-defaults.json";
pub use extensions::{
    materialize_ask_extension, materialize_compaction_extension, materialize_permissions_extension,
    materialize_subagents_extension, materialize_tool_image_context_extension,
};
pub use launch::SessionModel;
pub(crate) use launch::forwarded_env;
#[cfg(windows)]
pub(crate) use platform::CREATE_NO_WINDOW;
pub(crate) use platform::{signal_kill, signal_terminate};
pub(crate) use prompt::compose_system_prompt;

use crate::rpc::{AgentEvent, FrameCodec, RuntimeStatus};
use signals::{ExitSignal, TurnSettled};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;
use transport::{PendingRequests, StdinMsg};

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

/// Settles the startup attempt that is waiting for readiness.
enum StartupSignal {
    /// The readiness probe's correlated answer arrived.
    Ready,
    /// The child exited before becoming ready: a startup crash.
    Exited,
    /// A stop/shutdown cancelled a spawn that had not registered yet.
    Aborted,
}

/// Locks without panicking: a poisoned lock in a background thread must not turn
/// into a dead session the host cannot supervise.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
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
    /// Optional compaction-summary model hook. It reads the host's projection on
    /// every compaction, so setting changes reach live children.
    compaction_extension: Option<PathBuf>,
    /// The permission gate (`permission-modes.md`, M2). `None` when it could not
    /// be materialized: sessions start the same, and their tools run UNGATED —
    /// that is the failure mode this field makes visible to the caller (see
    /// `lib.rs`, which reports it once at boot).
    permissions_extension: Option<PathBuf>,
    task_access: Option<crate::tasks::access::TaskAccess>,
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

    /// One launch can observe raw lifecycle events without changing the sink
    /// of any existing child. The shared registry still owns stop and exit.
    pub(crate) fn for_task(
        &self,
        observe: EventSink,
        draft: &crate::tasks::model::Draft,
    ) -> Result<Self, String> {
        let mut handle = self.clone();
        let show_chat = draft.can_attach();
        // Permission confirmations come from the gate, not from ask_* tools.
        if draft.mode == crate::tasks::model::Mode::Autonomous {
            handle.ask_extension = None;
        }
        handle.task_access = draft.access.clone();
        if let Some(access) = &draft.access {
            access.validate()?;
            let dir = self.data_dir.as_deref().ok_or("Task policy directory unavailable")?;
            handle.permissions_extension = Some(extensions::task_permissions(dir)
                .map_err(|e| format!("Task permission hook unavailable: {e}"))?);
        } else {
            handle.permissions_extension = None;
            handle.data_dir = None;
        }
        let bridge = self.sink.clone();
        handle.sink = Arc::new(move |key, event| {
            observe(key, event);
            if show_chat {
                bridge(key, event);
            }
        });
        Ok(handle)
    }

    pub fn with_timeouts(sink: EventSink, timeouts: Timeouts) -> ProcessManager {
        ProcessManager {
            sink,
            timeouts,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            ask_extension: None,
            tool_image_context_extension: None,
            compaction_extension: None,
            permissions_extension: None,
            task_access: None,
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

    /// Loads the optional compaction-summary model hook into every child.
    pub fn with_compaction_extension(mut self, path: PathBuf) -> ProcessManager {
        self.compaction_extension = Some(path);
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
    mcp_origin: String,
    activity: AtomicU64,
    pid: u32,
    stdin: mpsc::Sender<StdinMsg>,
    codec: Mutex<FrameCodec>,
    pending: Arc<PendingRequests>,
    status: Arc<Mutex<RuntimeStatus>>,
    stopping: Arc<AtomicBool>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    exit: Arc<ExitSignal>,
    /// Settlement latch of the current run: what `abort_and_wait` waits on
    /// instead of killing the child (S2 of `turn-continuity.md`).
    settled: Arc<TurnSettled>,
}
