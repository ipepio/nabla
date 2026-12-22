//! Task IPC is workspace-scoped. The webview never supplies a transcript or workspace path.
use crate::store::SessionRow;
use crate::tasks::model::{Definition, Draft, Run};
use crate::tasks::schedule::Schedule;
use crate::tasks::{Host, Service, Snapshot};
use std::sync::Arc;
use tauri::State;

pub(super) fn host(service: &Service) -> Result<&Arc<Host>, String> {
    service.as_ref().map_err(Clone::clone)
}

#[tauri::command]
pub(crate) fn get_task_desktop(
    app: tauri::AppHandle,
) -> Result<crate::tasks::desktop::TaskDesktop, String> {
    crate::tasks::desktop::get_task_desktop(app)
}

#[tauri::command]
pub(crate) fn set_task_desktop(
    app: tauri::AppHandle,
    resident: bool,
    login: bool,
) -> Result<crate::tasks::desktop::TaskDesktop, String> {
    crate::tasks::desktop::set_task_desktop(app, resident, login)
}

#[tauri::command]
pub(crate) async fn list_tasks(
    service: State<'_, Service>,
    workspace_id: i64,
) -> Result<Snapshot, String> {
    host(&service)?.snapshot(workspace_id)
}

#[tauri::command]
pub(crate) async fn save_task(
    service: State<'_, Service>,
    workspace_id: i64,
    id: Option<String>,
    revision: Option<u64>,
    draft: Draft,
) -> Result<Definition, String> {
    host(&service)?.save(workspace_id, id.as_deref(), revision, draft)
}

#[tauri::command]
pub(crate) async fn pause_task(
    service: State<'_, Service>,
    workspace_id: i64,
    id: String,
    revision: u64,
    paused: bool,
) -> Result<(), String> {
    host(&service)?.change(workspace_id, &id, revision, Some(paused))
}

#[tauri::command]
pub(crate) async fn delete_task(
    service: State<'_, Service>,
    workspace_id: i64,
    id: String,
    revision: u64,
) -> Result<(), String> {
    host(&service)?.change(workspace_id, &id, revision, None)
}

#[tauri::command]
pub(crate) async fn run_task(
    service: State<'_, Service>,
    workspace_id: i64,
    id: String,
    revision: u64,
    request_id: String,
    due_at: Option<i64>,
) -> Result<Run, String> {
    host(&service)?.start(workspace_id, &id, revision, &request_id, due_at, false)
}

#[tauri::command]
pub(crate) async fn dismiss_task(
    service: State<'_, Service>,
    workspace_id: i64,
    id: String,
    due_at: i64,
) -> Result<(), String> {
    host(&service)?.dismiss(workspace_id, &id, due_at)
}

#[tauri::command]
pub(crate) async fn end_task(
    service: State<'_, Service>,
    workspace_id: i64,
    run_id: String,
    cancel: bool,
) -> Result<(), String> {
    let host = host(&service)?.clone();
    tauri::async_runtime::spawn_blocking(move || host.end(workspace_id, &run_id, cancel))
        .await
        .map_err(super::display_err)?
}

#[tauri::command]
pub(crate) async fn suspend_tasks(
    service: State<'_, Service>,
    suspended: bool,
) -> Result<(), String> {
    host(&service)?.suspend(suspended)
}

#[tauri::command]
pub(crate) fn preview_schedule(schedule: Schedule) -> Result<Vec<i64>, String> {
    schedule.next(jiff::Timestamp::now().as_second(), 3)
}

#[tauri::command]
pub(crate) async fn task_artifact(
    service: State<'_, Service>,
    workspace_id: i64,
    run_id: String,
) -> Result<bool, String> {
    let run = host(&service)?.run(workspace_id, &run_id)?;
    Ok(run.task.draft.required_file.is_some() && crate::tasks::artifact(&run))
}

/// Only the exact last persisted answer can be exported. A stale preview or a
/// workspace switch must never turn this into an arbitrary file-write command.
#[tauri::command]
pub(crate) async fn export_task_output(
    service: State<'_, Service>,
    state: State<'_, super::AppState>,
    workspace_id: i64,
    run_id: String,
    text: String,
) -> Result<String, String> {
    let run = host(&service)?.run(workspace_id, &run_id)?;
    if run.status != crate::tasks::model::Status::Completed {
        return Err("Only a completed run can be exported".into());
    }
    let session_id = run.session_id.ok_or("Task has no transcript")?;
    let path = run.session_path(&state.data_dir);
    let store = state.store.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let row =
            super::session_index::ensure_session_in_workspace(&store, workspace_id, session_id)?;
        if std::path::Path::new(&row.pi_session_path) != path {
            return Err("Task session binding changed".into());
        }
        let messages = super::transcript::session_transcript_for(&store, &session_id.to_string())?;
        let last = messages.iter().rev().find(|m| m.role == "assistant");
        if last.map(|m| &m.text) != Some(&text) {
            return Err("Output changed; reopen the preview before exporting".into());
        }
        crate::tasks::isolated::export(
            std::path::Path::new(&run.task.workspace_path),
            &run.id,
            &text,
        )
    })
    .await
    .map_err(super::display_err)?
}

#[tauri::command]
pub(crate) fn task_attention(
    service: State<'_, Service>,
) -> Result<Vec<(Run, Vec<crate::rpc::AgentEvent>)>, String> {
    host(&service)?.attention()
}

#[tauri::command]
pub(crate) async fn task_session(
    service: State<'_, Service>,
    workspace_id: i64,
    run_id: String,
) -> Result<SessionRow, String> {
    host(&service)?.chat(workspace_id, &run_id)
}
