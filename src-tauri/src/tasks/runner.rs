//! A run is claimed before any process starts. Its live capabilities die with that child.
use super::clock::{Expiry, RunClock};
use super::host::{Host, State, now};
use super::model::{Mode, Run, Status};
use super::{approval, automation};
use crate::process::{ProcessManager, SessionModel, StartupOutcome};
use crate::rpc::{AgentEvent, StopReason, UiAnswer};
use crate::store::SessionRow;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub(super) struct Live {
    pub run: Run,
    pub clock: RunClock,
    questions: HashMap<String, AgentEvent>,
    automatic: bool,
    launch_gate: Arc<Mutex<()>>,
    ready: bool,
    settled: bool,
    closing: bool,
    result: Option<String>,
    blocked: bool,
}

impl Live {
    fn expiry(&self) -> Option<(Status, &'static str)> {
        let draft = &self.run.task.draft;
        self.clock
            .expired(
                Instant::now(),
                now(),
                draft.timeout_minutes,
                draft.wait_timeout_minutes,
            )
            .map(|kind| match kind {
                Expiry::Work => (Status::Failed, "Task execution time limit reached"),
                Expiry::Response => (Status::Blocked, "Response deadline expired"),
            })
    }

    fn new(run: Run, automatic: bool) -> Self {
        Self {
            run,
            automatic,
            launch_gate: Arc::default(),
            clock: RunClock::new(Instant::now()),
            questions: HashMap::new(),
            ready: false,
            settled: false,
            closing: false,
            result: None,
            blocked: false,
        }
    }
}

fn transition(
    state: &mut State,
    id: i64,
    status: Status,
    reason: Option<String>,
) -> Result<Run, String> {
    let live = state.live.get_mut(&id).ok_or("Run no longer active")?;
    let time = now().max(live.run.started_at);
    state
        .ledger
        .transition(&live.run.id, status, reason.clone(), time)?;
    live.run.status = status;
    live.run.reason = reason;
    live.run.ended_at = status.terminal().then_some(time);
    Ok(live.run.clone())
}

impl Host {
    pub(crate) fn start(
        self: &Arc<Self>,
        workspace: i64,
        id: &str,
        revision: u64,
        request: &str,
        due: Option<i64>,
        automatic: bool,
    ) -> Result<Run, String> {
        let mut state = self.lock()?;
        let ws = self.workspace(workspace)?;
        let task = state.definition(&ws, id)?;
        if state.exiting || task.revision != revision || task.paused {
            return Err("Task paused, outdated or shutting down".into());
        }
        if automatic && (!task.draft.automatic || state.queue.suspended()) {
            return Err("Automatic execution not enabled".into());
        }
        if (automatic || task.draft.access.is_some())
            && !approval::approved(&self.config, &self.data, &task, state.ledger.definitions())
        {
            return Err("Review the task and its permissions before running".into());
        }
        if let Some(old) = state
            .ledger
            .runs()
            .iter()
            .find(|r| r.request_id == request && r.task.id == id && r.due_at == due)
            .cloned()
        {
            if let Some(at) = due
                && state.queue.due(id) == Some(at)
            {
                state.queue.consume(id, at)?;
            }
            return Ok(old);
        }
        if due.is_some() && state.queue.due(id) != due {
            return Err("Occurrence expired".into());
        }
        if task.draft.can_write()
            && state.live.values().any(|other| {
                other.run.task.draft.can_write() && other.run.task.workspace_id == workspace
            })
        {
            return Err("Another task may write to this workspace".into());
        }
        if state.live.len() >= 2 {
            return Err("Two tasks are already active".into());
        }
        let (mut run, fresh) = state.ledger.begin(&task, request, due, now())?;
        let mut prepare = || -> Result<Option<SessionRow>, String> {
            if let Some(t) = due {
                state.queue.consume(id, t)?;
            }
            if !fresh {
                return Ok(None);
            }
            if !Path::new(&ws.path).is_dir() {
                return Err("Workspace directory unavailable".into());
            }
            std::fs::create_dir_all(self.data.join("sessions")).map_err(|e| e.to_string())?;
            if self.file(&run)?.try_exists().map_err(|e| e.to_string())? {
                return Err("Session file already exists".into());
            }
            let row = self.index(&run)?;
            state.ledger.bind(&run.id, row.id)?;
            Ok(Some(row))
        };
        let row = match prepare() {
            Ok(Some(row)) => row,
            Ok(None) => return Ok(run),
            Err(e) => {
                if fresh {
                    state
                        .ledger
                        .transition(&run.id, Status::Blocked, Some(e.clone()), now())?;
                }
                return Err(e);
            }
        };
        run.session_id = Some(row.id);
        state.live.insert(row.id, Live::new(run.clone(), automatic));
        drop(state);
        let host = self.clone();
        let initial = run.clone();
        let key = row.id;
        if let Err(e) = std::thread::Builder::new()
            .name("nabla-task-start".into())
            .spawn(move || {
                if let Err(reason) = host.launch(&initial, &row) {
                    let _ = host.close(row.id, Status::Failed, Some(reason));
                }
            })
        {
            self.close(key, Status::Failed, Some(e.to_string()))?;
            return Err(e.to_string());
        }
        Ok(run)
    }

