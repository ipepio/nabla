use super::session_index::ensure_session_in_workspace;
use super::session_info::resolve_session_model_pair;
use super::{AppState, display_err, settings_file, settings_path};
use crate::process::ProcessManager;
use crate::rpc::RuntimeStatus;
use crate::settings;
use std::path::Path;
use tauri::State;

// ── composer inputs: effort, / commands (S2, S3 of `composer-inputs.md`) ───
//
// Two proxies over one live child and one preference write. Nabla never
// interprets a command and never decides a level: pi answers which levels the
// model accepts, pi executes `/name` through the existing prompt path, and pi
// confirms the level it really adopted through `thinking_level_changed`.

/// S3: one command the session offers, as pi reports it (`get_commands`).
/// `name` never carries the leading slash — the composer adds it when it
/// completes, and the prompt path invokes it as `/name` (pi docs/rpc-commands.md).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCommand {
    pub name: String,
    /// Optional on the wire for extension commands, so an absent one stays absent
    /// instead of becoming a blank line the list would render as a subtitle.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// What kind of command this is, verbatim from pi: `extension`, `prompt` or
    /// `skill`. A word from a newer pi crosses unchanged rather than being
    /// dropped, so the badge never lies about the source.
    pub source: String,
}

/// S2: the levels `get_available_thinking_levels` offers `{ "levels": [...] }`.
/// Only non-empty strings are levels; anything else is not a level pi named, so
/// the selector is offered nothing rather than something invented.
pub(super) fn thinking_levels_from_response(data: Option<&serde_json::Value>) -> Vec<String> {
    data.and_then(|value| value.get("levels"))
        .and_then(serde_json::Value::as_array)
        .map(|levels| {
            levels
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|level| !level.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// S3: the commands of `get_commands`, keeping the three fields the list renders.
/// `sourceInfo` is deliberately dropped: Nabla lists and completes a command, it
/// never reads the file behind it. An entry with no name cannot be completed or
/// run, so it is skipped instead of showing a row that does nothing.
pub(super) fn session_commands_from_response(
    data: Option<&serde_json::Value>,
) -> Vec<SessionCommand> {
    let Some(commands) = data
        .and_then(|value| value.get("commands"))
        .and_then(serde_json::Value::as_array)
    else {
        return Vec::new();
    };
    commands
        .iter()
        .filter_map(|command| {
            let name = command.get("name")?.as_str()?.trim();
            if name.is_empty() {
                return None;
            }
            Some(SessionCommand {
                name: name.to_string(),
                // A blank description is pi saying nothing, not a subtitle.
                description: command
                    .get("description")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(str::to_string),
                source: command
                    .get("source")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            })
        })
        .collect()
}

/// S2: the levels this session's model accepts, asked of the child that owns the
/// model. A session with no process is an error: an empty list would claim the
/// model supports nothing.
pub(super) fn session_thinking_levels_for(
    runtime: &ProcessManager,
    key: &str,
) -> Result<Vec<String>, String> {
    let response = runtime
        .send(key, "get_available_thinking_levels", serde_json::Map::new())
        .map_err(display_err)?;
    if !response.success {
        return Err(response
            .error
            .unwrap_or_else(|| "pi refused the thinking levels query".to_string()));
    }
    Ok(thinking_levels_from_response(response.data.as_ref()))
}

/// S3: the commands the session offers. Same stance as the levels above: the
/// child is the only thing that knows, and a failed query is an error instead of
/// an empty list that reads as "this session has no commands".
pub(super) fn session_commands_for(
    runtime: &ProcessManager,
    key: &str,
) -> Result<Vec<SessionCommand>, String> {
    let response = runtime
        .send(key, "get_commands", serde_json::Map::new())
        .map_err(display_err)?;
    if !response.success {
        return Err(response
            .error
            .unwrap_or_else(|| "pi refused the commands query".to_string()));
    }
    Ok(session_commands_from_response(response.data.as_ref()))
}

/// S2: applies one level to the live child and keeps it as the new default.
///
/// The live half comes first and is a no-op when the session has no process: in
/// that case the persisted default IS the change (the next spawn passes it as
/// `--thinking`), and refusing the write would make the selector useless while pi
/// boots. A child that is live but rejects the request fails the whole call and
/// leaves the file as it was — nothing is reported as applied when it was not.
///
/// The answer is what the file now holds, so the selector renders the stored word
/// instead of its own guess; the level pi really adopted still arrives as
/// `thinking_level_changed`, because pi clamps to the model.
pub(super) fn set_thinking_level_for(
    config_dir: &Path,
    runtime: &ProcessManager,
    key: &str,
    level: &str,
) -> Result<String, String> {
    let level = crate::settings::parse_thinking_level(level).ok_or_else(|| {
        format!(
            "unknown thinking level: {level:?} (expected \"off\", \"minimal\", \"low\", \
             \"medium\", \"high\", \"xhigh\" or \"max\")"
        )
    })?;

    if let Some(snapshot) = runtime.status(key)
        && matches!(
            snapshot.status,
            RuntimeStatus::Ready | RuntimeStatus::Running
        )
    {
        let mut fields = serde_json::Map::new();
        fields.insert(
            "level".to_string(),
            serde_json::Value::String(level.to_string()),
        );
        let response = runtime
            .send(key, "set_thinking_level", fields)
            .map_err(display_err)?;
        if !response.success {
            return Err(response
                .error
                .unwrap_or_else(|| "pi refused the thinking level".to_string()));
        }
    }

    let _writer = settings::write_guard();
    let path = settings_file(config_dir);
    let mut settings = settings::load(&path).map_err(display_err)?;
    settings.thinking_level = level.to_string();
    settings::save(&path, &settings).map_err(display_err)?;
    Ok(settings.thinking_level)
}

/// S2 of `models-by-provider.md`: the levels the session's model accepts, for the
/// effort selector. Proxied from `get_available_thinking_levels`, so a model
/// without reasoning support
/// answers exactly the levels pi says it has (for most, just `off`).
#[tauri::command]
pub fn session_thinking_levels(
    state: State<'_, AppState>,
    workspace_id: i64,
    session_id: i64,
) -> Result<Vec<String>, String> {
    let row = ensure_session_in_workspace(&state.store, workspace_id, session_id)?;
    let key = session_id.to_string();
    let pair = resolve_session_model_pair(&state.store, &state.config_dir, &row)?;
    if let Some(agent_id) = crate::acp::catalog::acp_agent_id(&pair.provider) {
        if let Some(live_levels) = state.acp.thinking_levels_for_session(&key) {
            return Ok(live_levels);
        }
        return Ok(crate::acp::catalog::thinking_levels_for(
            &state.data_dir,
            agent_id,
            &pair.model,
        ));
    }
    session_thinking_levels_for(&state.runtime, &key)
}

/// S2: the human's new effort. Applied to the live session without a respawn,
/// and persisted so the NEXT session starts there too. An unknown word is
/// rejected before anything is written or sent.
#[tauri::command]
pub fn set_session_thinking_level(
    state: State<'_, AppState>,
    workspace_id: i64,
    session_id: i64,
    level: String,
) -> Result<String, String> {
    let row = ensure_session_in_workspace(&state.store, workspace_id, session_id)?;
    let key = session_id.to_string();
    let pair = resolve_session_model_pair(&state.store, &state.config_dir, &row)?;
    if let Some(agent_id) = crate::acp::catalog::acp_agent_id(&pair.provider).map(str::to_string) {
        let normalized = level.trim().to_ascii_lowercase();
        let allowed = state
            .acp
            .thinking_levels_for_session(&key)
            .unwrap_or_else(|| {
                crate::acp::catalog::thinking_levels_for(&state.data_dir, &agent_id, &pair.model)
            });
        if !allowed.is_empty() && !allowed.iter().any(|l| l == &normalized) {
            return Err(format!(
                "unsupported effort level `{normalized}` for {}",
                pair.model
            ));
        }
        let applied = if state.acp.has_session(&key) {
            // A rejected effort is not a success: the command reports it instead
            // of answering `Ok` with a level the live child never took.
            state.acp.set_effort(&key, &normalized)?
        } else {
            normalized
        };
        // Persist standard Pi levels into `settings.json`, without overwriting
        // it with ACP-only tokens such as `"default"`, `"ultra"` or `"persistent"`.
        if let Some(std_level) = crate::settings::parse_thinking_level(&applied) {
            let _writer = settings::write_guard();
            let path = settings_path(&state);
            let mut s = settings::load(&path).map_err(display_err)?;
            s.thinking_level = std_level.to_string();
            settings::save(&path, &s).map_err(display_err)?;
        }
        return Ok(applied);
    }
    set_thinking_level_for(&state.config_dir, &state.runtime, &key, &level)
}

/// S3: the commands this session offers (extension commands, prompt templates and
/// skills). Nabla only lists them: sending the text `/name` through the existing
/// prompt path is what runs one, and that is pi's own input expansion.
#[tauri::command]
pub fn session_commands(
    state: State<'_, AppState>,
    workspace_id: i64,
    session_id: i64,
) -> Result<Vec<SessionCommand>, String> {
    ensure_session_in_workspace(&state.store, workspace_id, session_id)?;
    session_commands_for(&state.runtime, &session_id.to_string())
}
