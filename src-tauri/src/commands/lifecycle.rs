use super::session_index::{
    SESSIONS_DIR, SessionDto, SessionStatusDto, ensure_session_in_workspace, is_probe_key, now_iso,
    session_row_by_id, unknown_session,
};
use super::subagents::{SUBAGENT_INDEX, dismiss_subagent_path};
use super::workspaces::workspace_by_id;
use super::{AppState, display_err, lock, settings_file};
use crate::mcp_server::{REGISTRATION_WAIT, RegistrationGate, RegistrationOutcome};
use crate::process::{ProcessManager, SessionModel, StartupOutcome};
use crate::rpc::{RuntimeStatus, UiAnswer};
use crate::settings;
use crate::store::{SessionNew, Store};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{Manager, State};

/// Stem of the session file for one start: `<workspace>-<ts>`.
/// S7: the index row is keyed by the resulting `.jsonl` path, so the stem must
/// be workspace-scoped and unique per start.
pub(super) fn session_file_stem(workspace_id: i64, epoch_millis: u128) -> String {
    format!("{workspace_id}-{epoch_millis}")
}

/// Message for a startup that never reached ready. Names only what was observed
/// (the outcome and the captured stderr), never a guessed cause.
pub(super) fn startup_failure_message(outcome: StartupOutcome, stderr_tail: &str) -> String {
    let reason = match outcome {
        StartupOutcome::Ready => "pi started",
        StartupOutcome::Crashed => "pi crashed before it became ready",
        StartupOutcome::Timeout => "pi did not become ready before the startup timeout",
        StartupOutcome::Aborted => "pi startup was aborted",
    };
    let tail = stderr_tail.trim();
    if tail.is_empty() {
        reason.to_string()
    } else {
        format!("{reason}: {tail}")
    }
}

/// Milliseconds since the Unix epoch, used for the session file name.
fn now_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

/// The spawn one created session still owes, with everything the worker thread
/// needs owned before the move (the closure must be `'static`, and the command
/// must not keep a borrow of the shared state).
pub(super) struct SessionSpawn {
    pub(super) runtime: ProcessManager,
    /// The runtime key: the index row id in decimal form.
    pub(super) key: String,
    pub(super) pi_binary: String,
    pub(super) provider: String,
    pub(super) model: String,
    /// S2 of `composer-inputs.md`: the persisted thinking level a NEW session
    /// starts at (`--thinking <level>`), or `None` when the file holds no level
    /// this build knows.
    pub(super) thinking: Option<String>,
    pub(super) pi_session_path: PathBuf,
    pub(super) workspace_path: PathBuf,
    /// v8: the session's own pair can change between the answer `start_session`
    /// gave and the detached spawn. When these are present, `run` re-reads it
    /// immediately before spawning and picks the engine from that answer.
    pub(super) store: Option<Store>,
    pub(super) acp: Option<crate::acp::AcpManager>,
    pub(super) mcp: Option<crate::mcp_server::Endpoint>,
}

impl SessionSpawn {
    /// Boots pi and waits for its readiness probe, exactly as the create command
    /// did inline before it stopped waiting.
    ///
    /// The outcome is deliberately not returned. Every transition — `spawning`,
    /// `ready`, `crashed` — and the stderr tail of a failed start leave through
    /// the runtime's own `process_status`/`process_exit` events (S4), the channel
    /// the panel already renders, so a start that fails in the background is
    /// never silent. `Err` only means the attempt could not be made at all (a
    /// live process under the same key), and that process reports for it.
    pub(super) fn run(self) {
        // v8: the pair is re-read here, not trusted from the preparation that
        // answered `start_session`: a switch made while the row was `spawning`
        // must decide this spawn too, or two engines could write the same JSONL.
        if let (Some(store), Some(acp)) = (self.store.as_ref(), self.acp.as_ref())
            && let Some(pair) = self
                .key
                .parse::<i64>()
                .ok()
                .and_then(|id| store.session_model(id).ok().flatten())
        {
            if let Some(agent_id) = crate::acp::catalog::acp_agent_id(&pair.provider) {
                // Never a core child and an ACP child on one transcript. The core
                // supervisor is the authority for its own writer.
                if self.runtime.status(&self.key).is_none() && !acp.has_session(&self.key) {
                    let wire_model = crate::acp::catalog::resolve_wire_model(
                        agent_id,
                        &pair.model,
                        self.thinking.as_deref(),
                    );
                    let _ = acp.spawn_session(crate::acp::AcpSpawnRequest {
                        session_key: &self.key,
                        agent_id,
                        model_id: &wire_model,
                        effort: self.thinking.as_deref(),
                        cwd: &self.workspace_path,
                        transcript_path: self.pi_session_path.clone(),
                        mcp: self.mcp.as_ref(),
                    });
                }
                return;
            }
            if acp.has_session(&self.key) {
                return;
            }
            let _ = self.runtime.spawn(
                &self.key,
                &self.pi_binary,
                &self.pi_session_path,
                SessionModel {
                    provider: &pair.provider,
                    model: &pair.model,
                    thinking: self.thinking.as_deref(),
                },
                &self.workspace_path,
            );
            return;
        }

        let _ = self.runtime.spawn(
            &self.key,
            &self.pi_binary,
            &self.pi_session_path,
            SessionModel {
                provider: &self.provider,
                model: &self.model,
                // S2 of `composer-inputs.md`: the persisted level, so a NEW
                // session starts where the effort selector was left.
                thinking: self.thinking.as_deref(),
            },
            &self.workspace_path,
        );
    }
}

