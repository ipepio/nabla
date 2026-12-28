use super::{AppState, display_err};
use tauri::State;

// ── embedded browser: a child webview the app controls ─────────────────────
//
// A real webview, never an iframe: X-Frame-Options and CSP `frame-ancestors`
// make an iframe unusable for arbitrary sites, and an external browser is a
// different product. Each view is a child webview of the main window with its
// own id, position, size and lifetime, and `embed-nav` reports every navigation
// so the UI always knows what the pane shows. `embed.rs` documents the platform
// story: macOS first, the Webview2 caveat on Windows, and no multiwebview API at
// all on mobile.

/// One line from the webview on the dev terminal.
///
/// The webview's `console` belongs to the DevTools pane, while `pnpm tauri dev`
/// shows this process's stderr. A UI-only puzzle — which handler ran, which view
/// id was dropped — is invisible from a shell without this, and the composer and
/// the browser pane are wired in the webview.
///
/// Debug-only on both sides: the frontend wrapper is compiled out of a release
/// build (`import.meta.env.DEV`) and this prints nothing there. The caller sends
/// structure only — no prompt, no page url, no token.
#[tauri::command]
pub fn debug_log(message: String) {
    if cfg!(debug_assertions) {
        eprintln!("[nabla:ui] {message}");
    }
}

/// Creates a child webview in the main window at a logical position and size and
/// answers its id (`embed-<n>`). `url` defaults to `about:blank`.
///
/// `async` on purpose: `Window::add_child` waits on the main thread to build the
/// webview, so calling it from the main thread would stall the app, and on Windows
/// it deadlocks. The blocking build runs on a worker thread instead.
#[tauri::command]
// The Tauri command seam takes each argument as its own key, so grouping them
// would only move the shape into a nested payload; the count is the seam itself.
#[allow(clippy::too_many_arguments)]
pub async fn embed_create(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    url: Option<String>,
    session_id: Option<String>,
    hidden: Option<bool>,
) -> Result<String, String> {
    let embeds = state.embeds.clone();
    let hidden = hidden.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        embeds.create(
            &app,
            x,
            y,
            width,
            height,
            url,
            session_id.as_deref(),
            hidden,
        )
    })
    .await
    .map_err(display_err)?
    .map_err(display_err)
}

/// Moves and resizes one view, in logical units. The UI calls this with the panel
/// rect and on every resize, so the child webview covers exactly that rect.
///
/// The placement is ONE operation: position and size travel together, so the
/// platform never holds a frame that is half of the rect the panel reserves (the
/// black area a child webview paints when its frame and its layer disagree). The
/// rect is normalized on the Rust side, once (`embed::place`): whole logical
/// pixels, a size the platform accepts.
#[tauri::command]
pub fn embed_set_bounds(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    view_id: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(), String> {
    state
        .embeds
        .set_bounds(&app, &view_id, x, y, width, height)
        .map_err(display_err)
}

/// Shows or hides one view without closing it.
///
/// The drawer is hidden with `display: none` while it stays mounted, and a child
/// webview floats ABOVE the HTML: without this call a collapsed drawer would
/// leave the page painted over the chat. Hiding is not closing — the page keeps
/// its document, its history and its JS context — so showing it again brings back
/// the same page instead of reloading it.
#[tauri::command]
pub fn embed_set_visible(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    view_id: String,
    visible: bool,
) -> Result<(), String> {
    state
        .embeds
        .set_visible(&app, &view_id, visible)
        .map_err(display_err)
}

/// Navigates one view. Only `http`, `https` and `about:blank` are accepted; a
/// `file:` or `javascript:` url is refused before the webview ever sees it.
#[tauri::command]
pub fn embed_navigate(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    view_id: String,
    url: String,
) -> Result<(), String> {
    state
        .embeds
        .navigate(&app, &view_id, &url)
        .map_err(display_err)
}

/// Evaluates a script in one view and answers the result as the JSON string the
/// platform serializes it into.
///
/// `async` plus a worker thread because the answer comes back on the main thread
/// through a callback: waiting for it there would deadlock the app.
#[tauri::command]
pub async fn embed_eval(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    view_id: String,
    script: String,
) -> Result<String, String> {
    let embeds = state.embeds.clone();
    tauri::async_runtime::spawn_blocking(move || embeds.eval(&app, &view_id, &script))
        .await
        .map_err(display_err)?
        .map_err(display_err)
}

/// Closes one view and forgets it. Idempotent: a view that is already gone
/// answers `false`.
///
/// The close is by **label**, not by registry entry: a live child webview can
/// outlive the entry that described it (the MCP driver evicts one it believes is
/// dead), and such an orphan floats above the HTML painting over the app. An
/// id-only close could never reach it — see `embed::EmbedSessions::close`.
///
/// Closing a page view closes the popup tabs it opened: they are one thing to the
/// human, and a popup left behind would be a hidden webview holding a provider's
/// live session (`drawer-responsiveness-oauth.md`, S3).
#[tauri::command]
pub fn embed_close(state: State<'_, AppState>, app: tauri::AppHandle, view_id: String) -> bool {
    state.embeds.close(&app, &view_id)
}

/// The last url the navigation handler of one view reported: the page the human
/// is looking at.
#[tauri::command]
pub fn embed_url(state: State<'_, AppState>, view_id: String) -> Result<String, String> {
    state
        .embeds
        .get(&view_id)
        .map(|view| view.url)
        .ok_or_else(|| display_err(crate::embed::EmbedError::UnknownView(view_id)))
}

/// The popups the platform has finished building, with the view that opened each
/// one (`drawer-responsiveness-oauth.md`, S3/L3).
///
/// The pane adopts a popup as a tab when `embed-popup` arrives, and asks for this
/// list when it mounts: the event can fire while the UI is not listening, and a
/// popup nobody adopted would be a hidden webview with no tab. Ids only — a popup's
/// url is a redirect url, and a redirect can carry an authorization code.
#[tauri::command]
pub fn embed_popups(state: State<'_, AppState>) -> Vec<crate::embed::PopupTab> {
    state.embeds.open_popup_tabs()
}

/// Closes every view and answers how many were closed. The app also does this on
/// exit, so no child webview outlives the window that hosts it.
#[tauri::command]
pub fn embed_close_all(state: State<'_, AppState>, app: tauri::AppHandle) -> usize {
    state.embeds.close_all(&app)
}