    fn launch(self: &Arc<Self>, run: &Run, row: &SessionRow) -> Result<(), String> {
        let id = row.id;
        let key = id.to_string();
        let draft = &run.task.draft;
        let settings = crate::settings::load(&crate::commands::settings_file(&self.config))
            .map_err(|e| e.to_string())?;
        let weak = Arc::downgrade(self);
        let runtime = self.runtime.for_task(
            Arc::new(move |_, event| {
                if let Some(host) = weak.upgrade() {
                    host.on_event(id, event);
                }
            }),
            draft,
        )?;
        self.check_launch(id, run)?;
        let context = {
            let state = self.lock()?;
            automation::context(&self.data, run, state.ledger.runs())?
        };
        // Cancellation must either prevent this reservation or wait for the
        // supervisor to own it. Never hold the profile mutex across a spawn.
        let gate = self
            .lock()?
            .live
            .get(&id)
            .ok_or("Cancelled")?
            .launch_gate
            .clone();
        let launching = gate.lock().map_err(|_| "Launch gate unavailable")?;
        self.check_launch(id, run)?;
        let report = runtime
            .spawn(
                &key,
                &settings.pi_binary,
                Path::new(&row.pi_session_path),
                SessionModel {
                    provider: &draft.provider,
                    model: &draft.model,
                    thinking: draft.effort.as_deref(),
                },
                Path::new(&run.task.workspace_path),
            )
            .map_err(|e| e.to_string())?;
        drop(launching);
        if report.outcome != StartupOutcome::Ready {
            return Err(format!("Task engine startup: {:?}", report.outcome));
        }
        if let Err(e) = self.check_launch(id, run) {
            let _ = runtime.stop_and_wait(&key);
            return Err(e);
        }
        let response = runtime
            .send(&key, "get_state", Map::new())
            .map_err(|e| e.to_string())?;
        let model = response
            .data
            .as_ref()
            .and_then(|d| d.get("model"))
            .ok_or("Could not verify task model")?;
        if !response.success || model["provider"] != draft.provider || model["id"] != draft.model {
            return Err("The configured model is unavailable; no prompt was sent".into());
        }
        if draft.access.is_some() {
            super::access::verify_gate(&runtime, &key)?;
        }
        let participation = draft.participation();
        let prompt = format!(
            "Workspace task: {}\n{}\n\n{participation} If unable to complete, start the final answer with BLOCKED: and explain why.\n\n{context}",
            draft.name, draft.instructions
        );
        self.check_launch(id, run)?;
        let started = {
            let mut state = self.lock()?;
            let live = state
                .live
                .get_mut(&id)
                .filter(|l| !l.closing)
                .ok_or("Run cancelled")?;
            live.ready = true;
            transition(&mut state, id, Status::Running, None)?
        };
        (self.notify)(&started);
        send(&runtime, &key, prompt)
    }

