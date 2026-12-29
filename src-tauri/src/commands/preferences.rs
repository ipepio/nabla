use super::{AppState, display_err, settings_file, settings_path};
use crate::settings;
use crate::settings::{PermissionMode, Settings};
use std::path::{Path, PathBuf};
use tauri::State;
use tauri_plugin_opener::OpenerExt;

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Result<Settings, String> {
    settings::load(&settings_path(&state)).map_err(display_err)
}

// ── subagent profiles seam (S1, S3, S6 of `agent-profiles.md`) ──────────────

/// S1: the profile store is Nabla's, beside `settings.json` and
/// `permissions.json`, never a file inside the project.
fn agents_path(state: &AppState) -> PathBuf {
    crate::agents::config_path(&state.data_dir)
}

/// S1/S3: the profiles as the file holds them. A missing file is the off state
/// (master switch off, no profiles), so a fresh install opens the dialog on
/// nothing enabled instead of on an error.
#[tauri::command]
pub fn get_agents_config(
    state: State<'_, AppState>,
) -> Result<crate::agents::AgentsConfig, String> {
    crate::agents::load(&agents_path(&state)).map_err(display_err)
}

/// S1/S6: validates and writes the profiles atomically, then answers what the
/// file actually holds — the same contract `save_settings` honours, so the
/// dialog renders the persisted shape instead of its own guess.
#[tauri::command]
pub fn save_agents_config(
    state: State<'_, AppState>,
    config: crate::agents::AgentsConfig,
) -> Result<crate::agents::AgentsConfig, String> {
    // Serialize global edits with validation of per-chat overrides.
    let _writer = settings::write_guard();
    let path = agents_path(&state);
    crate::agents::save(&path, &config).map_err(display_err)?;
    crate::agents::load(&path).map_err(display_err)
}

pub(crate) fn apply_native_window_theme(app: &tauri::AppHandle, theme: &str) {
    #[cfg(target_os = "linux")]
    crate::privilege::appearance::apply(app, theme);
    let target = match theme.trim().to_ascii_lowercase().as_str() {
        "light" => Some(tauri::Theme::Light),
        "dark" => Some(tauri::Theme::Dark),
        _ => None,
    };
    if let Some(window) = tauri::Manager::get_window(app, crate::embed::MAIN_WINDOW_LABEL) {
        let _ = window.set_theme(target);
    }
}

#[tauri::command]
pub fn save_settings(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    settings: Settings,
) -> Result<Settings, String> {
    let saved = save_preferences(&settings_path(&state), &state.data_dir, settings)?;
    apply_native_window_theme(&app, &saved.theme);
    Ok(saved)
}

fn save_preferences(path: &Path, data_dir: &Path, mut payload: Settings) -> Result<Settings, String> {
    // Only the explicit permission command can change the mode. Model and
    // theme saves can carry a snapshot taken before the human changed it.
    let _writer = settings::write_guard();
    payload.permission_mode = settings::load(path).map_err(display_err)?.permission_mode;
    settings::save(path, &payload).map_err(display_err)?;
    settings::write_permission_projection(data_dir, payload.mode(), &payload.theme)
        .map_err(display_err)?;
    settings::write_compaction_projection(data_dir, &payload).map_err(display_err)?;
    Ok(payload)
}

#[cfg(test)]
#[test]
fn stale_model_save_cannot_change_tool_permissions() {
    let dir = super::tests::TempSeedDir::new("stale-mode");
    let root = &dir.home();
    let path = settings_file(root);
    for (before, after) in [("read", "yolo"), ("yolo", "read")] {
        set_permission_mode_for(root, root, before).unwrap();
        let mut stale = settings::load(&path).unwrap();
        stale.model = "new-model".into();
        set_permission_mode_for(root, root, after).unwrap();
        let saved = save_preferences(&path, root, stale).unwrap();
        assert_eq!(saved.model, "new-model");
        assert_eq!(saved.permission_mode, after);
        assert_eq!(permission_mode_for(root).unwrap(), after);
        let raw = std::fs::read_to_string(settings::permissions_projection_path(root)).unwrap();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&raw).unwrap()["mode"], after);
    }
}

#[cfg(test)]
#[test]
fn permission_mismatch_and_failed_projection_never_claim_success() {
    let dir = super::tests::TempSeedDir::new("mode-mismatch");
    let root = &dir.home();
    set_permission_mode_for(root, root, "read").unwrap();
    assert_eq!(effective_permission_mode(root, root).unwrap(), "read");
    // A regular file in place of the data directory makes projection impossible.
    assert!(set_permission_mode_for(root, &settings_file(root), "yolo").is_err());
    assert_eq!(effective_permission_mode(root, root).unwrap(), "read");
    settings::write_permission_projection(root, PermissionMode::Yolo, "dark").unwrap();
    assert!(effective_permission_mode(root, root).is_err());
}