/// Waits for the boot-time registration before pi is spawned (S4 of
/// `webview-control.md`, defect L8).
///
/// pi reads `mcp.json` once at start, and the registration is a `remove` followed
/// by an `add`: a spawn inside that window reads a config with no
/// `nabla-browser` entry and never recovers. This is the fence in front of every
/// spawn, bounded by `REGISTRATION_WAIT` so a registration that never reports
/// costs a pause, never a session.
///
/// Synchronous, and therefore only ever called from `spawn_blocking`: a `Condvar`
/// wait on an async thread would stall the runtime that serves every other
/// command. The outcome is not discarded — a failure is announced once, with what
/// it costs the human.
pub(super) fn await_mcp_registration(gate: &RegistrationGate) -> RegistrationOutcome {
    let outcome = gate.wait(REGISTRATION_WAIT);
    if let Some(notice) = gate.announce(&outcome) {
        eprintln!("{notice}");
    }
    outcome
}

/// The spawn a `start_session` owes: the gate first, then pi.
///
/// Split out of the detached task so the fence is testable without racing it: the
/// test drives this exactly as the detached task does, and can assert that pi is
/// not started while the registration is still in flight. Always called from
/// `spawn_blocking`, because `await_mcp_registration` is a blocking wait.
pub(super) fn boot_session(spawn: SessionSpawn, registration: Arc<RegistrationGate>) {
    await_mcp_registration(&registration);
    spawn.run();
}

/// A `start_session` that has already answered its caller: the index row is
/// written, and the spawn pi still owes travels with it.
pub(super) struct PendingSessionStart {
    /// What the command answers before pi exists: `spawning`, no pid (S1, S4).
    pub(super) session: SessionDto,
    pub(super) spawn: SessionSpawn,
}

/// Indexes one session for the workspace and prepares its spawn, without
/// starting pi yet (S1, S3, S7).
///
/// Everything that can fail before a child exists — the workspace lookup, the
/// settings, the session directory, the index row — happens here and keeps the
/// error mapping it always had, so a caller either gets a row it can show or the
/// same message it got before. What is left is the readiness wait, which the
/// command deliberately stops paying.
pub(super) fn prepare_session_start(
    store: &Store,
    config_dir: &Path,
    data_dir: &Path,
    runtime: &ProcessManager,
    workspace_id: i64,
) -> Result<PendingSessionStart, String> {
    // A workspace is a directory on disk: spawning pi somewhere else would
    // produce a session the user never asked for.
    let workspace = workspace_by_id(store, workspace_id)?;

    // The engine path, provider and model are user-configured, so they are read
    // per start, not cached (S7).
    let settings = settings::load(&settings_file(config_dir)).map_err(display_err)?;

    let sessions_dir = data_dir.join(SESSIONS_DIR);
    std::fs::create_dir_all(&sessions_dir).map_err(display_err)?;
    let pi_session_path = sessions_dir.join(format!(
        "{}.jsonl",
        session_file_stem(workspace_id, now_millis())
    ));
    let pi_session_path_string = pi_session_path.to_string_lossy().to_string();

    // Index first: the row id is the runtime key, and no transcript is ever
    // stored here — only the path pi owns (S7).
    let timestamp = now_iso();
    let row = store
        .upsert_session(&SessionNew {
            workspace_id,
            pi_session_path: pi_session_path_string.clone(),
            title: None,
            model: None,
            started_at: timestamp.clone(),
            updated_at: timestamp,
        })
        .map_err(display_err)?;

    // v8: a new session snapshots the global pair exactly once. From here on its
    // model belongs to this row, so a later settings change cannot rewrite a
    // conversation that is already running under another model.
    store
        .set_session_model(row.id, &settings.provider, &settings.model)
        .map_err(display_err)?;

    let session = SessionDto {
        session_id: row.id.to_string(),
        workspace_id,
        pi_session_path: pi_session_path_string,
        // Nothing is running yet: a real pid arrives with `ready`, through the
        // runtime's events, and this answer must never claim one.
        pid: 0,
        status: RuntimeStatus::Spawning,
    };
    // S2 of `composer-inputs.md`: read per start, like the pair below, so a
    // level the human changed in the composer reaches the new session. An actual
    // unknown word is dropped here instead of reaching pi's argv.
    let thinking = settings.thinking().map(str::to_string);
    let spawn = SessionSpawn {
        runtime: runtime.clone(),
        key: session.session_id.clone(),
        pi_binary: settings.pi_binary,
        provider: settings.provider,
        model: settings.model,
        thinking,
        pi_session_path,
        workspace_path: PathBuf::from(workspace.path),
        // Filled by `start_session` before the detached boot; a test or the
        // command probe may leave them empty and keep the prepared pair.
        store: None,
        acp: None,
        mcp: None,
    };
    Ok(PendingSessionStart { session, spawn })
}

