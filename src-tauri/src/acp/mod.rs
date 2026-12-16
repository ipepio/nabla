//! ACP (Agent Client Protocol) process supervisor for Nabla with bidirectional
//! session continuity.
//!
//! - Injects Nabla's embedded HTTP MCP server (`nabla-browser`: Browser,
//!   Terminal, Document, Web Search, Memory, Session Context, Subagents) on
//!   `session/new`.
//! - Transfers prior Nabla conversation turns into the ACP agent on its first
//!   turn (`<conversation_history>`), and exposes the full transcript via the
//!   `session_context` MCP tool.
//! - Persists every ACP turn in Pi's native v3 JSONL tree format so switching
//!   back to any core Nabla model reloads the entire conversation seamlessly.
//! - Supports live `session/set_model` switching inside the same ACP session.

pub mod catalog;
pub mod protocol;
pub mod transcript;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use crate::mcp_server::Endpoint;
use crate::process::EventSink;
use crate::rpc::{AgentEvent, RuntimeStatus, StopReason, UiAnswer};
use crate::settings::{self, AcpPreferences};

const STDERR_TAIL_LINES: usize = 20;
const INIT_TIMEOUT: Duration = Duration::from_secs(60);
const HANDOFF_MAX_TURNS: usize = 16;
const HANDOFF_MAX_CHARS: usize = 24_000;

/// Builds the `<nabla_environment>` context injected on the first turn of an
/// ACP session, respecting Nabla's Subagents gate and ACP preferences.
pub(crate) fn build_acp_system_context(
    delegation_active: bool,
    orchestrate_via_nabla: bool,
    inject_mcp_tools: bool,
) -> String {
    let expose_nabla_subagents = delegation_active && inject_mcp_tools;
    let base = crate::process::compose_system_prompt(expose_nabla_subagents);
    let mut lines: Vec<&str> = base.lines().collect();

    if !expose_nabla_subagents {
        lines.retain(|line| !line.trim_start().starts_with("- **Subagents**:"));
    }

    let mut out = lines.join("\n").trim().to_string();
    out.push_str("\n\n## ACP Host Policy\n");
    out.push_str(
        "- Respect Nabla's active permission mode (`read` denies file edits and shell commands; `write` requires confirmation for commands).\n",
    );
    if !inject_mcp_tools {
        out.push_str(
            "- Nabla's built-in `nabla-browser` MCP server is disabled for ACP sessions in Settings.\n",
        );
    }
    if orchestrate_via_nabla {
        if expose_nabla_subagents {
            out.push_str(
                "- Do NOT spawn your own internal/native subagents, background agents, swarms, or workflows (`invoke_subagent`, `Agent`, `Task`, `swarm`, `run_workflow`). Keep all delegation inside Nabla by using Nabla's `subagent_list` and `subagent_run` MCP tools when delegation is genuinely needed.\n",
            );
        } else {
            out.push_str(
                "- Subagent delegation is disabled. Do NOT spawn your own internal/native subagents, background agents, swarms, or workflows (`invoke_subagent`, `Agent`, `Task`, `swarm`, `run_workflow`). Perform the task directly in this turn.\n",
            );
        }
    }
    out
}

/// Snapshot of a live ACP process, matching `ProcessManager::status`.
#[derive(Debug, Clone)]
pub struct AcpStatusSnapshot {
    pub status: RuntimeStatus,
    pub pid: u32,
    pub error: Option<String>,
}

struct PendingPermission {
    jsonrpc_id: Value,
    options: Vec<(String, String, String)>,
}

struct AcpSessionHandle {
    agent_id: String,
    model_id: Mutex<String>,
    pid: u32,
    acp_session_id: Mutex<Option<String>>,
    stdin: Mutex<Option<ChildStdin>>,
    child: Mutex<Option<Child>>,
    status: Mutex<RuntimeStatus>,
    last_error: Mutex<Option<String>>,
    stderr_tail: Mutex<VecDeque<String>>,
    next_id: AtomicU64,
    first_turn: AtomicBool,
    pending_rpc: Mutex<HashMap<u64, mpsc::Sender<Result<Value, String>>>>,
    pending_permissions: Mutex<HashMap<String, PendingPermission>>,
    assistant_buf: Mutex<String>,
    cwd: PathBuf,
    transcript_path: PathBuf,
    transcript_writer: transcript::TranscriptWriter,
    config_dir: PathBuf,
    data_dir: PathBuf,
    sink: EventSink,
    session_key: String,
    stop_requested: AtomicBool,
}