    fn check_launch(&self, id: i64, run: &Run) -> Result<(), String> {
        if run.task.draft.access.is_some() {
            crate::commands::effective_permission_mode(&self.config, &self.data)?;
        }
        let ws = self.workspace(run.task.workspace_id)?;
        let state = self.lock()?;
        state.ledger.verify()?;
        let live = state.live.get(&id).ok_or("Run no longer active")?;
        if state.exiting
            || live.closing
            || state.definition(&ws, &run.task.id)? != run.task
            || (live.automatic && state.queue.suspended())
            || ((live.automatic || run.task.draft.access.is_some())
                && !approval::approved(
                    &self.config,
                    &self.data,
                    &run.task,
                    state.ledger.definitions(),
                ))
        {
            return Err("Run cancelled or definition changed during startup".into());
        }
        Ok(())
    }

    pub(crate) fn chat(&self, workspace: i64, run_id: &str) -> Result<SessionRow, String> {
        let run = self.run(workspace, run_id)?;
        if run.status.terminal()
            || !run.task.draft.can_attach()
            || (run.task.draft.mode == Mode::Autonomous && run.status != Status::WaitingForUser)
        {
            return Err("Run is not interactive".into());
        }
        self.bound_session(&run)
    }

    /// Check the immutable run path even for history-only inspection after index recovery.
    pub(crate) fn bound_session(&self, run: &Run) -> Result<SessionRow, String> {
        let id = run.session_id.ok_or("No session")?;
        let path = self.file(run)?;
        self.store
            .session_by_id(id)
            .map_err(|e| e.to_string())?
            .filter(|r| r.workspace_id == run.task.workspace_id && r.parent_session_id.is_none()
                && r.is_task() && Path::new(&r.pi_session_path) == path)
            .ok_or_else(|| "No matching session".into())
    }

    pub(crate) fn follow_up(&self, id: i64, text: String) -> Result<(), String> {
        {
            let mut state = self.lock()?;
            let live = state.live.get_mut(&id).ok_or("Closed task is read-only")?;
            if live.closing
                || live.run.task.draft.mode != Mode::Interactive
                || !live.settled
                || !live.questions.is_empty()
            {
                return Err("Wait for the interactive turn to finish".into());
            }
            if text.trim_start().starts_with('/') {
                return Err("Task sessions do not accept slash commands".into());
            }
            live.result = None;
            live.settled = false;
        }
        send(&self.runtime, &id.to_string(), text).inspect_err(|reason| {
            let _ = self.close(id, Status::Interrupted, Some(reason.clone()));
        })
    }

    pub(crate) fn attention(&self) -> Result<Vec<(Run, Vec<AgentEvent>)>, String> {
        Ok(self
            .lock()?
            .live
            .values()
            .filter(|l| !l.closing && l.run.task.draft.can_attach())
            .map(|l| (l.run.clone(), l.questions.values().cloned().collect()))
            .collect())
    }

    pub(crate) fn response_deadline(&self, id: i64, request: &str) -> Option<i64> {
        let state = self.lock().ok()?;
        let live = state.live.get(&id)?;
        if live.closing || live.expiry().is_some() || !live.questions.contains_key(request) {
            return None;
        }
        live.clock.deadline()
    }

    pub(crate) fn answer(&self, id: i64, request: &str, answer: &UiAnswer) -> Result<(), String> {
        let mut state = self.lock()?;
        let live = state.live.get_mut(&id).ok_or("Task is no longer waiting")?;
        if live.closing || live.expiry().is_some() || !live.questions.contains_key(request) {
            return Err("This question expired".into());
        }
        if matches!(live.questions.get(request), Some(AgentEvent::ExtensionUiRequest { method, .. }) if method == "confirm")
            && !matches!(
                answer,
                UiAnswer::Confirmed { .. } | UiAnswer::Cancelled { cancelled: true }
            )
        {
            return Err("Permission requests require an explicit yes or no".into());
        }
        let last = live.questions.len() == 1;
        let resumed = last
            .then(|| transition(&mut state, id, Status::Running, None))
            .transpose()?;
        if let Err(e) = self
            .runtime
            .answer_ui_request(&id.to_string(), request, answer)
        {
            drop(state);
            let _ = self.close(
                id,
                Status::Interrupted,
                Some("Question delivery failed".into()),
            );
            return Err(e.to_string());
        }
        if let Some(live) = state.live.get_mut(&id) {
            live.questions.remove(request);
            if last {
                live.clock.resume(Instant::now());
            }
        }
        drop(state);
        if let Some(run) = resumed {
            (self.notify)(&run);
        }
        Ok(())
    }