/// Creates one headless pi for this workspace and returns its session as soon as
/// the index row exists (S1, S3, S7).
///
/// The answer is `spawning` with no pid: the readiness wait (~2 s) is no longer
/// part of the command, so a session is usable the moment it is asked for
/// instead of after pi boots. The spawn runs detached and its answer is not
/// awaited — not a silent hand-off, because the runtime reports `spawning`,
/// `ready`, `crashed` and the exit on the event bridge the panel already draws
/// (S4). `async` remains only so the task is spawned from inside the runtime,
/// never so the command waits for it.
pub(super) fn set_active_session_path(state: &AppState, path: &str) {
    if !path.trim().is_empty()
        && let Ok(mut guard) = state.active_session_path.lock()
    {
        *guard = Some(PathBuf::from(path));
    }
}

#[tauri::command]
pub async fn start_session(
    state: State<'_, AppState>,
    workspace_id: i64,
) -> Result<SessionDto, String> {
    let PendingSessionStart { session, mut spawn } = prepare_session_start(
        &state.store,
        &state.config_dir,
        &state.data_dir,
        &state.runtime,
        workspace_id,
    )?;
    set_active_session_path(&state, &session.pi_session_path);

    // v8: both engines are decided by the detached boot, from the pair it reads
    // immediately before spawning. Filling these here makes a model switch made
    // while the row is `spawning` decide the engine, instead of a snapshot from
    // before `start_session` answered.
    spawn.store = Some(state.store.clone());
    spawn.acp = Some(state.acp.clone());
    spawn.mcp = state.mcp_endpoint.clone();

    // Detached on purpose: nothing waits for this task and dropping its handle
    // never cancels it, so the start runs to completion either way. A failed
    // start is visible through the runtime's own events, not through this task.
    let registration = state.mcp_registration.clone();
    tauri::async_runtime::spawn(async move {
        // The same blocking spawn as before: the readiness probe is a synchronous
        // wait, so it belongs on a worker thread, not on an async one. The MCP
        // registration is waited for on that same thread and before the first
        // byte of pi's argv: pi reads `mcp.json` when it starts (L8).
        let _ =
            tauri::async_runtime::spawn_blocking(move || boot_session(spawn, registration)).await;
    });
    Ok(session)
}

