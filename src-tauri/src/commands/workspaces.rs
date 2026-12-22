use super::{AppState, display_err};
use crate::store::{SessionRow, Store, StoreResult, Workspace};
use std::path::Path;
use tauri::State;

#[tauri::command]
pub fn list_workspaces(state: State<'_, AppState>) -> Result<Vec<Workspace>, String> {
    state.store.list_workspaces().map_err(display_err)
}

#[tauri::command]
pub fn add_workspace(
    state: State<'_, AppState>,
    path: String,
    name: Option<String>,
) -> Result<Workspace, String> {
    // A workspace is a directory on disk; indexing one that does not exist would
    // produce rows no later command could use.
    if !Path::new(&path).is_dir() {
        return Err(format!(
            "workspace path is not an existing directory: {path}"
        ));
    }
    state
        .store
        .add_workspace(&path, name.as_deref())
        .map_err(display_err)
}

/// Seeds the user's home directory as the default workspace on the first launch
/// (S9: "un workspace por default que sea ~").
///
/// Runs from the Tauri setup hook, not from a command: it must happen before the
/// webview asks for the workspace list. Idempotent by the emptiness check (later
/// launches keep whatever the human configured) and, as a second belt, by the
/// store's `path UNIQUE` constraint. Returns whether a row was created.
pub fn seed_default_workspace(store: &Store, home: &Path) -> StoreResult<bool> {
    if !store.list_workspaces()?.is_empty() {
        return Ok(false);
    }
    // `name` is omitted on purpose: the store derives it from the path.
    store.add_workspace(&home.to_string_lossy(), None)?;
    Ok(true)
}

#[tauri::command]
pub fn remove_workspace(
    state: State<'_, AppState>,
    service: State<'_, crate::tasks::Service>,
    id: i64,
) -> Result<bool, String> {
    if let Ok(host) = service.inner() {
        return host.remove_workspace(id);
    }
    state.store.remove_workspace(id).map_err(display_err)
}

/// Message for an id that is not (or no longer) indexed, shared by every command
/// that takes a workspace id so the wording never drifts.
fn unknown_workspace(workspace_id: i64) -> String {
    format!("unknown workspace: {workspace_id}")
}

/// Reads one indexed workspace. Commands that mutate a workspace answer with the
/// row they just wrote, so the UI never has to guess what the update produced.
pub(super) fn workspace_by_id(store: &Store, workspace_id: i64) -> Result<Workspace, String> {
    store
        .list_workspaces()
        .map_err(display_err)?
        .into_iter()
        .find(|workspace| workspace.id == workspace_id)
        .ok_or_else(|| unknown_workspace(workspace_id))
}

/// S8/v7: pins or unpins one space. Pinning freezes the slot it currently
/// occupies instead of moving it; returns the updated row, and an id that
/// changes no row is an error, not a silent success.
#[tauri::command]
pub fn set_workspace_pinned(
    state: State<'_, AppState>,
    workspace_id: i64,
    pinned: bool,
) -> Result<Workspace, String> {
    let changed = state
        .store
        .set_workspace_pinned(workspace_id, pinned)
        .map_err(display_err)?;
    if !changed {
        return Err(unknown_workspace(workspace_id));
    }
    workspace_by_id(&state.store, workspace_id)
}

/// v7: persists the manual order of pinned workspaces and returns the refreshed
/// workspace list so the sidebar updates from the single source of truth.
#[tauri::command]
pub fn reorder_pinned_workspaces(
    state: State<'_, AppState>,
    workspace_ids: Vec<i64>,
) -> Result<Vec<Workspace>, String> {
    state
        .store
        .reorder_pinned_workspaces(&workspace_ids)
        .map_err(display_err)?;
    state.store.list_workspaces().map_err(display_err)
}