    pub(crate) fn end(&self, workspace: i64, run_id: &str, cancel: bool) -> Result<(), String> {
        let run = self.run(workspace, run_id)?;
        let id = run.session_id.ok_or("No session")?;
        if !cancel && run.task.draft.mode != Mode::Interactive {
            return Err("Only interactive tasks can be finished manually".into());
        }
        self.close(
            id,
            if cancel {
                Status::Cancelled
            } else {
                Status::Completed
            },
            None,
        )
    }

    pub(super) fn expire_runs(&self) -> Result<(), String> {
        // Reserve expiry atomically with the answer check. Never stop a child
        // that resumed between a scheduler snapshot and process cleanup.
        let expired: Vec<_> = self
            .lock()?
            .live
            .iter_mut()
            .filter_map(|(&id, live)| {
                if live.closing {
                    return None;
                }
                let (status, reason) = live.expiry()?;
                live.closing = true;
                Some((id, status, reason))
            })
            .collect();
        for (id, status, reason) in expired {
            let _ = self.finalize(id, status, Some(reason.into()));
        }
        Ok(())
    }

    fn on_event(self: &Arc<Self>, id: i64, event: &AgentEvent) {
        if !matches!(
            event,
            AgentEvent::TurnEnd { .. }
                | AgentEvent::ToolExecutionEnd { is_error: true, .. }
                | AgentEvent::ExtensionUiRequest { .. }
                | AgentEvent::ProcessExit { .. }
                | AgentEvent::Other { .. }
        ) {
            return;
        }
        let Ok(mut state) = self.lock() else { return };
        let Some(live) = state.live.get_mut(&id).filter(|l| l.ready && !l.closing) else {
            return;
        };
        let mode = live.run.task.draft.mode;
        if let Some((status, reason)) = live.expiry() {
            live.closing = true;
            drop(state);
            self.finish_from_reader(id, status, Some(reason.into()));
            return;
        }
        let (outcome, reason) = match event {
            AgentEvent::ToolExecutionEnd {
                result,
                is_error: true,
                ..
            } => {
                live.blocked |= result["content"].as_array().is_some_and(|items| {
                    items.iter().any(|block| {
                        block["text"]
                            .as_str()
                            .is_some_and(|text| text.starts_with("NABLA_TASK_BLOCKED:"))
                    })
                });
                return;
            }
            AgentEvent::ExtensionUiRequest {
                id: request,
                method,
                ..
            } if mode != Mode::Autonomous
                || (method == "confirm" && live.run.task.draft.can_confirm()) =>
            {
                if live
                    .questions
                    .insert(request.clone(), event.clone())
                    .is_none()
                    && live.questions.len() == 1
                {
                    live.clock.wait(
                        Instant::now(),
                        now(),
                        live.run.task.draft.wait_timeout_minutes,
                    );
                    let waiting = transition(&mut state, id, Status::WaitingForUser, None);
                    drop(state);
                    if let Ok(run) = waiting {
                        (self.notify)(&run);
                    }
                }
                return;
            }
            AgentEvent::ExtensionUiRequest { .. } => {
                (Status::Blocked, Some("Human input required".into()))
            }
            AgentEvent::ProcessExit { .. } => {
                (Status::Interrupted, Some("Task engine exited".into()))
            }
            AgentEvent::TurnEnd {
                message,
                stop_reason,
                ..
            } => {
                live.result = (stop_reason.as_ref() == Some(&StopReason::Stop))
                    .then(|| final_text(message))
                    .flatten();
                return;
            }
            AgentEvent::Other { kind } if kind == "agent_settled" => {
                live.settled = true;
                if mode == Mode::Interactive {
                    return;
                }
                if live.blocked {
                    (
                        Status::Blocked,
                        Some("Action blocked by the Task permission policy".into()),
                    )
                } else if let Some(text) = &live.result {
                    if text.starts_with("BLOCKED:") {
                        (Status::Blocked, Some("See the agent's explanation".into()))
                    } else {
                        (Status::Completed, None)
                    }
                } else {
                    (Status::Failed, Some("No successful final answer".into()))
                }
            }
            _ => return,
        };
        // Reserve the first terminal outcome before releasing the state lock.
        // A later process exit must not win merely because its thread runs first.
        live.closing = true;
        drop(state);
        self.finish_from_reader(id, outcome, reason);
    }