/// Answers one question the session's agent is waiting on (S3 of
/// `agent-question-bridge.md`): the answer becomes the tool's return value, so
/// the blocked turn continues with what the human chose, typed or confirmed.
///
/// Write-through by design. pi minted the request id and sends no response to an
/// answer, so there is nothing to correlate and nothing to wait for: this reports
/// only whether the line left for the child. A session that is not running is an
/// error, never a silent success — the human would otherwise believe they
/// answered.
#[tauri::command]
pub fn answer_ui_request(
    webview: tauri::Webview,
    state: State<'_, AppState>,
    tasks: State<'_, crate::tasks::Service>,
    workspace_id: i64,
    session_id: i64,
    request_id: String,
    answer: UiAnswer,
) -> Result<(), String> {
    let row = ensure_session_in_workspace(&state.store, workspace_id, session_id)?;
    if request_id.trim().is_empty() {
        return Err("question id is empty".to_string());
    }
    let key = session_id.to_string();
    let app = webview.app_handle();
    if request_id.starts_with(crate::privilege::chat::PREFIX) {
        if webview.label() != "main" || row.is_task() || row.parent_session_id.is_some() {
            return Err("Local chat approval required".into());
        }
        app.state::<crate::privilege::chat::Pending>()
            .answer(session_id, &request_id, &answer)?;
    } else if row.is_task() {
        super::tasks::host(&tasks)?.answer(session_id, &request_id, &answer)?;
    } else if state.acp.has_session(&key) {
        state.acp.answer_ui_request(&key, &request_id, &answer)?;
    } else {
        state
            .runtime
            .answer_ui_request(&key, &request_id, &answer)
            .map_err(display_err)?;
    }
    crate::requests::settle(app, session_id, Some(&request_id));
    Ok(())
}

/// Stops the session's pi process (S4).
///
/// S2 of `turn-continuity.md`: this asks pi to `abort` and waits for the turn to
/// settle, so the turn lands in the transcript with its own stop reason and the
/// session survives the stop. Only a child that does not settle is killed (that
/// wait and its bound live in `ProcessManager::abort_and_wait`).
#[tauri::command]
pub async fn stop_session(
    pending: State<'_, crate::privilege::chat::Pending>,
    state: State<'_, AppState>,
    workspace_id: i64,
    session_id: i64,
) -> Result<(), String> {
    ensure_session_in_workspace(&state.store, workspace_id, session_id)?;
    pending.cancel(session_id);
    let acp = state.acp.clone();
    let runtime = state.runtime.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let key = session_id.to_string();
        if acp.has_session(&key) {
            return acp.cancel_turn(&key);
        }
        runtime
            .abort_and_wait(&key)
            .map(|_| ())
            .map_err(display_err)
    })
    .await
    .map_err(|err| format!("stop_session task failed: {err}"))?
}

/// Live status of the session's pi process (S4): what the UI polls after a crash
/// or while waiting for a restart.
#[tauri::command]
pub fn session_status(
    state: State<'_, AppState>,
    workspace_id: i64,
    session_id: i64,
) -> Result<SessionStatusDto, String> {
    ensure_session_in_workspace(&state.store, workspace_id, session_id)?;
    let key = session_id.to_string();
    if let Some(snapshot) = state.acp.status(&key) {
        return Ok(SessionStatusDto {
            session_id: key,
            status: snapshot.status,
            pid: Some(snapshot.pid),
            error: snapshot.error,
        });
    }
    match state.runtime.status(&key) {
        Some(snapshot) => Ok(SessionStatusDto {
            session_id: key,
            status: snapshot.status,
            pid: Some(snapshot.pid),
            error: snapshot.error,
        }),
        None => Ok(SessionStatusDto {
            session_id: key,
            status: RuntimeStatus::Stopped,
            pid: None,
            error: None,
        }),
    }
}

/// Directory (under the sessions dir) where a deleted session's transcript is
/// parked instead of being destroyed.
const TRASH_DIR: &str = ".trash";

/// Moves a session transcript into `<data_dir>/sessions/.trash/`, keeping a
/// unique file name, and answers where it landed.
///
/// `None` means there was nothing to archive, and it is not an error: a
/// transcript pi never wrote has no file, and a path outside the app data dir is
/// not ours to move (older rows could point anywhere), so those stay in place.
/// Only the index row is ever removed for them.
pub(super) fn archive_session_file(
    data_dir: &Path,
    session_file: &Path,
) -> std::io::Result<Option<PathBuf>> {
    if !session_file.starts_with(data_dir) {
        return Ok(None);
    }
    let metadata = match std::fs::metadata(session_file) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    if !metadata.is_file() {
        return Ok(None);
    }
    let Some(name) = session_file
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_string)
    else {
        return Ok(None);
    };

    let trash = data_dir.join(SESSIONS_DIR).join(TRASH_DIR);
    std::fs::create_dir_all(&trash)?;

    // `<stem>.jsonl` first, then `<stem>.1.jsonl`, `<stem>.2.jsonl`… so two
    // same-named transcripts never overwrite the earlier archive.
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) => (stem.to_string(), format!(".{extension}")),
        None => (name.clone(), String::new()),
    };
    for counter in 0..1_000 {
        let candidate = if counter == 0 {
            name.clone()
        } else {
            format!("{stem}.{counter}{extension}")
        };
        let target = trash.join(candidate);
        if target.exists() {
            continue;
        }
        std::fs::rename(session_file, &target)?;
        return Ok(Some(target));
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "no free name in the session archive",
    ))
}

