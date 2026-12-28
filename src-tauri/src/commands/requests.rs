//! Resolving a navigation ticket only attaches to the exact live question.
//! No launch, question answer, or change of permissions crosses this path.
use super::{AppState, display_err, workspaces::workspace_by_id};
use crate::requests::{Entry, Inbox};
use crate::rpc::{AgentEvent, RuntimeStatus};
use crate::store::{SessionRow, Workspace};
use crate::tasks::Service;
use serde::Serialize;
use tauri::State;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingRequest {
    ticket: String,
    workspace_name: String,
    session_title: Option<String>,
    session_id: String,
    is_task: bool,
    permission: bool,
    title: String,
    expires_at: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviewSession {
    session: SessionRow,
    workspace: Workspace,
    question: AgentEvent,
}

fn resolve(state: &AppState, tasks: &Service, entry: &Entry) -> Option<(SessionRow, Option<i64>)> {
    let row = state.store.session_by_id(entry.session).ok()??;
    if row.parent_session_id.is_some() {
        return None;
    }
    let deadline = if row.is_task() {
        Some(
            tasks
                .as_ref()
                .ok()?
                .response_deadline(entry.session, &entry.request)?,
        )
    } else {
        let key = entry.session.to_string();
        if !state.acp.has_session(&key)
            && !state
                .runtime
                .status(&key)
                .is_some_and(|s| matches!(s.status, RuntimeStatus::Ready | RuntimeStatus::Running))
        {
            return None;
        }
        None
    };
    Some((row, deadline))
}

#[tauri::command]
pub(crate) async fn list_pending_requests(
    state: State<'_, AppState>,
    tasks: State<'_, Service>,
    inbox: State<'_, Inbox>,
) -> Result<Vec<PendingRequest>, String> {
    let entries = inbox.lock().entries();
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let workspaces = state.store.list_workspaces().map_err(display_err)?;
    let mut pending = Vec::new();
    for entry in entries {
        let Some((row, expires_at)) = resolve(&state, &tasks, &entry) else {
            continue;
        };
        let Some(workspace) = workspaces.iter().find(|w| w.id == row.workspace_id) else {
            continue;
        };
        if let AgentEvent::ExtensionUiRequest { title, method, .. } = entry.question {
            pending.push(PendingRequest {
                ticket: entry.ticket,
                workspace_name: workspace.name.clone(),
                is_task: row.is_task(),
                session_title: row.title,
                session_id: row.id.to_string(),
                permission: method == "confirm" || method == "local_admin",
                title: title.unwrap_or_default().chars().take(180).collect(),
                expires_at,
            });
        }
    }
    Ok(pending)
}

#[tauri::command]
pub(crate) fn take_request_review(inbox: State<'_, Inbox>) -> Option<String> {
    inbox.lock().take_review()
}

#[tauri::command]
pub(crate) async fn review_session(
    state: State<'_, AppState>,
    tasks: State<'_, Service>,
    inbox: State<'_, Inbox>,
    ticket: String,
) -> Result<Option<ReviewSession>, String> {
    let Some(entry) = inbox.lock().lookup(&ticket).cloned() else {
        return Ok(None);
    };
    let Some((session, _)) = resolve(&state, &tasks, &entry) else {
        return Ok(None);
    };
    let workspace = workspace_by_id(&state.store, session.workspace_id)?;
    if inbox.lock().lookup(&ticket).is_none() {
        return Ok(None);
    }
    Ok(Some(ReviewSession {
        session,
        workspace,
        question: entry.question,
    }))
}
