use super::{AppState, display_err};
use tauri::State;

/// Lists local `.md` prompt skills from `<config_dir>/skills/` and (when a
/// workspace is active) `<workspace>/.nabla/skills/`.
#[tauri::command]
pub fn list_skills(
    state: State<'_, AppState>,
    workspace_id: Option<i64>,
) -> Result<Vec<crate::skills::SkillEntry>, String> {
    let ws_path = match workspace_id {
        Some(id) => state
            .store
            .list_workspaces()
            .map_err(display_err)?
            .into_iter()
            .find(|w| w.id == id)
            .map(|w| std::path::PathBuf::from(w.path)),
        None => None,
    };
    Ok(crate::skills::list_skills(
        &state.config_dir,
        ws_path.as_deref(),
    ))
}

/// Saves or updates a global `.md` prompt skill in `<config_dir>/skills/`.
#[tauri::command]
pub fn save_skill(
    state: State<'_, AppState>,
    name: String,
    description: String,
    prompt: String,
) -> Result<crate::skills::SkillEntry, String> {
    crate::skills::save_skill(&state.config_dir, &name, &description, &prompt)
}

/// Deletes a global `.md` prompt skill from `<config_dir>/skills/`.
#[tauri::command]
pub fn delete_skill(state: State<'_, AppState>, name: String) -> Result<bool, String> {
    crate::skills::delete_skill(&state.config_dir, &name)
}
