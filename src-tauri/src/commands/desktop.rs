// ── In-app GitHub Releases updater ─────────────────────────────────────────

#[tauri::command]
pub async fn check_for_update() -> Result<crate::updater::UpdateInfo, String> {
    crate::updater::check_for_update().await
}

#[tauri::command]
pub async fn install_update(
    app: tauri::AppHandle,
    info: crate::updater::UpdateInfo,
) -> Result<crate::updater::UpdateInstallResult, String> {
    crate::updater::install_update(&app, &info).await
}

/// The UI's own zoom, applied to the MAIN webview (see `zoom.rs`).
///
/// The chord, the step and the list of levels live in `src/lib/zoom.ts`; this
/// command is the native port that module prefers, and it is the only place a
/// scale factor crosses the seam. A rejected factor is a plain message the UI
/// reads, and the window keeps the zoom it had.
///
/// `get_webview_window("main")` is the app shell: the embedded browser's child
/// webviews (`embed-<n>`) are separate `Webview`s, so this call never scales a page
/// the agent drives. `set_zoom` sends a message to the event loop and does not wait
/// for the main thread, so it is safe from a synchronous command (unlike
/// `Window::add_child`, which is why the embed commands are `async`).
#[tauri::command]
pub fn set_webview_zoom(app: tauri::AppHandle, scale: f64) -> Result<(), String> {
    let scale = crate::zoom::validate_scale(scale)?;
    let Some(window) = tauri::Manager::get_webview_window(&app, "main") else {
        return Err("zoom: no main window to zoom".to_string());
    };
    window.set_zoom(scale).map_err(|err| format!("zoom: {err}"))
}

/// Sends a best-effort native OS notification (macOS `osascript`, argv-only).
#[tauri::command]
pub fn notify_desktop(title: String, body: String) -> Result<(), String> {
    let title = title.trim();
    let body = body.trim();
    if title.is_empty() && body.is_empty() {
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("osascript")
            .args([
                "-e",
                "on run argv",
                "-e",
                "display notification (item 2 of argv) with title (item 1 of argv)",
                "-e",
                "end run",
                "--",
                title,
                body,
            ])
            .status();
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (title, body);
    }
    Ok(())
}