impl AcpSessionHandle {
    fn write_json(&self, value: &Value) -> Result<(), String> {
        let mut line = serde_json::to_string(value)
            .map_err(|e| format!("failed to encode ACP JSON-RPC frame: {e}"))?;
        line.push('\n');
        let mut guard = self
            .stdin
            .lock()
            .map_err(|_| "ACP stdin lock poisoned".to_string())?;
        let stdin = guard
            .as_mut()
            .ok_or_else(|| "ACP process stdin is closed".to_string())?;
        stdin
            .write_all(line.as_bytes())
            .and_then(|_| stdin.flush())
            .map_err(|e| format!("failed to write to ACP stdin: {e}"))
    }

    fn send_rpc_request(
        &self,
        id: u64,
        payload: &Value,
        timeout: Option<Duration>,
    ) -> Result<Value, String> {
        let (tx, rx) = mpsc::channel();
        {
            let mut map = self
                .pending_rpc
                .lock()
                .map_err(|_| "ACP pending_rpc lock poisoned".to_string())?;
            map.insert(id, tx);
        }
        if let Err(err) = self.write_json(payload) {
            if let Ok(mut map) = self.pending_rpc.lock() {
                map.remove(&id);
            }
            return Err(err);
        }
        match timeout {
            Some(dur) => rx.recv_timeout(dur).map_err(|_| {
                if let Ok(mut map) = self.pending_rpc.lock() {
                    map.remove(&id);
                }
                format!("ACP request {id} timed out after {}s", dur.as_secs())
            })?,
            None => rx
                .recv()
                .map_err(|_| "ACP process exited before answering request".to_string())?,
        }
    }

    fn set_status(&self, new_status: RuntimeStatus, error: Option<String>) {
        if let Ok(mut s) = self.status.lock() {
            *s = new_status;
        }
        // Always replace, including `None`: a status that no longer carries an
        // error must not keep showing the one a previous, already-solved
        // rejection left behind.
        if let Ok(mut le) = self.last_error.lock() {
            *le = error.clone();
        }
        (self.sink)(
            &self.session_key,
            &AgentEvent::ProcessStatus {
                status: new_status,
                error,
            },
        );
    }

