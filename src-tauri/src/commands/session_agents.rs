//! Local desktop only. The session can narrow the global profile set, but can
//! never supply tool names, role instructions, global grants or a file path.
use super::{AppState, display_err, session_index::ensure_session_in_workspace};
use crate::agents::{
    self, AgentsConfig,
    session::{self, Overrides},
};
use crate::store::Store;
use std::path::{Path, PathBuf};
use tauri::State;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionAgents {
    global: AgentsConfig,
    overrides: Overrides,
    invalid: bool,
}

fn parent(store: &Store, workspace: i64, id: i64) -> Result<PathBuf, String> {
    let row = ensure_session_in_workspace(store, workspace, id)?;
    if row.is_task() {
        return Err("Tasks cannot delegate".into());
    }
    Ok(row.pi_session_path.into())
}

fn snapshot(data: &Path, file: &Path) -> Result<SessionAgents, String> {
    let mut global = agents::load(&agents::config_path(data)).map_err(display_err)?;
    global.profiles = global.stored_or_default().to_vec();
    let result = session::read(data, file);
    // Never paint a broken restriction as inheritance. The user can explicitly
    // reset this file even when the previous contents could not be decoded.
    Ok(SessionAgents {
        global,
        invalid: result.is_err(),
        overrides: result.unwrap_or_else(|_| Overrides {
            disabled: true,
            ..Default::default()
        }),
    })
}

fn validate_changes(
    view: &SessionAgents,
    change: &Overrides,
    available: impl Fn(&str) -> bool,
) -> Result<(), String> {
    for item in &change.profiles {
        let old = view.overrides.for_name(&item.name);
        if old == Some(item) {
            continue;
        }
        if !view.global.enabled
            || !view
                .global
                .enabled_profiles()
                .any(|p| p.name.trim().to_lowercase() == item.name.to_lowercase())
        {
            return Err("The global profile is disabled or no longer exists".into());
        }
        if let Some(model) = &item.model
            && old.and_then(|p| p.model.as_ref()) != Some(model)
            && !available(model)
        {
            return Err("The selected Pi model is unavailable".into());
        }
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn get_session_agents(
    webview: tauri::Webview,
    state: State<'_, AppState>,
    workspace_id: i64,
    session_id: i64,
) -> Result<SessionAgents, String> {
    if webview.label() != "main" {
        return Err("Local desktop only".into());
    }
    let file = parent(&state.store, workspace_id, session_id)?;
    snapshot(&state.data_dir, &file)
}

#[tauri::command]
pub(crate) async fn save_session_agents(
    webview: tauri::Webview,
    state: State<'_, AppState>,
    workspace_id: i64,
    session_id: i64,
    mut overrides: Overrides,
) -> Result<SessionAgents, String> {
    if webview.label() != "main" {
        return Err("Local desktop only".into());
    }
    let _writer = crate::settings::write_guard();
    let file = parent(&state.store, workspace_id, session_id)?;
    let old = snapshot(&state.data_dir, &file)?;
    overrides.normalize()?;
    let models = if overrides.profiles.iter().any(|item| {
        item.model.is_some()
            && old
                .overrides
                .for_name(&item.name)
                .and_then(|p| p.model.as_ref())
                != item.model.as_ref()
    }) {
        super::list_provider_models(state.clone())?
    } else {
        Vec::new()
    };
    validate_changes(&old, &overrides, |pair| {
        models.iter().any(|g| {
            g.models
                .iter()
                .any(|m| m.enabled && !m.hidden && format!("{}/{}", g.provider, m.id) == pair)
        })
    })?;
    session::write(&state.data_dir, &file, &overrides)?;
    snapshot(&state.data_dir, &file)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_can_only_select_an_available_pi_model_of_an_enabled_profile() {
        let global = AgentsConfig {
            enabled: true,
            ..Default::default()
        };
        let view = SessionAgents {
            global,
            invalid: false,
            overrides: Overrides::default(),
        };
        let mut delta:Overrides=serde_json::from_value(serde_json::json!({"disabled":false,"profiles":[{"name":"Worker","disabled":false,"model":"p/m","effort":"low"}]})).unwrap();
        assert!(validate_changes(&view, &delta, |_| false).is_err());
        assert!(validate_changes(&view, &delta, |m| m == "p/m").is_ok());
        delta.profiles[0].name = "not-enabled".into();
        assert!(validate_changes(&view, &delta, |_| true).is_err());
    }
}
