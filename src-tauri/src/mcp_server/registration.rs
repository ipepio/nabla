use super::{Endpoint, SERVER_NAME};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

// ── the registration pi reads (S4 of `webview-control.md`) ─────────────────

/// The `pi mcp add` draft that puts this run's endpoint in front of every session
/// pi spawns (T3, S4).
///
/// Three decisions live here and nowhere else:
///
/// - **global scope**: the project scope writes `.pi/mcp.json` inside the human's
///   repository, and this entry belongs to the app, not to the project;
/// - **http, url of this run**: the port is ephemeral, so the entry is rewritten
///   on every start and removed on exit;
/// - **the token in a header** (S6): the url carries no secret, so a leaked
///   `mcp.json` or the output of `pi mcp list` never shows the key that opens a
///   view holding the human's cookies.
///
/// Turning this into argv is `mcp::add_args`; this function owns only what the
/// entry *is*, so it can be tested without pi or a socket.
pub fn registration_draft(endpoint: &Endpoint) -> crate::mcp::McpAddDraft {
    crate::mcp::McpAddDraft {
        name: SERVER_NAME.to_string(),
        scope: crate::mcp::McpScope::Global,
        transport: crate::mcp::McpTransport::Http,
        command: None,
        args: Vec::new(),
        env: Vec::new(),
        url: Some(endpoint.url.clone()),
        headers: vec![
            crate::mcp::McpKeyValue {
                key: "Authorization".to_string(),
                value: format!("Bearer {}", endpoint.token),
            },
            // Child-local, expanded at runtime. The numeric prefix names the
            // drawer; the per-launch suffix binds host approval to that child.
            // Never replace this template with a literal child identity.
            crate::mcp::McpKeyValue {
                key: "X-Nabla-Session".to_string(),
                value: "${NABLA_SESSION_ID}".to_string(),
            },
        ],
        // `direct`, never pi's default `codemode`: with codemode the tools are
        // only reachable from a codemode script and the model is told about
        // none of them, so `mcp__nabla-browser__navigate` does not exist and the
        // agent answers "Tool not found" while the server sits connected.
        exposure: Some("direct".to_string()),
        bearer_token_env_var: None,
    }
}

/// What the boot-time registration of this run's endpoint into pi's `mcp.json`
/// came to (S4 of `webview-control.md`).
///
/// A value, not a `Result`: "no endpoint was bound" is a state of the app, not a
/// failure, and a session start has to read all three the same way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistrationOutcome {
    /// The `nabla-browser` entry was written: a session started now has the tools.
    Registered,
    /// No endpoint was bound, so there was nothing to write.
    Skipped,
    /// The attempt failed, or never finished. The reason is kept for the one line
    /// that says what it costs.
    Failed(String),
}

impl RegistrationOutcome {
    /// The line to log when this outcome is a failure, phrased with its cost: a
    /// session started now runs without the browser tools.
    pub fn failure_notice(&self) -> Option<String> {
        match self {
            RegistrationOutcome::Failed(reason) => Some(format!(
                "nabla: the MCP registration failed ({reason}): \
                 the agent will not have the browser tools in sessions started now"
            )),
            RegistrationOutcome::Registered | RegistrationOutcome::Skipped => None,
        }
    }
}

/// How long a session start waits for the registration before starting anyway.
///
/// Bounded on purpose: the browser pane and the app work without the agent
/// tools, so a registration that never reports costs a bounded pause, never a
/// session that cannot be created. Wide enough to cover a cold Node/`pi` boot
/// right after an app update without racing `mcp.json`.
pub const REGISTRATION_WAIT: Duration = Duration::from_secs(20);

/// The reason `wait` answers when nobody completed the gate in time.
pub const REGISTRATION_TIMEOUT: &str = "the registration did not finish in time";

/// The one-shot latch that closes the window this defect came from
/// (`webview-control.md` L6, L8).
///
/// pi reads `mcp.json` **once**, when it starts, so the tools a session has are
/// decided by that single read. The registration runs on a background thread and
/// is a `remove` followed by an `add`, which is a moment with no entry at all: a
/// session spawned inside it inherits a config without `nabla-browser` and keeps
/// that config for its whole life, with no error anywhere — every call just
/// answers "tool not found". This gate is the fence around that moment. A
/// completion (success, skipped or failure) opens it for every waiter, now and
/// later.
///
/// A `Condvar`, not an async primitive: the waiters are pi spawns, and pi spawns
/// already run on worker threads. `wait` therefore never runs on an async one.
pub struct RegistrationGate {
    state: Mutex<GateState>,
    opened: Condvar,
    reported: AtomicBool,
}

#[derive(Default)]
struct GateState {
    outcome: Option<RegistrationOutcome>,
}

impl RegistrationGate {
    pub fn new() -> RegistrationGate {
        RegistrationGate {
            state: Mutex::new(GateState::default()),
            opened: Condvar::new(),
            reported: AtomicBool::new(false),
        }
    }

    /// Records the outcome and opens the gate for everyone waiting on it.
    ///
    /// Idempotent: the first completion wins. Sessions may already have read and
    /// acted on it, so a later one cannot rewrite what the app already promised.
    pub fn complete(&self, outcome: RegistrationOutcome) {
        let mut state = self.lock();
        if state.outcome.is_none() {
            state.outcome = Some(outcome);
            // Woken while the lock is still held: a waiter cannot miss this
            // notification, because it re-checks the outcome under the lock.
            self.opened.notify_all();
        }
    }

    /// The outcome, waiting for it at most `timeout`.
    ///
    /// Returns immediately when the gate is already completed, and answers
    /// `Failed(REGISTRATION_TIMEOUT)` when nobody completes it in time instead of
    /// hanging the caller forever.
    pub fn wait(&self, timeout: Duration) -> RegistrationOutcome {
        let started = Instant::now();
        let mut state = self.lock();
        loop {
            if let Some(outcome) = state.outcome.as_ref() {
                return outcome.clone();
            }
            let elapsed = started.elapsed();
            if elapsed >= timeout {
                return RegistrationOutcome::Failed(REGISTRATION_TIMEOUT.to_string());
            }
            // Spurious wake-ups loop back here, so the elapsed time is what
            // bounds the wait, never a single `wait_timeout` call.
            let (next, _) = self
                .opened
                .wait_timeout(state, timeout - elapsed)
                .unwrap_or_else(|poison| poison.into_inner());
            state = next;
        }
    }

    /// The line to log for `outcome`, at most once for this gate.
    ///
    /// Every session start asks the gate the same question, and a failure has one
    /// consequence: one line naming it, not one per session. Returns `None` for a
    /// success, and for a failure already announced.
    pub fn announce(&self, outcome: &RegistrationOutcome) -> Option<String> {
        let notice = outcome.failure_notice()?;
        if self.reported.swap(true, Ordering::SeqCst) {
            return None;
        }
        Some(notice)
    }

    fn lock(&self) -> MutexGuard<'_, GateState> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

impl Default for RegistrationGate {
    fn default() -> RegistrationGate {
        RegistrationGate::new()
    }
}
