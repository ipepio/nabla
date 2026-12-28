use super::lifecycle::{await_mcp_registration, set_active_session_path, startup_failure_message};
use super::providers_api::{catalog_path, credentials_path, models_path};
use super::session_index::{ensure_session_in_workspace, session_row_by_id};
use super::session_info::{
    SessionModelInfo, SessionModelSwitchEnv, is_model_not_found_error, live_core_model_info,
    model_info_from_data,
};
use super::workspaces::workspace_by_id;
use super::{AppState, display_err, settings_file};
use crate::mcp_server::RegistrationGate;
use crate::process::{ProcessManager, SessionModel, StartupOutcome};
use crate::rpc::RuntimeStatus;
use crate::settings;
use crate::store::{SessionModelPair, SessionRow, Store};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tauri::State;

/// Stops any stale core process for `session_id` and spawns a fresh core child
/// against the session's JSONL file so turns written by an ACP agent are
/// loaded natively into Nabla's core engine.
pub(super) fn reload_core_session_sync(
    store: &Store,
    runtime: &ProcessManager,
    config_dir: &Path,
    mcp_registration: &Arc<RegistrationGate>,
    workspace_id: i64,
    session_id: i64,
    provider: &str,
    model_id: &str,
) -> Result<(), String> {
    let key = session_id.to_string();
    let _ = runtime.stop_and_wait(&key);
    let row = session_row_by_id(store, &key)?;
    let workspace = workspace_by_id(store, workspace_id)?;
    let settings = settings::load(&settings_file(config_dir)).map_err(display_err)?;
    await_mcp_registration(mcp_registration);
    let report = runtime
        .spawn(
            &key,
            &settings.pi_binary,
            Path::new(&row.pi_session_path),
            SessionModel {
                provider,
                model: model_id,
                thinking: settings.thinking(),
            },
            Path::new(&workspace.path),
        )
        .map_err(display_err)?;
    if report.outcome != StartupOutcome::Ready {
        let detail = report.stderr_tail.join("\n");
        return Err(startup_failure_message(report.outcome, &detail));
    }
    Ok(())
}