    fn read_permission_mode(&self) -> String {
        let path = self.data_dir.join("permissions.json");
        fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|v| v.get("mode").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| "write".to_string())
    }

    fn read_acp_preferences(&self) -> AcpPreferences {
        settings::load(&self.config_dir.join("settings.json"))
            .map(|s| s.acp)
            .unwrap_or_default()
    }

    fn is_delegation_active(&self) -> bool {
        crate::agents::load(&crate::agents::config_path(&self.data_dir))
            .map(|cfg| cfg.delegation_active())
            .unwrap_or(false)
    }

    fn handle_permission_request(&self, jsonrpc_id: Value, params: &Value) {
        let req = protocol::parse_permission_request(params);
        let mode = self.read_permission_mode();
        let acp_prefs = self.read_acp_preferences();

        match protocol::decide_permission(&mode, acp_prefs.orchestrate_via_nabla, &req) {
            protocol::PermissionDecision::AutoAllow(chosen) => {
                let resp = protocol::build_permission_response(&jsonrpc_id, chosen.as_deref());
                let _ = self.write_json(&resp);
                return;
            }
            protocol::PermissionDecision::AutoDeny { option_id, reason } => {
                eprintln!("nabla: ACP denied `{}`: {reason}", req.title);
                let resp = protocol::build_permission_response(&jsonrpc_id, option_id.as_deref());
                let _ = self.write_json(&resp);
                return;
            }
            protocol::PermissionDecision::AskUser => {}
        }

        let req_id = format!("acp-perm-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let labels: Vec<String> = req
            .options
            .iter()
            .map(|(_, label, _)| label.clone())
            .collect();
        if labels.is_empty() {
            let resp = protocol::build_permission_response(&jsonrpc_id, None);
            let _ = self.write_json(&resp);
            return;
        }

        if let Ok(mut pending) = self.pending_permissions.lock() {
            pending.insert(
                req_id.clone(),
                PendingPermission {
                    jsonrpc_id,
                    options: req.options,
                },
            );
        }

        (self.sink)(
            &self.session_key,
            &AgentEvent::ExtensionUiRequest {
                id: req_id,
                method: "select".to_string(),
                title: Some(format!("Permission: {}", req.title)),
                options: Some(labels),
                message: req.raw_input,
                placeholder: None,
            },
        );
    }

    fn answer_permission(&self, request_id: &str, answer: &UiAnswer) -> Result<(), String> {
        let pending = {
            let mut map = self
                .pending_permissions
                .lock()
                .map_err(|_| "ACP permission lock poisoned".to_string())?;
            map.remove(request_id)
                .ok_or_else(|| format!("unknown ACP permission request: {request_id}"))?
        };
        let selected_option_id = match answer {
            UiAnswer::Value { value } => pending
                .options
                .iter()
                .find(|(id, label, _)| label == value || id == value)
                .map(|(id, _, _)| id.clone()),
            UiAnswer::Confirmed { confirmed: true } => {
                protocol::pick_auto_allow_option(&pending.options)
            }
            UiAnswer::Confirmed { confirmed: false } | UiAnswer::Cancelled { .. } => None,
        };
        let resp =
            protocol::build_permission_response(&pending.jsonrpc_id, selected_option_id.as_deref());
        self.write_json(&resp)
    }

    fn wait_until_session_ready(&self) -> Result<String, String> {
        for _ in 0..200 {
            if let Ok(guard) = self.acp_session_id.lock()
                && let Some(ref sid) = *guard
            {
                return Ok(sid.clone());
            }
            let st = self
                .status
                .lock()
                .map(|s| *s)
                .unwrap_or(RuntimeStatus::Stopped);
            if matches!(st, RuntimeStatus::Crashed | RuntimeStatus::Stopped) {
                let err = self
                    .last_error
                    .lock()
                    .ok()
                    .and_then(|e| e.clone())
                    .unwrap_or_else(|| format!("ACP agent {} failed to start", self.agent_id));
                return Err(err);
            }
            thread::sleep(Duration::from_millis(100));
        }
        Err(format!(
            "{} is still starting up — please retry in a moment",
            self.agent_id
        ))
    }

    fn apply_model(&self, model_id: &str) -> Result<(), String> {
        if model_id.trim().is_empty() || model_id == "default" {
            return Ok(());
        }
        let sid = self.wait_until_session_ready()?;
        let req_id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let req = protocol::build_session_set_model_request(req_id, &sid, model_id);
        self.send_rpc_request(req_id, &req, Some(Duration::from_secs(15)))
            .map_err(|err| {
                eprintln!(
                    "nabla: ACP agent {} failed to switch model to `{model_id}`: {err}",
                    self.agent_id
                );
                format!(
                    "ACP agent {} rejected model `{model_id}`: {err}",
                    self.agent_id
                )
            })?;
        if let Ok(mut m) = self.model_id.lock() {
            *m = model_id.to_string();
        }
        Ok(())
    }

    fn kill(&self) {
        self.terminate_child();
        self.set_status(RuntimeStatus::Stopped, None);
    }

    /// Terminates the child process group without overwriting an already-set
    /// `Crashed` status and error diagnosis.
    fn kill_preserving_status(&self) {
        self.terminate_child();
    }

    fn terminate_child(&self) {
        self.stop_requested.store(true, Ordering::SeqCst);
        if let Ok(mut stdin) = self.stdin.lock() {
            *stdin = None;
        }
        if let Ok(mut child_guard) = self.child.lock()
            && let Some(mut child) = child_guard.take()
        {
            #[cfg(unix)]
            {
                let pgid = child.id() as libc::pid_t;
                if pgid > 0 {
                    // Kill the entire process group so nested MCP bridges and
                    // shell/tool grandchildren cannot outlive the ACP child.
                    unsafe {
                        libc::killpg(pgid, libc::SIGTERM);
                    }
                }
            }
            let _ = child.kill();
            #[cfg(unix)]
            {
                let pgid = child.id() as libc::pid_t;
                if pgid > 0 {
                    unsafe {
                        libc::killpg(pgid, libc::SIGKILL);
                    }
                }
            }
            let _ = child.wait();
        }
    }
}

/// Manages all live ACP child processes for the Nabla host.
#[derive(Clone)]
pub struct AcpManager {
    sessions: Arc<Mutex<HashMap<String, Arc<AcpSessionHandle>>>>,
    /// Tracks sessions that had turns written by ACP since the core engine last
    /// loaded their JSONL file, so returning to a core model reloads the file.
    dirty_for_core: Arc<Mutex<HashSet<String>>>,
    sink: EventSink,
    config_dir: PathBuf,
    data_dir: PathBuf,
}

