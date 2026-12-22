//! The desktop profile owns a single admission lock. Never hold it while waiting for Pi.
use super::ledger::Ledger;
use super::model::{Definition, Draft, Run, Status};
use super::queue::Queue;
use super::runner::Live;
use super::{approval, automation};
use crate::process::ProcessManager;
use crate::store::{SessionNew, SessionRow, Store, Workspace};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

pub(crate) type Service = Result<Arc<Host>, String>;
pub(super) type Notify = Arc<dyn Fn(&Run) + Send + Sync>;

pub(crate) struct Host {
    pub(super) state: Mutex<State>,
    pub(super) config: PathBuf,
    pub(super) data: PathBuf,
    pub(super) store: Store,
    pub(super) runtime: ProcessManager,
    pub(super) notify: Notify,
}

pub(super) struct State {
    pub ledger: Ledger,
    pub queue: Queue,
    pub(super) triggers: automation::Triggers,
    // One coalesced event per definition can wait for a free execution slot.
    pending: std::collections::BTreeMap<String, (Definition, String)>,
    pub live: HashMap<i64, Live>,
    pub exiting: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    definitions: Vec<Definition>,
    runs: Vec<Run>,
    due: HashMap<String, i64>,
    next: HashMap<String, i64>,
    suspended: bool,
}

pub(super) fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

impl State {
    pub(super) fn refresh(&mut self, startup: bool) -> Result<(), String> {
        self.ledger.verify_config()?;
        self.queue
            .refresh(self.ledger.definitions(), now(), startup)
    }

    pub(super) fn definition(&self, ws: &Workspace, id: &str) -> Result<Definition, String> {
        self.ledger
            .definitions()
            .iter()
            .find(|d| d.id == id && belongs(d, ws))
            .cloned()
            .ok_or_else(|| "Unknown task in this workspace".to_owned())
    }
}

pub(super) fn belongs(task: &Definition, ws: &Workspace) -> bool {
    task.workspace_id == ws.id && task.workspace_path == ws.path
}

impl Host {
    pub(crate) fn open(
        config: PathBuf,
        data: PathBuf,
        store: Store,
        runtime: ProcessManager,
        notify: Notify,
    ) -> Service {
        let mut state = State {
            ledger: Ledger::open(&config, &data)?,
            queue: Queue::open(&data)?,
            triggers: automation::Triggers::default(),
            pending: Default::default(),
            live: HashMap::new(),
            exiting: false,
        };
        state.refresh(true)?;
        let host = Arc::new(Self {
            state: Mutex::new(state),
            config,
            data,
            store,
            runtime,
            notify,
        });
        host.restore_index()?;
        Ok(host)
    }

