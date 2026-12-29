//! Read-only snapshot → explicit optional Pi summary → human-reviewed fork.
//! No operation here starts, switches, stops or compacts the source process.
use super::{
    AppState, display_err,
    session_index::{SESSIONS_DIR, ensure_session_in_workspace, now_iso},
    workspaces::workspace_by_id,
};
use crate::{
    acp::transcript,
    file_revision::file_revision,
    store::{SessionModelPair, SessionNew, SessionRow, Store},
};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};
use tauri::State;

mod helper;
pub(crate) use helper::Jobs;
use helper::{ForkPreview, Helper, SummaryRequest};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ForkDraft {
    workspace_id: i64,
    source_id: i64,
    revision: String,
    title: String,
    summary: String,
    provider: String,
    model_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ForkOrigin {
    source: Option<SessionRow>,
    summary: String,
}

fn revision(data: &Path, row: &SessionRow) -> Result<String, String> {
    let path = Path::new(&row.pi_session_path);
    if row.is_task()
        || row.parent_session_id.is_some()
        || path.parent() != Some(data.join(SESSIONS_DIR).as_path())
        || path.extension().is_none_or(|s| s != "jsonl")
    {
        return Err("invalidSource".into());
    }
    let meta = path.symlink_metadata().map_err(|_| "emptySource")?;
    if !meta.is_file() || meta.is_symlink() || meta.len() == 0 {
        return Err("emptySource".into());
    }
    file_revision(&meta).ok_or_else(|| "unavailable".into())
}

fn checked_source(
    store: &Store,
    data: &Path,
    workspace: i64,
    id: i64,
    expected: &str,
) -> Result<SessionRow, String> {
    let source = ensure_session_in_workspace(store, workspace, id).map_err(|_| "invalidSource")?;
    if revision(data, &source)? != expected {
        return Err("changed".into());
    }
    Ok(source)
}

fn create(store: &Store, data: &Path, draft: &ForkDraft) -> Result<SessionRow, String> {
    let source = checked_source(
        store,
        data,
        draft.workspace_id,
        draft.source_id,
        &draft.revision,
    )?;
    let workspace = workspace_by_id(store, draft.workspace_id).map_err(|_| "invalidSource")?;
    let title = draft.title.trim();
    let summary = draft.summary.trim();
    if title.is_empty()
        || title.chars().count() > 120
        || title.chars().any(char::is_control)
        || summary.is_empty()
        || summary.encode_utf16().count() > 12_000
        || summary.contains('\0')
    {
        return Err("invalidDraft".into());
    }
    let pair = SessionModelPair {
        provider: draft.provider.clone(),
        model: draft.model_id.clone(),
    };
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|_| "unavailable")?;
    let path = data.join(SESSIONS_DIR).join(format!(
        "{}-fork-{:032x}.jsonl",
        workspace.id,
        u128::from_le_bytes(random)
    ));
    let stamp = now_iso();
    let row = SessionNew {
        workspace_id: workspace.id,
        pi_session_path: path.to_str().ok_or("unavailable")?.to_owned(),
        title: Some(title.to_owned()),
        model: None,
        started_at: stamp.clone(),
        updated_at: stamp,
    };
    transcript::fork::seed(
        &path,
        &workspace.path,
        &source.pi_session_path,
        title,
        summary,
        &pair.provider,
        &pair.model,
    )
    .map_err(|_| "unavailable")?;
    let result =
        checked_source(store, data, workspace.id, source.id, &draft.revision).and_then(|_| {
            store
                .insert_fork(&source, &row, &pair)
                .map_err(|_| "unavailable".to_owned())
        });
    if result.is_err() {
        let _ = fs::remove_file(&path);
    }
    result
}

fn origin_info(store: &Store, data: &Path, row: &SessionRow) -> Result<ForkOrigin, String> {
    revision(data, row)?;
    let (parent, summary) =
        transcript::fork::read(Path::new(&row.pi_session_path)).ok_or("invalidSource")?;
    let source = store
        .fork_source(row.workspace_id, &parent)
        .map_err(display_err)?
        .filter(|s| s.id != row.id && revision(data, s).is_ok());
    Ok(ForkOrigin { source, summary })
}

fn local(webview: &tauri::Webview) -> Result<(), String> {
    if webview.label() != "main" {
        return Err("invalidSource".into());
    }
    Ok(())
}

/// Consult the same catalogue as the composer again at use time, not just
/// when the dialog opened. A stale selection never falls back to another model.
fn require_model(
    state: State<'_, AppState>,
    provider: &str,
    model: &str,
    summary: bool,
) -> Result<(), String> {
    if !(summary && provider.starts_with("acp:"))
        && super::list_provider_models(state)?.iter().any(|g| {
            g.provider == provider
                && g.models
                    .iter()
                    .any(|m| m.id == model && m.enabled && !m.hidden)
        })
    {
        Ok(())
    } else {
        Err("modelUnavailable".into())
    }
}

#[tauri::command]
pub(crate) async fn preview_fork(
    webview: tauri::Webview,
    state: State<'_, AppState>,
    jobs: State<'_, Jobs>,
    workspace_id: i64,
    source_id: i64,
    request_id: String,
) -> Result<ForkPreview, String> {
    local(&webview)?;
    let helper = Helper::new(&state);
    let cancel = jobs.begin(&request_id)?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        helper.preview(workspace_id, source_id, &cancel)
    })
    .await;
    jobs.finish(&request_id);
    result.map_err(|_| "unavailable")?
}

#[tauri::command]
pub(crate) async fn summarize_fork(
    webview: tauri::Webview,
    state: State<'_, AppState>,
    jobs: State<'_, Jobs>,
    input: SummaryRequest,
    request_id: String,
) -> Result<String, String> {
    local(&webview)?;
    let cancel = jobs.begin(&request_id)?;
    let helper = Helper::new(&state);
    if let Err(error) = require_model(state, &input.provider, &input.model_id, true) {
        jobs.finish(&request_id);
        return Err(error);
    }
    let result =
        tauri::async_runtime::spawn_blocking(move || helper.summarize(input, &cancel)).await;
    jobs.finish(&request_id);
    result.map_err(|_| "summaryFailed")?
}

#[tauri::command]
pub(crate) fn cancel_fork(
    webview: tauri::Webview,
    jobs: State<'_, Jobs>,
    request_id: String,
) -> Result<(), String> {
    local(&webview)?;
    jobs.cancel(&request_id);
    Ok(())
}

#[tauri::command]
pub(crate) async fn create_fork(
    webview: tauri::Webview,
    state: State<'_, AppState>,
    draft: ForkDraft,
) -> Result<SessionRow, String> {
    local(&webview)?;
    require_model(state.clone(), &draft.provider, &draft.model_id, false)?;
    let (store, data) = (state.store.clone(), state.data_dir.clone());
    tauri::async_runtime::spawn_blocking(move || create(&store, &data, &draft))
        .await
        .map_err(|_| "unavailable")?
}

#[tauri::command]
pub(crate) async fn fork_origin(
    webview: tauri::Webview,
    state: State<'_, AppState>,
    workspace_id: i64,
    session_id: i64,
) -> Result<ForkOrigin, String> {
    local(&webview)?;
    let row = ensure_session_in_workspace(&state.store, workspace_id, session_id)?;
    origin_info(&state.store, &state.data_dir, &row)
}

#[cfg(test)]
mod tests;