/// S8: records that the space was just used ("Recientes"). Returns the updated
/// row; an id that changes no row is an error, not a silent success.
#[tauri::command]
pub fn touch_workspace(state: State<'_, AppState>, workspace_id: i64) -> Result<Workspace, String> {
    let changed = state
        .store
        .touch_workspace(workspace_id)
        .map_err(display_err)?;
    if !changed {
        return Err(unknown_workspace(workspace_id));
    }
    workspace_by_id(&state.store, workspace_id)
}

#[tauri::command]
pub fn list_sessions(
    state: State<'_, AppState>,
    workspace_id: i64,
) -> Result<Vec<SessionRow>, String> {
    state.store.list_sessions(workspace_id).map_err(display_err)
}

/// Renames a workspace's human-readable alias in SQLite (path stays untouched).
#[tauri::command]
pub fn rename_workspace(
    state: State<'_, AppState>,
    id: i64,
    name: String,
) -> Result<Workspace, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("workspace name cannot be empty".to_string());
    }
    state
        .store
        .rename_workspace(id, trimmed)
        .map_err(display_err)?
        .ok_or_else(|| format!("workspace {id} not found"))
}

/// Renames a session's title in the SQLite index (pi's JSONL stays untouched).
#[tauri::command]
pub fn rename_session(
    state: State<'_, AppState>,
    session_id: i64,
    title: String,
) -> Result<(), String> {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return Err("session title cannot be empty".to_string());
    }
    let updated = state
        .store
        .set_session_title(session_id, trimmed)
        .map_err(display_err)?;
    if !updated {
        return Err(format!("session {session_id} not found"));
    }
    Ok(())
}

/// Lazily refreshes the rebuildable FTS5 index from pi's JSONL files for any
/// session whose file mtime advanced, then returns full-text search hits.
#[tauri::command]
pub async fn search_sessions(
    state: State<'_, AppState>,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<crate::store::SessionSearchHit>, String> {
    let query = query.trim().to_string();
    if query.chars().count() < 2 {
        return Ok(Vec::new());
    }
    let cap = limit.unwrap_or(12).clamp(1, 30);
    let store = state.store.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let sessions = store.list_all_top_sessions().map_err(display_err)?;
        for session in sessions {
            let path = std::path::Path::new(&session.pi_session_path);
            let Ok(meta) = std::fs::metadata(path) else {
                continue;
            };
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let indexed_mtime = store
                .session_search_mtime(session.id)
                .map_err(display_err)?;
            if indexed_mtime == Some(mtime) {
                continue;
            }
            let content = extract_searchable_jsonl_text(path, session.title.as_deref());
            let _ = store.upsert_session_search(session.id, session.workspace_id, mtime, &content);
        }
        store.search_sessions(&query, cap).map_err(display_err)
    })
    .await
    .map_err(|err| format!("search task failed: {err}"))?
}

fn extract_searchable_jsonl_text(path: &std::path::Path, title: Option<&str>) -> String {
    use std::io::{BufRead, BufReader};
    let mut out = String::new();
    if let Some(t) = title {
        out.push_str(t);
        out.push('\n');
    }
    let Ok(file) = std::fs::File::open(path) else {
        return out;
    };
    let reader = BufReader::new(file);
    const MAX_INDEXED_CHARS: usize = 64_000;
    for line_res in reader.lines() {
        if out.len() >= MAX_INDEXED_CHARS {
            break;
        }
        let Ok(line) = line_res else {
            break;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        let msg = value.get("message").unwrap_or(&value);
        if let Some(text) = msg.get("text").and_then(|v| v.as_str()) {
            out.push_str(text);
            out.push('\n');
        }
        if let Some(content) = msg.get("content") {
            if let Some(s) = content.as_str() {
                out.push_str(s);
                out.push('\n');
            } else if let Some(arr) = content.as_array() {
                for block in arr {
                    if let Some(s) = block.get("text").and_then(|v| v.as_str()) {
                        out.push_str(s);
                        out.push('\n');
                    }
                }
            }
        }
    }
    out
}