    pub(super) fn lock(&self) -> Result<MutexGuard<'_, State>, String> {
        self.state
            .lock()
            .map_err(|_| "Task state unavailable; restart Nabla".into())
    }

    pub(super) fn workspace(&self, id: i64) -> Result<Workspace, String> {
        self.store
            .list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|ws| ws.id == id)
            .ok_or_else(|| "Workspace no longer exists".to_owned())
    }

    pub(crate) fn remove_workspace(&self, id: i64) -> Result<bool, String> {
        // Do not cascade-delete indexed sessions under an active worker or
        // leave definitions that could reactivate on a recycled workspace ID.
        let state = self.lock()?;
        if state.live.values().any(|l| l.run.task.workspace_id == id)
            || state
                .ledger
                .definitions()
                .iter()
                .any(|task| task.workspace_id == id)
        {
            return Err(
                "Finish or cancel active runs and delete Tasks before removing this workspace"
                    .into(),
            );
        }
        self.store.remove_workspace(id).map_err(|e| e.to_string())
    }

    pub(super) fn file(&self, run: &Run) -> Result<PathBuf, String> {
        if run.id.len() != 32 || !run.id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Invalid task run ID".into());
        }
        Ok(run.session_path(&self.data))
    }

    pub(super) fn index(&self, run: &Run) -> Result<SessionRow, String> {
        let path = self.file(run)?;
        let started = jiff::Timestamp::from_second(run.started_at)
            .map_err(|e| e.to_string())?
            .to_string();
        let draft = &run.task.draft;
        let row = self
            .store
            .upsert_session(&SessionNew {
                workspace_id: run.task.workspace_id,
                pi_session_path: path.to_string_lossy().into_owned(),
                title: Some(draft.name.clone()),
                model: Some(draft.model.clone()),
                started_at: started.clone(),
                updated_at: started,
            })
            .map_err(|e| e.to_string())?;
        self.store
            .set_session_model(row.id, &draft.provider, &draft.model)
            .map_err(|e| e.to_string())?;
        Ok(row)
    }

    // Row IDs can be reused after a rebuild. The immutable run path is authoritative.
    fn restore_index(&self) -> Result<(), String> {
        let mut state = self.lock()?;
        let spaces = self.store.list_workspaces().map_err(|e| e.to_string())?;
        for run in state.ledger.runs().to_vec() {
            if !spaces.iter().any(|ws| belongs(&run.task, ws)) {
                continue;
            }
            let path = self.file(&run)?;
            if let Some(id) = run.session_id
                && let Some(row) = self.store.session_by_id(id).map_err(|e| e.to_string())?
                && row.workspace_id == run.task.workspace_id
                && Path::new(&row.pi_session_path) == path
            {
                continue;
            }
            if run.session_id.is_some() || path.is_file() {
                let row = self.index(&run)?;
                state.ledger.bind(&run.id, row.id)?;
            }
        }
        Ok(())
    }

    pub(crate) fn snapshot(&self, workspace_id: i64) -> Result<Snapshot, String> {
        let ws = self.workspace(workspace_id)?;
        let state = self.lock()?;
        state.ledger.verify_config()?;
        let mut definitions: Vec<_> = state
            .ledger
            .definitions()
            .iter()
            .filter(|d| belongs(d, &ws))
            .cloned()
            .collect();
        for task in &mut definitions {
            if !approval::approved(&self.config, &self.data, task, state.ledger.definitions()) {
                task.draft.automatic = false;
                task.draft.access = None;
            }
        }
        let runs = state
            .ledger
            .runs()
            .iter()
            .rev()
            .filter(|r| belongs(&r.task, &ws))
            .cloned()
            .collect();
        let mut next = HashMap::new();
        let mut due = HashMap::new();
        for d in definitions.iter().filter(|d| !d.paused) {
            if let Some(t) = state.queue.due(&d.id) {
                due.insert(d.id.clone(), t);
            }
            if let Some(schedule) = &d.draft.schedule
                && let Some(t) = schedule.next(now(), 1)?.first()
            {
                next.insert(d.id.clone(), *t);
            }
        }
        Ok(Snapshot {
            definitions,
            runs,
            due,
            next,
            suspended: state.queue.suspended(),
        })
    }

    pub(crate) fn save(
        &self,
        workspace_id: i64,
        id: Option<&str>,
        revision: Option<u64>,
        draft: Draft,
    ) -> Result<Definition, String> {
        if let Some(schedule) = &draft.schedule {
            schedule.validate()?;
        }
        if draft.automatic
            && draft.schedule.is_none()
            && !draft
                .automation
                .as_ref()
                .is_some_and(|a| a.watch_file.is_some() || a.after_task_id.is_some())
        {
            return Err("Choose a schedule or an event for automatic execution".into());
        }
        let mut state = self.lock()?;
        let ws = self.workspace(workspace_id)?;
        if !Path::new(&ws.path).is_dir() {
            return Err("Workspace directory unavailable".into());
        }
        if let Some(id) = id {
            state.definition(&ws, id)?;
        }
        let draft = super::model::normalize_and_validate_draft(draft)?;
        // Reconfirming an identical proposal is idempotent, including after reload.
        if id.is_none()
            && revision.is_none()
            && let Some(previous) = state
                .ledger
                .definitions()
                .iter()
                .find(|d| belongs(d, &ws) && d.draft == draft)
        {
            state.ledger.verify()?;
            return Ok(previous.clone());
        }
        let scoped: Vec<_> = state
            .ledger
            .definitions()
            .iter()
            .filter(|d| belongs(d, &ws))
            .cloned()
            .collect();
        automation::validate(&draft, id, ws.id, &scoped)?;
        let saved = state.ledger.save(ws.id, &ws.path, id, revision, draft)?;
        state.refresh(false)?;
        approval::review(&self.config, &self.data, &saved, state.ledger.definitions())
            .map_err(|e| format!("Definition saved; automatic starts disabled: {e}"))?;
        Ok(saved)
    }

    pub(crate) fn change(
        &self,
        workspace_id: i64,
        id: &str,
        revision: u64,
        pause: Option<bool>,
    ) -> Result<(), String> {
        let ws = self.workspace(workspace_id)?;
        let mut state = self.lock()?;
        let previous = state.definition(&ws, id)?;
        match pause {
            Some(value) => {
                state.ledger.pause(ws.id, id, revision, value)?;
                if approval::approved(
                    &self.config,
                    &self.data,
                    &previous,
                    state.ledger.definitions(),
                ) {
                    approval::review(
                        &self.config,
                        &self.data,
                        &state.definition(&ws, id)?,
                        state.ledger.definitions(),
                    )?;
                }
            }
            None => {
                state.ledger.delete(ws.id, id, revision)?;
                approval::revoke(&self.data, &previous)?;
            }
        }
        state.refresh(false)
    }

    pub(crate) fn dismiss(&self, workspace_id: i64, id: &str, due: i64) -> Result<(), String> {
        let ws = self.workspace(workspace_id)?;
        let mut state = self.lock()?;
        state.definition(&ws, id)?;
        state.queue.consume(id, due)
    }

    pub(crate) fn suspended(&self) -> Result<bool, String> {
        Ok(self.lock()?.queue.suspended())
    }

    pub(crate) fn suspend(&self, suspended: bool) -> Result<(), String> {
        self.lock()?.queue.suspend(suspended)
    }

    pub(crate) fn run(&self, workspace_id: i64, run_id: &str) -> Result<Run, String> {
        let ws = self.workspace(workspace_id)?;
        self.lock()?
            .ledger
            .runs()
            .iter()
            .find(|r| r.id == run_id && belongs(&r.task, &ws))
            .cloned()
            .ok_or_else(|| "Unknown run in this workspace".to_owned())
    }

    pub(crate) fn start_clock(
        self: &Arc<Self>,
        update: impl Fn(Option<i64>) + Send + 'static,
    ) -> Result<(), String> {
        let weak = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("nabla-task-clock".into())
            .spawn(move || {
                let mut last_error = None;
                let mut last_summary = None;
                while let Some(host) = weak.upgrade() {
                    let Ok(state) = host.lock() else { break };
                    if state.exiting {
                        break;
                    }
                    let next = state
                        .ledger
                        .definitions()
                        .iter()
                        .filter(|d| !d.paused)
                        .filter_map(|d| {
                            d.draft
                                .schedule
                                .as_ref()?
                                .next(now(), 1)
                                .ok()?
                                .first()
                                .copied()
                        })
                        .min();
                    let summary = (next, state.queue.suspended(), now() / 60);
                    drop(state);
                    if last_summary != Some(summary) {
                        update(next);
                        last_summary = Some(summary);
                    }
                    let error = host.tick().err();
                    if error != last_error
                        && let Some(reason) = &error
                    {
                        eprintln!("Task scheduling paused: {reason}");
                    }
                    last_error = error;
                    drop(host);
                    std::thread::sleep(Duration::from_secs(5));
                }
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub(super) fn tick(self: &Arc<Self>) -> Result<(), String> {
        self.expire_runs()?;
        let (due, events) = {
            let mut state = self.lock()?;
            state.refresh(false)?;
            if state.queue.suspended() {
                state.triggers = automation::Triggers::default();
                state.pending.clear();
                return Ok(());
            }
            let State {
                ledger,
                queue,
                triggers,
                pending,
                ..
            } = &mut *state;
            if ledger.definitions().is_empty() {
                pending.clear();
                return Ok(());
            }
            let spaces = self.store.list_workspaces().map_err(|e| e.to_string())?;
            let enabled: Vec<_> = ledger
                .definitions()
                .iter()
                .filter(|d| {
                    d.draft.automatic
                        && !d.paused
                        && spaces.iter().any(|ws| belongs(d, ws))
                        && approval::approved(&self.config, &self.data, d, ledger.definitions())
                })
                .cloned()
                .collect();
            let due: Vec<_> = enabled
                .iter()
                .filter_map(|d| queue.due(&d.id).map(|t| (d.clone(), t)))
                .collect();
            pending.retain(|_, (task, _)| enabled.contains(task));
            for (target, key) in triggers.poll(&enabled, ledger.runs(), now()) {
                pending.insert(target.id.clone(), (target, key));
            }
            (due, pending.values().cloned().collect::<Vec<_>>())
        };
        for (task, request) in events {
            if self
                .start(
                    task.workspace_id,
                    &task.id,
                    task.revision,
                    &request,
                    None,
                    true,
                )
                .is_ok()
            {
                self.lock()?.pending.remove(&task.id);
            }
        }
        for (task, at) in due {
            let request = format!("due-{}-{at}", task.id);
            // Occupied slots leave work due. The admission lock rechecks stale snapshots.
            let _ = self.start(
                task.workspace_id,
                &task.id,
                task.revision,
                &request,
                Some(at),
                true,
            );
        }
        Ok(())
    }

    pub(crate) fn shutdown(&self) {
        let ids = {
            let Ok(mut state) = self.lock() else { return };
            state.exiting = true;
            state.live.keys().copied().collect::<Vec<_>>()
        };
        for id in ids {
            let _ = self.close(id, Status::Interrupted, Some("Nabla quit".into()));
        }
    }
}