impl AcpManager {
    pub fn new(sink: EventSink, config_dir: PathBuf, data_dir: PathBuf) -> Self {
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            dirty_for_core: Arc::new(Mutex::new(HashSet::new())),
            sink,
            config_dir,
            data_dir,
        }
    }

    pub fn has_session(&self, session_key: &str) -> bool {
        self.sessions
            .lock()
            .map(|m| m.contains_key(session_key))
            .unwrap_or(false)
    }

    pub fn agent_id_for_session(&self, session_key: &str) -> Option<String> {
        self.sessions
            .lock()
            .ok()?
            .get(session_key)
            .map(|h| h.agent_id.clone())
    }

    /// The model id the live ACP session last confirmed. `default` means the
    /// agent's own default was selected and no `session/set_model` was needed.
    pub fn model_id_for_session(&self, session_key: &str) -> Option<String> {
        let handle = self.sessions.lock().ok()?.get(session_key).cloned()?;
        handle.model_id.lock().ok().map(|model| model.clone())
    }

    /// Returns true and clears the dirty flag if ACP wrote turns to this
    /// session's JSONL since the core engine last read it.
    pub fn take_dirty_for_core(&self, session_key: &str) -> bool {
        self.dirty_for_core
            .lock()
            .map(|mut set| set.remove(session_key))
            .unwrap_or(false)
    }

    pub fn live_session_ids(&self) -> Vec<String> {
        self.sessions
            .lock()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default()
    }

    pub fn status(&self, session_key: &str) -> Option<AcpStatusSnapshot> {
        let handle = self.sessions.lock().ok()?.get(session_key).cloned()?;
        let status = *handle.status.lock().ok()?;
        let error = handle.last_error.lock().ok()?.clone();
        Some(AcpStatusSnapshot {
            status,
            pid: handle.pid,
            error,
        })
    }

    /// Switches the model inside an already-running ACP session via `session/set_model`.
    pub fn set_model(&self, session_key: &str, model_id: &str) -> Result<(), String> {
        let handle = self
            .sessions
            .lock()
            .map_err(|_| "ACP sessions lock poisoned".to_string())?
            .get(session_key)
            .cloned()
            .ok_or_else(|| format!("ACP session {session_key} is not running"))?;
        handle.apply_model(model_id)
    }

    /// Spawns and initializes an ACP child process (`initialize` + `session/new`
    /// + optional `session/set_model`) with Nabla's HTTP MCP server injected.
    pub fn spawn_session(
        &self,
        session_key: &str,
        agent_id: &str,
        model_id: &str,
        cwd: &Path,
        transcript_path: PathBuf,
        mcp: Option<&Endpoint>,
    ) -> Result<(), String> {
        if let Some(existing) = self
            .sessions
            .lock()
            .ok()
            .and_then(|m| m.get(session_key).cloned())
        {
            let st = existing
                .status
                .lock()
                .map(|s| *s)
                .unwrap_or(RuntimeStatus::Stopped);
            if existing.agent_id == agent_id
                && matches!(
                    st,
                    RuntimeStatus::Ready | RuntimeStatus::Running | RuntimeStatus::Spawning
                )
            {
                let current_model = existing
                    .model_id
                    .lock()
                    .map(|m| m.clone())
                    .unwrap_or_default();
                if current_model != model_id
                    && !model_id.is_empty()
                    && model_id != "default"
                    && let Err(err) = existing.apply_model(model_id)
                {
                    existing.set_status(RuntimeStatus::Ready, Some(err.clone()));
                    return Err(err);
                }
                return Ok(());
            }
            self.stop_session(session_key);
        }

        let spec = catalog::resolve_launch(&self.data_dir, agent_id)?;
        let mut cmd = Command::new(&spec.command);
        cmd.args(&spec.args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut path_dirs: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        if let Some(cmd_dir) = Path::new(&spec.command)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            && !path_dirs.iter().any(|d| d == cmd_dir)
        {
            path_dirs.push(cmd_dir.to_path_buf());
        }
        for dir in catalog::extra_path_dirs() {
            if !path_dirs.iter().any(|d| d == &dir) {
                path_dirs.push(dir);
            }
        }
        if let Ok(joined) = std::env::join_paths(path_dirs) {
            cmd.env("PATH", joined);
        }

        let mut child = cmd.spawn().map_err(|e| {
            format!(
                "failed to spawn {} ({}): {e}",
                spec.name, spec.command
            )
        })?;
        let pid = child.id();
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "ACP child stdin unavailable".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "ACP child stdout unavailable".to_string())?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| "ACP child stderr unavailable".to_string())?;

        let handle = Arc::new(AcpSessionHandle {
            agent_id: spec.id.clone(),
            // `default` until `session/set_model` really succeeds: a request that
            // fails must never leave the handle claiming the model it asked for.
            model_id: Mutex::new("default".to_string()),
            pid,
            acp_session_id: Mutex::new(None),
            stdin: Mutex::new(Some(stdin)),
            child: Mutex::new(Some(child)),
            status: Mutex::new(RuntimeStatus::Spawning),
            last_error: Mutex::new(None),
            stderr_tail: Mutex::new(VecDeque::with_capacity(STDERR_TAIL_LINES)),
            next_id: AtomicU64::new(1),
            first_turn: AtomicBool::new(true),
            pending_rpc: Mutex::new(HashMap::new()),
            pending_permissions: Mutex::new(HashMap::new()),
            assistant_buf: Mutex::new(String::new()),
            cwd: cwd.to_path_buf(),
            transcript_path,
            transcript_writer: transcript::TranscriptWriter::new(),
            config_dir: self.config_dir.clone(),
            data_dir: self.data_dir.clone(),
            sink: self.sink.clone(),
            session_key: session_key.to_string(),
            stop_requested: AtomicBool::new(false),
        });

        handle.set_status(RuntimeStatus::Spawning, None);

        {
            let mut map = self
                .sessions
                .lock()
                .map_err(|_| "ACP sessions lock poisoned".to_string())?;
            map.insert(session_key.to_string(), handle.clone());
        }

        // Stderr reader thread.
        {
            let h = handle.clone();
            thread::spawn(move || {
                let reader = BufReader::new(stderr);
                for line in reader.lines().map_while(Result::ok) {
                    if let Ok(mut tail) = h.stderr_tail.lock() {
                        if tail.len() >= STDERR_TAIL_LINES {
                            tail.pop_front();
                        }
                        tail.push_back(line);
                    }
                }
            });
        }

        // Stdout JSON-RPC reader thread.
        {
            let h = handle.clone();
            let sessions_map = self.sessions.clone();
            thread::spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines().map_while(Result::ok) {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
                        continue;
                    };

                    if msg.get("method").is_none()
                        && let Some(id_num) = msg.get("id").and_then(Value::as_u64)
                    {
                        let sender = h
                            .pending_rpc
                            .lock()
                            .ok()
                            .and_then(|mut map| map.remove(&id_num));
                        if let Some(tx) = sender {
                            if let Some(err) = msg.get("error") {
                                let err_msg = err
                                    .get("message")
                                    .and_then(Value::as_str)
                                    .unwrap_or("ACP JSON-RPC error")
                                    .to_string();
                                let _ = tx.send(Err(err_msg));
                            } else {
                                let _ = tx
                                    .send(Ok(msg.get("result").cloned().unwrap_or(Value::Null)));
                            }
                        }
                        continue;
                    }

                    if let Some(method) = msg.get("method").and_then(Value::as_str) {
                        let params = msg.get("params").cloned().unwrap_or(Value::Null);
                        match method {
                            "session/update" => {
                                let (events, text_chunk) =
                                    protocol::translate_session_update(&h.session_key, &params);
                                if let Some(chunk) = text_chunk
                                    && let Ok(mut buf) = h.assistant_buf.lock()
                                {
                                    buf.push_str(&chunk);
                                }
                                for ev in events {
                                    (h.sink)(&h.session_key, &ev);
                                }
                            }
                            "session/request_permission" => {
                                if let Some(req_id) = msg.get("id").cloned() {
                                    h.handle_permission_request(req_id, &params);
                                }
                            }
                            _ => {}
                        }
                    }
                }

                let exit_code = h
                    .child
                    .lock()
                    .ok()
                    .and_then(|mut c| c.take())
                    .and_then(|mut child| child.wait().ok())
                    .and_then(|st| st.code());

                if let Ok(mut pending) = h.pending_rpc.lock() {
                    for (_, tx) in pending.drain() {
                        let _ = tx.send(Err("ACP process exited unexpectedly".to_string()));
                    }
                }

                let stderr_tail: Vec<String> = h
                    .stderr_tail
                    .lock()
                    .map(|q| q.iter().cloned().collect())
                    .unwrap_or_default();

                let crashed = !h.stop_requested.load(Ordering::SeqCst);
                if crashed {
                    let err_summary = stderr_tail
                        .last()
                        .cloned()
                        .unwrap_or_else(|| format!("ACP agent {} exited", h.agent_id));
                    h.set_status(RuntimeStatus::Crashed, Some(err_summary));
                } else {
                    h.set_status(RuntimeStatus::Stopped, None);
                }

                (h.sink)(
                    &h.session_key,
                    &AgentEvent::ProcessExit {
                        code: exit_code,
                        stderr_tail,
                    },
                );

                // Remove only this child's own entry: a replacement spawned under
                // the same key while this stdout thread was still draining must not
                // be evicted by the child that just died.
                if let Ok(mut map) = sessions_map.lock()
                    && map.get(&h.session_key).is_some_and(|cur| Arc::ptr_eq(cur, &h))
                {
                    map.remove(&h.session_key);
                }
            });
        }

        // Handshake 1: initialize
        let init_id = handle.next_id.fetch_add(1, Ordering::Relaxed);
        let init_req = protocol::build_initialize_request(init_id);
        let init_result = match handle.send_rpc_request(init_id, &init_req, Some(INIT_TIMEOUT)) {
            Ok(v) => v,
            Err(err) => {
                handle.set_status(RuntimeStatus::Crashed, Some(err.clone()));
                handle.kill_preserving_status();
                return Err(format!("ACP initialize failed for {}: {err}", spec.name));
            }
        };

        // Handshake 2: session/new (optionally inject Nabla's built-in
        // `nabla-browser` MCP server when `settings.acp.inject_mcp_tools` is
        // enabled). Prefer HTTP when the agent explicitly advertises
        // `agentCapabilities.mcpCapabilities.http`; otherwise prefer Nabla's
        // built-in `--mcp-stdio-bridge` (stdio is the one mandatory MCP
        // transport in ACP), falling back across transports before ever
        // dropping MCP.
        let acp_prefs = handle.read_acp_preferences();
        let effective_mcp = if acp_prefs.inject_mcp_tools {
            mcp
        } else {
            None
        };
        let bridge_cmd = crate::mcp_server::resolve_stdio_bridge_invocation();
        let mut transports = Vec::new();
        if effective_mcp.is_some() {
            if protocol::agent_supports_http_mcp(&init_result) {
                transports.push(protocol::AcpMcpTransport::Http);
                if bridge_cmd.is_some() {
                    transports.push(protocol::AcpMcpTransport::Stdio);
                }
            } else {
                if bridge_cmd.is_some() {
                    transports.push(protocol::AcpMcpTransport::Stdio);
                }
                transports.push(protocol::AcpMcpTransport::Http);
            }
        }
        transports.push(protocol::AcpMcpTransport::None);

        let try_session_new = |transport: protocol::AcpMcpTransport| -> Result<Value, String> {
            let new_id = handle.next_id.fetch_add(1, Ordering::Relaxed);
            let new_req = protocol::build_session_new_request_with_transport(
                new_id,
                &cwd.to_string_lossy(),
                effective_mcp,
                transport,
                bridge_cmd.as_ref(),
            );
            handle.send_rpc_request(new_id, &new_req, Some(INIT_TIMEOUT))
        };

        let try_all_transports =
            |order: &[protocol::AcpMcpTransport]| -> Result<(Value, protocol::AcpMcpTransport), String> {
                let mut last_err = String::new();
                for &transport in order {
                    match try_session_new(transport) {
                        Ok(v) => return Ok((v, transport)),
                        Err(err) => {
                            if err.to_ascii_lowercase().contains("auth") {
                                return Err(err);
                            }
                            if transport != protocol::AcpMcpTransport::None {
                                eprintln!(
                                    "nabla: ACP session/new for {} failed with MCP transport {:?}: {err}",
                                    spec.name, transport
                                );
                            }
                            last_err = err;
                        }
                    }
                }
                Err(last_err)
            };

        let (session_result, chosen_transport) = match try_all_transports(&transports) {
            Ok(pair) => pair,
            Err(err) if err.to_ascii_lowercase().contains("auth") => {
                if let Some(method_id) = init_result
                    .get("authMethods")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(|m| m.get("id").and_then(Value::as_str))
                {
                    let auth_id = handle.next_id.fetch_add(1, Ordering::Relaxed);
                    let auth_req = protocol::build_authenticate_request(auth_id, method_id);
                    let _ = handle.send_rpc_request(auth_id, &auth_req, Some(INIT_TIMEOUT));
                }
                try_all_transports(&transports).map_err(|e2| {
                    handle.set_status(RuntimeStatus::Crashed, Some(e2.clone()));
                    handle.kill_preserving_status();
                    format!("{} requires sign-in (Settings -> Providers): {e2}", spec.name)
                })?
            }
            Err(err) => {
                handle.set_status(RuntimeStatus::Crashed, Some(err.clone()));
                handle.kill_preserving_status();
                return Err(format!("ACP session/new failed for {}: {err}", spec.name));
            }
        };
        if effective_mcp.is_some() && chosen_transport == protocol::AcpMcpTransport::None {
            eprintln!(
                "nabla: ACP agent {} started without nabla-browser MCP tools (all transports rejected)",
                spec.name
            );
        }

        let acp_sid = session_result
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                handle.kill();
                "ACP session/new response missing sessionId".to_string()
            })?
            .to_string();

        if let Ok(mut guard) = handle.acp_session_id.lock() {
            *guard = Some(acp_sid);
        }

        // Apply the requested model inside this ACP session if not "default".
        let mut model_warning: Option<String> = None;
        if !model_id.trim().is_empty()
            && model_id != "default"
            && let Err(err) = handle.apply_model(model_id)
        {
            model_warning = Some(err);
        }

        handle.set_status(RuntimeStatus::Ready, model_warning.clone());
        // A child whose model the agent rejected is not a successful spawn: the
        // caller has to hear it instead of trusting a status.error it never reads.
        if let Some(err) = model_warning {
            return Err(err);
        }
        Ok(())
    }

    /// Sends a user prompt to a live ACP session, transferring prior session
    /// history on the first turn and persisting both sides in Pi v3 JSONL format.
    pub fn send_prompt(
        &self,
        session_key: &str,
        text: String,
        images: Vec<(String, String)>,
    ) -> Result<(), String> {
        let handle = self
            .sessions
            .lock()
            .map_err(|_| "ACP sessions lock poisoned".to_string())?
            .get(session_key)
            .cloned()
            .ok_or_else(|| format!("ACP session {session_key} is not running"))?;

        let acp_sid = handle.wait_until_session_ready()?;

        // On the first turn of this ACP child, read prior turns from the session's
        // JSONL BEFORE appending the new user turn so the agent gets full continuity.
        let is_first = handle.first_turn.swap(false, Ordering::SeqCst);
        let handoff_ctx = if is_first {
            let prior_turns = transcript::read_session_messages(&handle.transcript_path);
            transcript::format_handoff_context(&prior_turns, HANDOFF_MAX_TURNS, HANDOFF_MAX_CHARS)
        } else {
            None
        };
        let sys_ctx = if is_first {
            let acp_prefs = handle.read_acp_preferences();
            let delegation_active = handle.is_delegation_active();
            Some(build_acp_system_context(
                delegation_active,
                acp_prefs.orchestrate_via_nabla,
                acp_prefs.inject_mcp_tools,
            ))
        } else {
            None
        };

        let provider_key = catalog::runtime_key(&handle.agent_id);
        let model_id = handle
            .model_id
            .lock()
            .map(|m| m.clone())
            .unwrap_or_else(|_| "default".to_string());

        if let Err(error) = handle.transcript_writer.append_user(
            &handle.transcript_path,
            &handle.cwd,
            &text,
            &images,
        ) {
            // No RPC was sent. A retry of the first prompt still needs its handoff.
            if is_first {
                handle.first_turn.store(true, Ordering::SeqCst);
            }
            return Err(format!("cannot save ACP user turn: {error}"));
        }
        if let Ok(mut dirty) = self.dirty_for_core.lock() {
            dirty.insert(session_key.to_string());
        }

        if let Ok(mut buf) = handle.assistant_buf.lock() {
            buf.clear();
        }

        let req_id = handle.next_id.fetch_add(1, Ordering::Relaxed);
        let req = protocol::build_session_prompt_request(
            req_id,
            &acp_sid,
            &text,
            &images,
            sys_ctx.as_deref(),
            handoff_ctx.as_deref(),
        );

        handle.set_status(RuntimeStatus::Running, None);
        (handle.sink)(&handle.session_key, &AgentEvent::AgentStart);
        (handle.sink)(&handle.session_key, &AgentEvent::TurnStart);

        let dirty_ref = self.dirty_for_core.clone();
        let skey = session_key.to_string();
        thread::spawn(move || {
            let outcome = handle.send_rpc_request(req_id, &req, None);
            let final_text = handle
                .assistant_buf
                .lock()
                .map(|b| b.clone())
                .unwrap_or_default();
            let usage = outcome
                .as_ref()
                .ok()
                .and_then(transcript::PiUsage::from_prompt_result);
            let (mut stop_reason, mut error_message) = match outcome {
                Ok(res) => {
                    let sr =
                        protocol::map_stop_reason(res.get("stopReason").and_then(Value::as_str));
                    (sr, None)
                }
                Err(err) => (StopReason::Error, Some(err)),
            };

            if !final_text.trim().is_empty() {
                if let Err(error) = handle.transcript_writer.append_assistant(
                    &handle.transcript_path,
                    &handle.cwd,
                    transcript::AssistantTurn {
                        text: &final_text,
                        provider: &provider_key,
                        model: &model_id,
                        stop_reason: stop_reason.as_wire(),
                        usage: usage.as_ref().unwrap_or(&transcript::PiUsage::default()),
                    },
                ) {
                    stop_reason = StopReason::Error;
                    error_message.get_or_insert_with(|| format!("cannot save ACP reply: {error}"));
                } else if let Ok(mut dirty) = dirty_ref.lock() {
                    dirty.insert(skey);
                }
            }

            let assistant_msg = json!({
                "role": "assistant",
                "content": [{ "type": "text", "text": final_text }],
                "usage": usage,
                "provider": provider_key,
                "model": model_id,
                "stopReason": stop_reason.as_wire(),
            });

            (handle.sink)(
                &handle.session_key,
                &AgentEvent::TurnEnd {
                    message: assistant_msg.clone(),
                    tool_results: Vec::new(),
                    stop_reason: Some(stop_reason),
                    error_message,
                },
            );
            (handle.sink)(
                &handle.session_key,
                &AgentEvent::AgentEnd {
                    messages: vec![assistant_msg],
                },
            );
            if !handle.stop_requested.load(Ordering::SeqCst) {
                handle.set_status(RuntimeStatus::Ready, None);
            }
        });

        Ok(())
    }

    pub fn answer_ui_request(
        &self,
        session_key: &str,
        request_id: &str,
        answer: &UiAnswer,
    ) -> Result<(), String> {
        let handle = self
            .sessions
            .lock()
            .map_err(|_| "ACP sessions lock poisoned".to_string())?
            .get(session_key)
            .cloned()
            .ok_or_else(|| format!("ACP session {session_key} is not running"))?;
        handle.answer_permission(request_id, answer)
    }

    pub fn cancel_turn(&self, session_key: &str) -> Result<(), String> {
        let handle = self
            .sessions
            .lock()
            .map_err(|_| "ACP sessions lock poisoned".to_string())?
            .get(session_key)
            .cloned()
            .ok_or_else(|| format!("ACP session {session_key} is not running"))?;
        let acp_sid = handle.acp_session_id.lock().ok().and_then(|g| g.clone());
        if let Some(sid) = acp_sid {
            let notif = protocol::build_session_cancel_notification(&sid);
            let _ = handle.write_json(&notif);
        }
        Ok(())
    }

    pub fn stop_session(&self, session_key: &str) {
        let removed = self
            .sessions
            .lock()
            .ok()
            .and_then(|mut map| map.remove(session_key));
        if let Some(handle) = removed {
            handle.kill();
        }
    }

    pub fn stop_all(&self) {
        let handles: Vec<Arc<AcpSessionHandle>> = self
            .sessions
            .lock()
            .ok()
            .map(|mut map| map.drain().map(|(_, h)| h).collect())
            .unwrap_or_default();
        for handle in handles {
            handle.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal ACP agent: answers the handshake, then rejects every
    /// `session/set_model`. Enough to prove that a rejected model is not a
    /// successful spawn and is never adopted as the handle's model.
    const FAKE_ACP_REJECTING_MODEL: &str = r#"#!/bin/sh
while IFS= read -r line; do
  id=`printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p'`
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
    *'"method":"session/new"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"s1"}}\n' "$id" ;;
    *'"method":"session/set_model"'*) printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32601,"message":"model rejected"}}\n' "$id" ;;
    *) printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
  esac