    fn finish_from_reader(self: &Arc<Self>, id: i64, outcome: Status, reason: Option<String>) {
        let host = self.clone();
        std::thread::spawn(move || {
            let _ = host.finalize(id, outcome, reason);
        });
    }

    pub(super) fn close(
        &self,
        id: i64,
        outcome: Status,
        reason: Option<String>,
    ) -> Result<(), String> {
        {
            let mut state = self.lock()?;
            let live = state.live.get_mut(&id).ok_or("Run already ended")?;
            if live.closing {
                return Ok(());
            }
            if outcome == Status::Completed
                && (!live.settled || live.result.is_none() || !live.questions.is_empty())
            {
                return Err("A settled answer with no pending questions is required".into());
            }
            live.closing = true;
        }
        self.finalize(id, outcome, reason)
    }

    fn finalize(
        &self,
        id: i64,
        mut outcome: Status,
        mut reason: Option<String>,
    ) -> Result<(), String> {
        let gate = self
            .lock()?
            .live
            .get(&id)
            .ok_or("Run already ended")?
            .launch_gate
            .clone();
        let _launch = gate.lock().map_err(|_| "Launch gate unavailable")?;
        if let Err(e) = self.runtime.stop_and_wait(&id.to_string()) {
            if let Some(live) = self.lock()?.live.get_mut(&id) {
                live.closing = false;
            }
            return Err(e.to_string());
        }
        let mut state = self.lock()?;
        let live = state.live.get(&id).ok_or("Run already ended")?;
        if outcome == Status::Completed {
            if !live.questions.is_empty()
                || live
                    .result
                    .as_ref()
                    .is_some_and(|s| s.starts_with("BLOCKED:"))
            {
                outcome = Status::Blocked;
                reason = Some("Human input required".into());
            } else if !artifact(&live.run) {
                outcome = Status::Failed;
                reason = Some("Required output file is unavailable".into());
            }
        }
        let finished = transition(&mut state, id, outcome, reason);
        if let Some(live) = state.live.remove(&id) {
            state.triggers.after_run(&live.run.task);
        }
        drop(state);
        (self.notify)(&finished?);
        Ok(())
    }
}

fn send(runtime: &ProcessManager, key: &str, text: String) -> Result<(), String> {
    let fields = Map::from_iter([("message".into(), Value::String(text))]);
    let response = runtime
        .send(key, "prompt", fields)
        .map_err(|e| e.to_string())?;
    if !response.success || response.data.is_some_and(|d| d["disposition"] == "handled") {
        return Err("Prompt not started; check the configured model and credentials".into());
    }
    Ok(())
}

fn final_text(message: &Value) -> Option<String> {
    let content = &message["content"];
    let text = if let Some(items) = content.as_array() {
        items
            .iter()
            .filter(|v| v["type"] == "text")
            .filter_map(|v| v["text"].as_str())
            .collect::<String>()
    } else {
        content.as_str()?.to_owned()
    };
    (!text.trim().is_empty()).then(|| text.trim().to_owned())
}

pub(crate) fn artifact(run: &Run) -> bool {
    let Some(relative) = &run.task.draft.required_file else {
        return true;
    };
    let Ok(root) = Path::new(&run.task.workspace_path).canonicalize() else {
        return false;
    };
    root.join(relative)
        .canonicalize()
        .is_ok_and(|path| path.starts_with(root) && path.is_file())
}
