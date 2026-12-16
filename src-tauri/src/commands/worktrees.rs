use super::workspaces::workspace_by_id;
use super::{AppState, display_err};
use crate::store::Workspace;
use std::path::Path;
use tauri::State;

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeCreateResult {
    pub worktree: crate::worktrees::GitWorktreeInfo,
    pub workspace: Workspace,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRemoveResult {
    pub removed_path: String,
    pub docker_stopped: bool,
    pub docker_note: Option<String>,
    pub removed_workspace_id: Option<i64>,
}

/// Lists git worktrees associated with `workspace_id`.
#[tauri::command]
pub async fn worktree_list(
    state: State<'_, AppState>,
    workspace_id: i64,
) -> Result<crate::worktrees::WorktreeListResult, String> {
    let store = state.store.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let ws = workspace_by_id(&store, workspace_id)?;
        crate::worktrees::list_worktrees(Path::new(&ws.path))
    })
    .await
    .map_err(|err| format!("worktree list task failed: {err}"))?
}

/// Creates a new git worktree in `../<repo>-worktrees/<branch-slug>` and
/// registers it as a workspace in Nabla's store.
#[tauri::command]
pub async fn worktree_create(
    state: State<'_, AppState>,
    workspace_id: i64,
    branch: String,
    base_ref: Option<String>,
) -> Result<WorktreeCreateResult, String> {
    let store = state.store.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let parent = workspace_by_id(&store, workspace_id)?;
        let wt = crate::worktrees::create_worktree(
            Path::new(&parent.path),
            &branch,
            base_ref.as_deref(),
        )?;
        let repo_label = crate::worktrees::list_worktrees(Path::new(&parent.path))
            .ok()
            .and_then(|l| l.repo_name)
            .unwrap_or_else(|| parent.name.clone());
        let branch_label = wt.branch.as_deref().unwrap_or(branch.trim());
        let display_name = format!("{repo_label} · {branch_label}");

        let workspace = match store.add_workspace(&wt.path, Some(&display_name)) {
            Ok(created) => created,
            Err(_) => store
                .list_workspaces()
                .map_err(display_err)?
                .into_iter()
                .find(|w| w.path == wt.path)
                .ok_or_else(|| format!("Failed to register worktree workspace `{}`", wt.path))?,
        };
        Ok(WorktreeCreateResult {
            worktree: wt,
            workspace,
        })
    })
    .await
    .map_err(|err| format!("worktree create task failed: {err}"))?
}

/// Removes a linked git worktree, optionally stopping its Docker Compose stack
/// first, and deletes its registered workspace row from Nabla if present.
#[tauri::command]
pub async fn worktree_remove(
    state: State<'_, AppState>,
    workspace_id: i64,
    worktree_path: String,
    stop_docker: bool,
    force: bool,
) -> Result<WorktreeRemoveResult, String> {
    let store = state.store.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let parent = workspace_by_id(&store, workspace_id)?;
        let outcome = crate::worktrees::remove_worktree(
            Path::new(&parent.path),
            Path::new(&worktree_path),
            stop_docker,
            force,
        )?;

        let removed_workspace_id = store
            .list_workspaces()
            .ok()
            .and_then(|list| {
                list.into_iter()
                    .find(|w| w.path == outcome.removed_path || w.path == worktree_path)
            })
            .map(|ws| {
                let _ = store.remove_workspace(ws.id);
                ws.id
            });

        Ok(WorktreeRemoveResult {
            removed_path: outcome.removed_path,
            docker_stopped: outcome.docker_stopped,
            docker_note: outcome.docker_note,
            removed_workspace_id,
        })
    })
    .await
    .map_err(|err| format!("worktree remove task failed: {err}"))?
}