done
"#;

    #[cfg(unix)]
    #[test]
    fn spawn_session_propagates_a_rejected_model_without_claiming_it() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "nabla-acp-reject-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake-acp.sh");
        std::fs::write(&script, FAKE_ACP_REJECTING_MODEL).unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();

        let agents = catalog::save_custom_agent(
            &dir,
            catalog::CustomAcpAgentDraft {
                name: "Rejecting ACP".to_string(),
                command: script.to_string_lossy().to_string(),
                args: Vec::new(),
                login_command: None,
                login_args: Vec::new(),
            },
        )
        .expect("register the fake agent");
        let agent_id = agents
            .iter()
            .find(|agent| agent.custom)
            .expect("the custom agent is listed")
            .id
            .clone();

        let sink: crate::process::EventSink = Arc::new(|_, _| {});
        let manager = AcpManager::new(sink, dir.clone(), dir.clone());
        let err = manager
            .spawn_session(
                "s1",
                &agent_id,
                "wire-low",
                &dir,
                dir.join("session.jsonl"),
                None,
            )
            .expect_err("a rejected set_model must be an error");
        assert!(
            err.contains("rejected") || err.contains("wire-low"),
            "the error carries the agent's rejection: {err}"
        );
        assert_eq!(
            manager.model_id_for_session("s1").as_deref(),
            Some("default"),
            "a failed switch never becomes the handle's model"
        );
        assert!(
            manager
                .status("s1")
                .and_then(|snapshot| snapshot.error)
                .is_some(),
            "the rejection stays visible on the session"
        );

        manager.stop_session("s1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn acp_system_context_respects_delegation_orchestration_and_mcp_flags() {
        let disabled = build_acp_system_context(false, true, true);
        assert!(!disabled.contains("## Delegating"));
        assert!(!disabled.contains("- **Subagents**:"));
        assert!(disabled.contains("Subagent delegation is disabled"));
        assert!(disabled.contains("Do NOT spawn your own internal/native subagents"));

        let nabla_orch = build_acp_system_context(true, true, true);
        assert!(nabla_orch.contains("## Delegating"));
        assert!(nabla_orch.contains("- **Subagents**:"));
        assert!(nabla_orch.contains("Do NOT spawn your own internal/native subagents"));
        assert!(nabla_orch.contains("subagent_run"));

        let no_mcp = build_acp_system_context(true, true, false);
        assert!(!no_mcp.contains("## Delegating"));
        assert!(!no_mcp.contains("- **Subagents**:"));
        assert!(no_mcp.contains("MCP server is disabled"));
    }
}