#[cfg(test)]
#[test]
fn saving_settings_projects_the_compaction_model_and_clearing_it_writes_null() {
    let dir = super::tests::TempSeedDir::new("compaction-model-save");
    let root = &dir.home();
    let path = settings_file(root);
    let mut payload = Settings {
        compaction_model: Some(" nan / deepseek-v4-flash ".to_string()),
        ..Settings::default()
    };
    save_preferences(&path, root, payload.clone()).unwrap();
    let raw = std::fs::read_to_string(settings::compaction_projection_path(root)).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&raw).unwrap()["model"],
        "nan/deepseek-v4-flash"
    );
    assert_eq!(
        settings::load(&path).unwrap().compaction_model.as_deref(),
        Some(" nan / deepseek-v4-flash "),
        "settings.json keeps the human-edited value"
    );

    payload.compaction_model = None;
    save_preferences(&path, root, payload).unwrap();
    let raw = std::fs::read_to_string(settings::compaction_projection_path(root)).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&raw).unwrap()["model"],
        serde_json::Value::Null
    );
}

#[cfg(test)]
#[test]
fn sync_compaction_projection_reads_the_store_and_clears_stale_selection() {
    let dir = super::tests::TempSeedDir::new("compaction-model-sync");
    let config_dir = dir.home();
    let data_dir = dir.home().join("data");
    let path = settings_file(&config_dir);
    settings::save(
        &path,
        &Settings {
            compaction_model: Some("nan/deepseek-v4-flash".to_string()),
            ..Settings::default()
        },
    )
    .unwrap();
    sync_compaction_projection(&config_dir, &data_dir).unwrap();
    let raw = std::fs::read_to_string(settings::compaction_projection_path(&data_dir)).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&raw).unwrap()["model"],
        "nan/deepseek-v4-flash"
    );

    std::fs::write(&path, "{ not json").unwrap();
    assert!(sync_compaction_projection(&config_dir, &data_dir).is_err());
    let raw = std::fs::read_to_string(settings::compaction_projection_path(&data_dir)).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&raw).unwrap()["model"],
        serde_json::Value::Null,
        "a broken settings file must not leave an old compaction model active"
    );
}

// ── permission modes seam (S1-S6 of `permission-modes.md`) ─────────────────

/// S1/S2: the mode the app is in, read from `settings.json`. An absent key (a
/// file written before this preference existed) or a value this build does not
/// know answers `write`, the fail-safe default of S6.
pub(super) fn permission_mode_for(config_dir: &Path) -> Result<String, String> {
    let settings = settings::load(&settings_file(config_dir)).map_err(display_err)?;
    Ok(settings.mode().as_str().to_string())
}

/// S1/S2: persists one mode and rewrites the projection the loaded extension
/// reads on every tool call (L4). That rewrite is what makes a change reach a
/// LIVE session: the environment was fixed at spawn and is never consulted, so
/// the next tool call already obeys the new mode without a restart.
///
/// A word that is not one of the three is rejected before anything is written:
/// guessing here would silently pick a permission level on the human's behalf.
pub(super) fn set_permission_mode_for(
    config_dir: &Path,
    data_dir: &Path,
    mode: &str,
) -> Result<String, String> {
    let parsed = PermissionMode::parse(mode).ok_or_else(|| {
        format!("unknown permission mode: {mode:?} (expected \"read\", \"write\" or \"yolo\")")
    })?;
    let _writer = settings::write_guard();
    let path = settings_file(config_dir);
    let mut settings = settings::load(&path).map_err(display_err)?;
    let previous = std::mem::replace(&mut settings.permission_mode, parsed.as_str().into());
    settings::save(&path, &settings).map_err(display_err)?;
    if let Err(error) = settings::write_permission_projection(data_dir, parsed, &settings.theme) {
        settings.permission_mode = previous;
        settings::save(&path, &settings).map_err(display_err)?;
        return Err(display_err(error));
    }
    Ok(parsed.as_str().to_string())
}