/// Waits a short, bounded time for a core child that is still `spawning` to
/// reach a usable state. A model switch made during that window is persisted,
/// and this is what turns "applies on reopen" into an applied choice.
fn wait_for_core_status(
    runtime: &ProcessManager,
    key: &str,
) -> Option<crate::process::SessionSnapshot> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let snapshot = runtime.status(key)?;
        if !matches!(snapshot.status, RuntimeStatus::Spawning)
            || std::time::Instant::now() >= deadline
        {
            return Some(snapshot);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The same bounded wait for an ACP child, whose own handshake sets it `ready`.
fn wait_for_acp_status(
    acp: &crate::acp::AcpManager,
    key: &str,
) -> Option<crate::acp::AcpStatusSnapshot> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let snapshot = acp.status(key)?;
        if !matches!(snapshot.status, RuntimeStatus::Spawning)
            || std::time::Instant::now() >= deadline
        {
            return Some(snapshot);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Reuses a live core child only when it already runs the session's pair. A
/// mismatch is switched in place, and the resolved answer is what this session
/// stores from then on. `false` means another engine is the right one.
pub(super) fn align_core_live(
    store: &Store,
    runtime: &ProcessManager,
    key: &str,
    row: &SessionRow,
    pair: &SessionModelPair,
) -> Result<bool, String> {
    if crate::acp::catalog::acp_agent_id(&pair.provider).is_some() {
        // A core child must not keep writing a transcript an ACP turn now owns.
        let _ = runtime.stop_and_wait(key);
        return Ok(false);
    }
    let Some(snapshot) = wait_for_core_status(runtime, key) else {
        return Ok(false);
    };
    if !matches!(
        snapshot.status,
        RuntimeStatus::Ready | RuntimeStatus::Running
    ) {
        return Ok(false);
    }
    if let Some(current) = live_core_model_info(runtime, key)
        && (current.provider != pair.provider || current.id != pair.model)
    {
        match set_session_model_for(runtime, key, &pair.provider, &pair.model) {
            Ok(info) => {
                store
                    .set_session_model(row.id, &info.provider, &info.id)
                    .map_err(display_err)?;
            }
            Err(err)
                if snapshot.status == RuntimeStatus::Ready && is_model_not_found_error(&err) =>
            {
                // The live `pi` child predates a newly configured model or
                // credential change in `models.json`/`auth.json`; drop it so
                // the caller respawns a fresh process on the same JSONL.
                let _ = runtime.stop_and_wait(key);
                return Ok(false);
            }
            Err(err) => return Err(err),
        }
    }
    Ok(true)
}

/// Reuses a live ACP child only when it already runs the session's pair. The
/// comparison uses the base id, so a persisted effort in the session is not
/// overwritten by a global `settings.json` level.
pub(super) fn align_acp_live(
    store: &Store,
    acp: &crate::acp::AcpManager,
    config_dir: &Path,
    key: &str,
    row: &SessionRow,
    pair: &SessionModelPair,
) -> Result<bool, String> {
    let Some(agent_id) = crate::acp::catalog::acp_agent_id(&pair.provider) else {
        acp.stop_session(key);
        return Ok(false);
    };
    if acp.agent_id_for_session(key).as_deref() != Some(agent_id) {
        acp.stop_session(key);
        return Ok(false);
    }
    let Some(snapshot) = wait_for_acp_status(acp, key) else {
        return Ok(false);
    };
    if !matches!(
        snapshot.status,
        RuntimeStatus::Ready | RuntimeStatus::Running
    ) {
        return Ok(false);
    }
    let Some(live) = acp.model_id_for_session(key) else {
        return Ok(false);
    };
    let current = if live == "default" {
        live
    } else {
        crate::acp::catalog::split_effort_suffix(&live, &live).0
    };
    if current != pair.model {
        if pair.model == "default" && !acp.supports_default_model_switch(key) {
            // Legacy adapters have no protocol call that undoes a concrete
            // `session/set_model`: reopen this session on the agent's default.
            acp.stop_session(key);
            return Ok(false);
        }
        let effort = settings::load(&settings_file(config_dir))
            .ok()
            .and_then(|s| s.thinking().map(str::to_string));
        let wire =
            crate::acp::catalog::resolve_wire_model(agent_id, &pair.model, effort.as_deref());
        acp.set_model(key, &wire)?;
        store
            .set_session_model(row.id, &pair.provider, &pair.model)
            .map_err(display_err)?;
    }
    Ok(true)
}

/// S2 of `models-by-provider.md`: switches the model of the LIVE child.
///
/// Same plumbing as `set_thinking_level_for`: one correlated request on the
/// child's stdin (the protocol's own `set_model`, provider and model id) and the
/// same bounded wait for its answer. What differs is the stance on a session
/// with no process: there is nothing to switch, so it is an error and never a
/// quiet success. The composer keeps the pick as the next spawn's default on its
/// own (`save_settings`), which is why refusing here loses nothing.
///
/// The answer is the model pi now runs — not the words that were sent — because
/// pi re-clamps the thinking level to the new model's range and reports that
/// separately as `thinking_level_changed`.
pub(super) fn set_session_model_for(
    runtime: &ProcessManager,
    key: &str,
    provider: &str,
    model_id: &str,
) -> Result<SessionModelInfo, String> {
    if provider.trim().is_empty() || model_id.trim().is_empty() {
        return Err("a model switch needs both a provider and a model id".to_string());
    }

    let status = runtime.status(key).map(|snapshot| snapshot.status);
    if !matches!(
        status,
        Some(RuntimeStatus::Ready) | Some(RuntimeStatus::Running)
    ) {
        return Err(format!(
            "session {key} is not live ({}), so its model cannot be switched",
            runtime_status_word(status)
        ));
    }

    let mut fields = serde_json::Map::new();
    fields.insert(
        "provider".to_string(),
        serde_json::Value::String(provider.to_string()),
    );
    fields.insert(
        "modelId".to_string(),
        serde_json::Value::String(model_id.to_string()),
    );
    let response = runtime
        .send(key, "set_model", fields)
        .map_err(display_err)?;
    if !response.success {
        return Err(response
            .error
            .unwrap_or_else(|| "pi refused the model switch".to_string()));
    }
    Ok(model_info_from_data(
        response.data.as_ref(),
        provider,
        model_id,
    ))
}

/// The lifecycle word of one status, for a message a human reads.
fn runtime_status_word(status: Option<RuntimeStatus>) -> &'static str {
    match status {
        Some(RuntimeStatus::Spawning) => "spawning",
        Some(RuntimeStatus::Ready) | Some(RuntimeStatus::Running) => "running",
        Some(RuntimeStatus::Stopped) => "stopped",
        Some(RuntimeStatus::Crashed) => "crashed",
        None => "no process",
    }
}

/// v8: the body of `set_session_model`. The explicit choice always belongs to
/// the session; a live engine is switched (and must confirm) before the choice
/// is stored, while a paused or spawning one stores it for its next open instead
/// of racing the child that is booting.
pub(super) fn set_session_model_core(
    env: &SessionModelSwitchEnv,
    workspace_id: i64,
    session_id: i64,
    provider: String,
    model_id: String,
) -> Result<SessionModelInfo, String> {
    let row = ensure_session_in_workspace(&env.store, workspace_id, session_id)?;
    let key = session_id.to_string();

    if provider.trim().is_empty() || model_id.trim().is_empty() {
        return Err("a model switch needs both a provider and a model id".to_string());
    }

    if let Some(agent_id) = crate::acp::catalog::acp_agent_id(&provider) {
        let _spec = crate::acp::catalog::resolve_launch(&env.data_dir, agent_id)?;
        let current_effort = settings::load(&settings_file(&env.config_dir))
            .ok()
            .and_then(|s| s.thinking().map(str::to_string));
        let wire_model =
            crate::acp::catalog::resolve_wire_model(agent_id, &model_id, current_effort.as_deref());
        let requested = SessionModelInfo {
            name: env.display_name(&provider, &model_id),
            provider: provider.clone(),
            id: model_id.clone(),
        };

        // Same ACP agent already live on this session: switch in place and return
        // pi's confirmation, never a queued request that the UI could mistake for
        // an applied model.
        let same_agent_live = env.acp.agent_id_for_session(&key).as_deref() == Some(agent_id)
            && env.acp.status(&key).is_some_and(|snapshot| {
                matches!(
                    snapshot.status,
                    RuntimeStatus::Ready | RuntimeStatus::Running | RuntimeStatus::Spawning
                )
            });
        if same_agent_live {
            // `default` is the ACP agent's own choice, not a wire model: if the
            // live child already runs it, there is nothing to ask; if it runs a
            // concrete model, only a fresh session can go back to default. Both
            // paths confirm before the choice is stored.
            let already_default = model_id == "default"
                && env.acp.model_id_for_session(&key).as_deref() == Some("default");
            if !already_default {
                if model_id == "default" && !env.acp.supports_default_model_switch(&key) {
                    // Legacy adapters have no protocol call that undoes a
                    // concrete `session/set_model`: restart this same session
                    // on its JSONL with the agent's default.
                    env.acp.stop_session(&key);
                } else {
                    env.acp.set_model(&key, &wire_model)?;
                    env.persist(session_id, &provider, &model_id)?;
                    return Ok(requested);
                }
            } else {
                env.persist(session_id, &provider, &model_id)?;
                return Ok(requested);
            }
        }

        // A Pi child that is still booting is not a switch target: it was started
        // with another pair, and killing it now would race the spawn's own
        // registration. The choice is persisted and applies on the next open.
        if matches!(
            env.runtime.status(&key).map(|snapshot| snapshot.status),
            Some(RuntimeStatus::Spawning)
        ) {
            env.persist(session_id, &provider, &model_id)?;
            return Ok(requested);
        }
        // A live core child must stop before ACP writes the same JSONL.
        let _ = env.runtime.stop_and_wait(&key);

        let workspace = workspace_by_id(&env.store, workspace_id)?;
        // A rejected `session/set_model` is an error, not a successful spawn with
        // a warning. The child it left behind must not keep writing this JSONL.
        if let Err(err) = env.acp.spawn_session(crate::acp::AcpSpawnRequest {
            session_key: &key,
            agent_id,
            model_id: &wire_model,
            effort: current_effort.as_deref(),
            cwd: Path::new(&workspace.path),
            transcript_path: PathBuf::from(&row.pi_session_path),
            mcp: env.mcp.as_ref(),
        }) {
            if env.acp.has_session(&key) {
                env.acp.stop_session(&key);
            }
            return Err(err);
        }
        env.persist(session_id, &provider, &model_id)?;
        return Ok(requested);
    }

    // ACP -> core (or no live engine): stop the other writer first.
    let acp_live = env.acp.has_session(&key);
    if acp_live {
        env.acp.stop_session(&key);
    }
    let dirty = env.acp.take_dirty_for_core(&key);
    let status = env.runtime.status(&key).map(|snapshot| snapshot.status);

    let info = match status {
        Some(RuntimeStatus::Ready) | Some(RuntimeStatus::Running) => {
            // pi answers with its own model, so an alias is stored resolved.
            match set_session_model_for(&env.runtime, &key, &provider, &model_id) {
                Ok(info) => {
                    env.persist(session_id, &info.provider, &info.id)?;
                    info
                }
                Err(err)
                    if status == Some(RuntimeStatus::Ready)
                        && is_model_not_found_error(&err)
                        && env.model_exists_on_disk(&provider, &model_id) =>
                {
                    // `pi --mode rpc` caches `models.json` and `auth.json` at
                    // startup and exposes no RPC reload command. When the user
                    // configures a new model/provider while a session is already
                    // live, transparently restart the idle child on the same
                    // JSONL so it picks up the new config without losing history.
                    reload_core_session_sync(
                        &env.store,
                        &env.runtime,
                        &env.config_dir,
                        &env.mcp_registration,
                        workspace_id,
                        session_id,
                        &provider,
                        &model_id,
                    )?;
                    let info = match live_core_model_info(&env.runtime, &key) {
                        Some(live) if live.provider == provider && live.id == model_id => live,
                        _ => set_session_model_for(&env.runtime, &key, &provider, &model_id)?,
                    };
                    env.persist(session_id, &info.provider, &info.id)?;
                    info
                }
                Err(err) => return Err(err),
            }
        }
        Some(RuntimeStatus::Spawning) => {
            // Same rule as the ACP branch: never queue against the child that is
            // booting with the previous pair.
            env.persist(session_id, &provider, &model_id)?;
            SessionModelInfo {
                name: env.display_name(&provider, &model_id),
                provider,
                id: model_id,
            }
        }
        _ => {
            if acp_live || dirty {
                reload_core_session_sync(
                    &env.store,
                    &env.runtime,
                    &env.config_dir,
                    &env.mcp_registration,
                    workspace_id,
                    session_id,
                    &provider,
                    &model_id,
                )?;
            }
            env.persist(session_id, &provider, &model_id)?;
            SessionModelInfo {
                name: env.display_name(&provider, &model_id),
                provider,
                id: model_id,
            }
        }
    };
    Ok(info)
}

/// S2 of `models-by-provider.md` / v8: the human's new model for THIS session.
///
/// A live engine is switched and the answer is the model it confirmed. A paused
/// session stores the pair and applies it on the next open; a session whose child
/// is still spawning also stores it without racing that child. The global
/// `settings.json` pair is deliberately untouched: it remains the default for new
/// sessions, and the UI updates it after a successful selection on its own.
#[tauri::command]
pub async fn set_session_model(
    state: State<'_, AppState>,
    workspace_id: i64,
    session_id: i64,
    provider: String,
    model_id: String,
) -> Result<SessionModelInfo, String> {
    let env = SessionModelSwitchEnv {
        store: state.store.clone(),
        runtime: state.runtime.clone(),
        acp: state.acp.clone(),
        config_dir: state.config_dir.clone(),
        data_dir: state.data_dir.clone(),
        mcp_registration: state.mcp_registration.clone(),
        mcp: state.mcp_endpoint.clone(),
        models: models_path(&state),
        catalog: catalog_path(&state),
        credentials: credentials_path(&state),
    };
    if let Ok(row) = session_row_by_id(&env.store, &session_id.to_string()) {
        if row.is_task() {
            return Err("The model is pinned for the duration of a task run".into());
        }
        set_active_session_path(&state, &row.pi_session_path);
    }
    tauri::async_runtime::spawn_blocking(move || {
        set_session_model_core(&env, workspace_id, session_id, provider, model_id)
    })
    .await
    .map_err(|err| format!("the model switch could not run: {err}"))?
}
