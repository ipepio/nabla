use super::lifecycle::{await_mcp_registration, set_active_session_path, startup_failure_message};
use super::model_switch::{align_acp_live, align_core_live};
use super::session_index::{SessionDto, session_row_by_id};
use super::session_info::resolve_session_model_pair;
use super::workspaces::workspace_by_id;
use super::{AppState, display_err, settings_file};
use crate::mcp_server::RegistrationGate;
use crate::process::{ProcessManager, SessionModel, StartupOutcome};
use crate::rpc::RuntimeStatus;
use crate::settings;
use crate::store::{SessionRow, Store};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::State;

/// The command payload of one live session, built from its index row plus the
/// runtime snapshot. Shared by the reuse and the spawn paths of `open_session`.
fn session_dto(row: &SessionRow, pid: u32, status: RuntimeStatus) -> SessionDto {
    SessionDto {
        session_id: row.id.to_string(),
        workspace_id: row.workspace_id,
        pi_session_path: row.pi_session_path.clone(),
        pid,
        status,
    }
}

/// S3/S5: opens the session's pi process, reusing it when it is already live.
///
/// The index row is read first, so an id that is not indexed can never reach
/// the spawn path. Then the registry decides: a live process for this key is
/// returned as-is (same pid, no second child), and only a stopped session spawns
/// pi on the session file the row points at, so pi resumes that transcript
/// instead of starting a new one. A file pi has not created yet is not an error:
/// pi creates it at exactly that path, which keeps the index and the file in
/// agreement.
///
/// `async` on purpose: the spawn waits for pi's readiness probe, which costs
/// seconds. Everything before it (the index row, the workspace, the settings)
/// is fast and stays on the caller's thread; only the spawn moves to a worker.
pub(super) async fn open_session_core(
    store: &Store,
    runtime: &ProcessManager,
    config_dir: &Path,
    mcp_registration: &Arc<RegistrationGate>,
    session_id: &str,
) -> Result<SessionDto, String> {
    // The index row is the runtime key (S1): resolving it first means an id that
    // is not indexed can never reach the spawn path.
    let row = session_row_by_id(store, session_id)?;
    if row.is_task() {
        return Err("Task history is read-only".into());
    }

    // The model pair belongs to the session (v8), so both a reused and a newly
    // spawned conversation resume the model it was last running.
    let pair = resolve_session_model_pair(store, config_dir, &row)?;

    // S5: a live process for this key is reused when it already runs that pair.
    // A switch made while it was still spawning is applied after a bounded wait.
    if runtime.status(session_id).is_some()
        && align_core_live(store, runtime, session_id, &row, &pair)?
        && let Some(snapshot) = runtime.status(session_id)
    {
        return Ok(session_dto(&row, snapshot.pid, snapshot.status));
    }

    let workspace = workspace_by_id(store, row.workspace_id)?;
    // The engine path and effort are user-configured; the model pair is the
    // session's own choice.
    let settings = settings::load(&settings_file(config_dir)).map_err(display_err)?;

    // The readiness wait is the only slow step, so it is the only one handed to
    // a worker thread: a synchronous command would hold Tauri's IPC thread for
    // the whole spawn and stall every other command meanwhile. The handle and
    // the paths are owned before the move so the closure is `'static`.
    let spawned_runtime = runtime.clone();
    let registration = mcp_registration.clone();
    let key = session_id.to_string();
    let pi_session_path = row.pi_session_path.clone();
    let workspace_path = workspace.path.clone();
    // S2 of `composer-inputs.md`: the persisted level travels into the spawn, so
    // opening a stopped session starts pi at the effort the human left behind.
    let thinking = settings.thinking();
    let spawned = tauri::async_runtime::spawn_blocking(move || {
        // pi reads `mcp.json` once at start (L8): the gate is waited for here,
        // on the worker thread, before anything is spawned.
        await_mcp_registration(&registration);
        spawned_runtime.spawn(
            &key,
            &settings.pi_binary,
            // S3: the SAME file the index points at, so pi resumes that
            // transcript instead of creating another one. A file pi has not
            // written yet is not an error: pi creates it exactly there, keeping
            // index and file equal.
            Path::new(&pi_session_path),
            SessionModel {
                provider: &pair.provider,
                model: &pair.model,
                thinking,
            },
            Path::new(&workspace_path),
        )
    })
    .await
    .map_err(display_err)?;

    let report = match spawned {
        Ok(report) => report,
        // A concurrent open registered the process between the status read and
        // this spawn: reuse it, exactly like the live branch above.
        Err(crate::process::ProcessError::AlreadyRunning(_)) => {
            return runtime
                .status(session_id)
                .map(|snapshot| session_dto(&row, snapshot.pid, snapshot.status))
                .ok_or_else(|| {
                    format!("session {session_id} reported a live process but none is registered")
                });
        }
        Err(err) => return Err(display_err(err)),
    };
    if report.outcome != StartupOutcome::Ready {
        let detail = report.stderr_tail.join("\n");
        return Err(startup_failure_message(report.outcome, &detail));
    }
    Ok(session_dto(&row, report.pid.unwrap_or(0), report.status))
}