/// Writes `<data_dir>/compaction.json` from the stored preference. Called at
/// boot so an absent or broken settings file clears any old projection instead
/// of leaving a selected compaction model active in a live session.
pub fn sync_compaction_projection(config_dir: &Path, data_dir: &Path) -> Result<(), String> {
    match settings::load(&settings_file(config_dir)) {
        Ok(settings) => {
            settings::write_compaction_projection(data_dir, &settings).map_err(display_err)
        }
        Err(err) => {
            settings::write_compaction_projection(data_dir, &Settings::default())
                .map_err(display_err)?;
            Err(display_err(err))
        }
    }
}

/// L4: writes `<data_dir>/permissions.json` from whatever the settings file
/// holds. Called at boot, before any child exists, so the gate reads a real mode
/// from its very first tool call.
///
/// A settings file that does not parse still refreshes the projection, with the
/// fail-safe `write`: leaving an older — possibly `yolo` — projection behind
/// would let a broken file uncage the agent.
pub fn sync_permission_projection(
    config_dir: &Path,
    data_dir: &Path,
) -> Result<PermissionMode, String> {
    match settings::load(&settings_file(config_dir)) {
        Ok(settings) => {
            let mode = settings.mode();
            settings::write_permission_projection(data_dir, mode, &settings.theme)
                .map_err(display_err)?;
            Ok(mode)
        }
        Err(err) => {
            settings::write_permission_projection(data_dir, PermissionMode::Write, "system")
                .map_err(display_err)?;
            Err(display_err(err))
        }
    }
}

/// S1/S2: the current mode, for the chip in the chat header.
#[tauri::command]
pub fn get_permission_mode(state: State<'_, AppState>) -> Result<String, String> {
    effective_permission_mode(&state.config_dir, &state.data_dir)
}

/// Never advertise an unverified mode when the projection the engines read differs.
pub(crate) fn effective_permission_mode(config_dir: &Path, data_dir: &Path) -> Result<String, String> {
    let _writer = settings::write_guard();
    let mode = permission_mode_for(config_dir)?;
    let raw = std::fs::read(settings::permissions_projection_path(data_dir)).map_err(display_err)?;
    let projected: serde_json::Value = serde_json::from_slice(&raw).map_err(display_err)?;
    if projected["mode"].as_str() != Some(&mode) {
        return Err("The active permission mode differs from the saved preference".into());
    }
    Ok(mode)
}

/// S1/S2: the human's new mode. Persisted in `settings.json` with the existing
/// atomic write, projected for the live gate, and answered as what the file now
/// holds — so the chip renders the stored value instead of its own guess.
#[tauri::command]
pub fn set_permission_mode(state: State<'_, AppState>, mode: String) -> Result<String, String> {
    set_permission_mode_for(&state.config_dir, &state.data_dir, &mode)
}

// ── configuration file seam (S2 of `settings-dialog.md`) ────────────────────

/// S2: the absolute path of the preferences file the settings dialog shows.
/// `settings_file` stays the single resolver, so the path the UI displays is the
/// same file `get_settings`/`save_settings` read and write.
pub(super) fn config_file_path_for(config_dir: &Path) -> Result<String, String> {
    let path = settings_file(config_dir);
    // Tauri resolves the config dir absolutely; a relative one would display a
    // path that does not name the file the app opens.
    if !path.is_absolute() {
        return Err(format!("settings path is not absolute: {}", path.display()));
    }
    Ok(path.to_string_lossy().to_string())
}

/// S2: the preferences file the "Open configuration file" action targets.
#[tauri::command]
pub fn config_file_path(state: State<'_, AppState>) -> Result<String, String> {
    config_file_path_for(&state.config_dir)
}

/// S2: makes sure the preferences file exists before it is opened. A fresh
/// install has never written one, since defaults are served from memory until
/// the first save, so they are persisted through the settings module (which also
/// creates the config directory) instead of handing the system opener a missing
/// path. An existing file is never rewritten.
pub(super) fn ensure_config_file(path: &Path) -> Result<(), String> {
    let _writer = settings::write_guard();
    if path.is_file() {
        return Ok(());
    }
    settings::save(path, &Settings::default()).map_err(display_err)
}

/// S2: opens the preferences file in the system's default editor through the
/// opener plugin the app already installs. The path is resolved here, so the
/// webview never needs it to trigger the action.
#[tauri::command]
pub fn open_config_file(state: State<'_, AppState>, app: tauri::AppHandle) -> Result<(), String> {
    let path = settings_path(&state);
    ensure_config_file(&path)?;
    app.opener()
        .open_path(path.to_string_lossy().to_string(), None::<&str>)
        .map_err(|err| format!("cannot open {}: {err}", path.display()))
}
