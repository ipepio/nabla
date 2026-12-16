//! Per-process NDJSON streams, event routing and correlated RPC waiters.

use super::signals::{push_stderr, set_status};
use super::{
    AgentEvent, EventSink, FrameCodec, ProcessError, ProcessManager, RegistryEntry, SessionProcess,
    StartupSignal, TurnSettled, lock,
};
use crate::rpc::RuntimeStatus;
use crate::rpc::{Frame, RpcResponse, STARTUP_PROBE_ID, StopReason, UiAnswer, encode_ui_response};
use serde_json::{Map, Value};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// One message into the child's stdin writer thread.
pub(super) enum StdinMsg {
    /// A complete NDJSON line, newline included (the codec owns the framing).
    Line(String),
    /// Close stdin so the child sees EOF (the graceful half of a stop).
    Close,
}

/// Pi can summarize a large transcript before acknowledging a prompt. Progress
/// is not acceptance: wait for the original id, without retrying the prompt.
enum RpcProgress {
    Reply(RpcResponse),
    Compacting(bool),
}

pub(super) struct PendingRpc {
    prompt: bool,
    sender: mpsc::Sender<RpcProgress>,
}

pub(super) type PendingRequests = Mutex<HashMap<String, PendingRpc>>;

fn await_reply(receiver: mpsc::Receiver<RpcProgress>, timeout: Duration) -> Option<RpcResponse> {
    // Bound the entire extension even if Pi repeats start/end indefinitely.
    let deadline = Instant::now() + timeout + Duration::from_secs(600);
    let mut compacting = false;
    loop {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        let wait = if compacting {
            remaining
        } else {
            timeout.min(remaining)
        };
        match receiver.recv_timeout(wait).ok()? {
            RpcProgress::Reply(reply) => return Some(reply),
            RpcProgress::Compacting(active) => compacting = active,
        }
    }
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
    pending: &'a PendingRequests,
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
                let _ = waiter.sender.send(RpcProgress::Reply(response));
            }
        }
        Frame::Event(event) => {
            if let AgentEvent::Other { kind } = &event {
                let active = match kind.as_str() {
                    "compaction_start" | "auto_compaction_start" => Some(true),
                    "compaction_end" | "auto_compaction_end" => Some(false),
                    _ => None,
                };
                if let Some(active) = active {
                    // `pending` belongs to this child only. Status/model/abort
                    // requests still have their ordinary response deadline.
                    for rpc in lock(pending).values().filter(|rpc| rpc.prompt) {
                        let _ = rpc.sender.send(RpcProgress::Compacting(active));
                    }
                }
            }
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

impl ProcessManager {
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
        let (sender, response) = mpsc::channel();
        lock(&session.pending).insert(
            encoded.id.clone(),
            PendingRpc {
                prompt: command == "prompt",
                sender,
            },
        );
        // Reading occupancy must not make an idle session look busy.
        if !matches!(command, "get_session_stats" | "get_state") {
            set_status(
                &self.sink,
                key,
                &session.status,
                RuntimeStatus::Running,
                None,
            );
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
        match await_reply(response, timeout) {
            Some(response) => Ok(response),
            None => {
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
}

/// Detach the pipes before the exit watcher takes ownership of the child.
pub(super) fn connect_pipes(
    child: &mut std::process::Child,
    session: &SessionProcess,
    key: &str,
    sink: &EventSink,
    stdin_rx: mpsc::Receiver<StdinMsg>,
    startup_tx: &mpsc::Sender<StartupSignal>,
    ready: &Arc<AtomicBool>,
) {
    let stdin_pipe = child.stdin.take();
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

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
        let tail = Arc::clone(&session.stderr_tail);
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
        let sink = Arc::clone(sink);
        let key_owned = key.to_string();
        let pending = Arc::clone(&session.pending);
        let ready = Arc::clone(ready);
        let stderr_tail = Arc::clone(&session.stderr_tail);
        let startup = startup_tx.clone();
        let settled = Arc::clone(&session.settled);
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
}
