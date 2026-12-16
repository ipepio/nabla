use super::AppState;
use tauri::State;

/// Lists or FTS5-searches persistent agent memories from `<data_dir>/memory.db`.
#[tauri::command]
pub fn memory_list(
    state: State<'_, AppState>,
    query: Option<String>,
    scope: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<crate::memory::MemoryEntry>, String> {
    state
        .memory
        .search(query.as_deref(), scope.as_deref(), limit.unwrap_or(50))
}

/// Saves or updates a persistent agent memory in `<data_dir>/memory.db`.
#[tauri::command]
pub fn memory_save(
    state: State<'_, AppState>,
    title: String,
    content: String,
    kind: Option<String>,
    tags: Option<String>,
    scope: Option<String>,
) -> Result<crate::memory::MemoryEntry, String> {
    state.memory.save(
        &title,
        &content,
        kind.as_deref(),
        tags.as_deref(),
        scope.as_deref(),
    )
}

/// Deletes a single persistent agent memory by id.
#[tauri::command]
pub fn memory_delete(state: State<'_, AppState>, id: i64) -> Result<bool, String> {
    state.memory.delete(id)
}

/// Clears persistent agent memories (all, or filtered by scope).
#[tauri::command]
pub fn memory_clear(state: State<'_, AppState>, scope: Option<String>) -> Result<usize, String> {
    state.memory.clear(scope.as_deref())
}