/// S3: opens an existing session — spawns pi on its indexed file when it is
/// closed, returns the live process untouched when it is already open (S5).
///
/// `async` so the spawn's readiness wait cannot block the IPC thread; the
/// handles are cloned first, because they are what makes the shared state
/// reachable from the worker thread.
#[tauri::command]
pub async fn open_session(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<SessionDto, String> {
    let store = state.store.clone();
    let runtime = state.runtime.clone();
    let config_dir = state.config_dir.clone();
    let registration = state.mcp_registration.clone();
    let key = session_id.clone();
    let row = session_row_by_id(&store, &key)?;
    if row.is_task() {
        return Err("Open this run from Tasks".into());
    }

    // v8: opening a session (live or paused) always starts from its own pair,
    // never from the global selector.
    let pair = resolve_session_model_pair(&store, &config_dir, &row)?;

    // A live core child is reused only when it already runs this session's pair.
    // A switch made during its `spawning` window is applied here, after a
    // bounded wait for `ready`, instead of waiting for some later reopen.
    if runtime.status(&key).is_some()
        && align_core_live(&store, &runtime, &key, &row, &pair)?
        && let Some(snapshot) = runtime.status(&key)
    {
        let opened = session_dto(&row, snapshot.pid, snapshot.status);
        set_active_session_path(&state, &opened.pi_session_path);
        if let Ok(row_id) = key.parse::<i64>() {
            let _ = store.touch_session(row_id);
        }
        return Ok(opened);
    }
    // The same rule for a live ACP child: compare its confirmed (base) model
    // with the persisted pair before reusing it.
    if state.acp.has_session(&key)
        && align_acp_live(&store, &state.acp, &config_dir, &key, &row, &pair)?
        && let Some(snapshot) = state.acp.status(&key)
    {
        let opened = session_dto(&row, snapshot.pid, snapshot.status);
        set_active_session_path(&state, &opened.pi_session_path);
        if let Ok(row_id) = key.parse::<i64>() {
            let _ = store.touch_session(row_id);
        }
        return Ok(opened);
    }

    if let Some(agent_id) = crate::acp::catalog::acp_agent_id(&pair.provider) {
        let workspace = workspace_by_id(&store, row.workspace_id)?;
        let effort = settings::load(&settings_file(&config_dir))
            .ok()
            .and_then(|s| s.thinking().map(str::to_string));
        let wire_model =
            crate::acp::catalog::resolve_wire_model(agent_id, &pair.model, effort.as_deref());
        let acp = state.acp.clone();
        let mcp = state.mcp_endpoint.clone();
        let agent = agent_id.to_string();
        let spawn_key = key.clone();
        let cwd = PathBuf::from(&workspace.path);
        let transcript_path = PathBuf::from(&row.pi_session_path);
        tauri::async_runtime::spawn_blocking(move || {
            acp.spawn_session(crate::acp::AcpSpawnRequest {
                session_key: &spawn_key,
                agent_id: &agent,
                model_id: &wire_model,
                effort: effort.as_deref(),
                cwd: &cwd,
                transcript_path,
                mcp: mcp.as_ref(),
            })
        })
        .await
        .map_err(|err| format!("the ACP session could not open: {err}"))??;
        let snapshot = state
            .acp
            .status(&key)
            .ok_or_else(|| format!("ACP session {key} reported no status after opening"))?;
        let opened = session_dto(&row, snapshot.pid, snapshot.status);
        set_active_session_path(&state, &opened.pi_session_path);
        if let Ok(row_id) = key.parse::<i64>() {
            let _ = store.touch_session(row_id);
        }
        return Ok(opened);
    }

    let opened =
        open_session_core(&store, &runtime, &config_dir, &registration, &session_id).await?;
    set_active_session_path(&state, &opened.pi_session_path);
    // Opening an existing session is activity too: it must show up as recent.
    if let Ok(row_id) = session_id.parse::<i64>() {
        let _ = store.touch_session(row_id);
    }
    Ok(opened)
}