/// Removes a session from the app: stops its pi process when it is live, moves
/// the pi-owned transcript into the app's archive folder, then drops the index
/// row. Archiving happens before the row goes, so a delete stays recoverable and
/// a failed archive leaves the index intact instead of orphaning the file.
pub(super) fn delete_session_core(
    store: &Store,
    runtime: &ProcessManager,
    data_dir: &Path,
    session_id: i64,
) -> Result<bool, String> {
    // The index row is the runtime key: an id that is not indexed is an error,
    // exactly like the other session commands.
    let row = store
        .session_by_id(session_id)
        .map_err(display_err)?
        .ok_or_else(|| unknown_session(&session_id.to_string()))?;

    if row.is_task() {
        return Err("Task history is read-only".into());
    }
    // Best effort, and deliberately the hard stop: the transcript is archived and
    // the index row dropped, so the child must really be gone (S2 of
    // `turn-continuity.md` covers the human's stop, not a delete).
    // `stop_and_wait` is idempotent, so a session that was never started (or
    // already stopped) is not an error — the row still has to go.
    let _ = runtime.stop_and_wait(&session_id.to_string());

    archive_session_file(data_dir, Path::new(&row.pi_session_path))
        .map_err(|err| format!("cannot archive session file {}: {err}", row.pi_session_path))?;

    // A snapshot taken before dismissal must finish indexing before deletion.
    let _index = lock(&SUBAGENT_INDEX);
    if row.parent_session_id.is_some() {
        dismiss_subagent_path(data_dir, &row.pi_session_path);
    }

    // Do not race a settings save that already resolved this row.
    let _writer = crate::settings::write_guard();
    let removed = store.delete_session(session_id).map_err(display_err)?;
    if removed && row.parent_session_id.is_none() {
        let _ = crate::agents::session::write(
            data_dir, Path::new(&row.pi_session_path), &Default::default(),
        );
    }
    Ok(removed)
}

/// Deletes a session from the app entirely (the row's ⋯ menu): the process is
/// stopped, the transcript is archived under the app data dir, and the index row
/// is removed. Returns whether a row was removed.
#[tauri::command]
pub async fn delete_session(state: State<'_, AppState>, session_id: i64) -> Result<bool, String> {
    let store = state.store.clone();
    let runtime = state.runtime.clone();
    let acp = state.acp.clone();
    let embeds = state.embeds.clone();
    let active_document_path = Arc::clone(&state.active_document_path);
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let key = session_id.to_string();
        acp.stop_session(&key);
        let removed = delete_session_core(&store, &runtime, &data_dir, session_id)?;
        lock(&active_document_path).remove(&key);
        embeds.forget_owner(&key);
        Ok(removed)
    })
    .await
    .map_err(|err| format!("delete_session task failed: {err}"))?
}

/// Best effort and core-only. ACP adapters may keep non-restorable state.
#[tauri::command]
pub async fn hibernate_session(
    state: State<'_, AppState>,
    session_id: i64,
) -> Result<bool, String> {
    let runtime = state.runtime.clone();
    let row = session_row_by_id(&state.store, &session_id.to_string())?;
    if row.parent_session_id.is_some() || row.is_task() {
        return Ok(false);
    }
    tauri::async_runtime::spawn_blocking(move || runtime.hibernate_idle(&session_id.to_string()))
        .await
        .map_err(display_err)
}

/// S5: ids with a live pi process, read from the runtime registry only. The
/// list paints per-session state; it never opens anything (S2).
///
/// A command probe is a child in that registry but not a session, so its
/// reserved key is filtered out: the drawer must never paint a row for a
/// process that is about to die (see `PROBE_KEY_PREFIX`).
#[tauri::command]
pub fn live_session_ids(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    let mut ids: Vec<String> = state
        .runtime
        .live_ids()
        .into_iter()
        .filter(|key| !is_probe_key(key))
        .collect();
    for acp_id in state.acp.live_session_ids() {
        if !ids.contains(&acp_id) {
            ids.push(acp_id);
        }
    }
    Ok(ids)
}
