use super::{AppState, display_err};
use crate::shell;
use crate::shell::ShellSession;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::State;

// ── F2 of `tool-drawer-and-mcp.md`: the workspace terminal ──────────────────
//
// One pty per tab, on the human's own shell, with the workspace as its working
// directory. Only the dock knows which pane is selected. MCP requests its
// target without sending any command text or keystrokes to the webview.

#[tauri::command]
pub fn shell_target_reply(
    state: State<'_, AppState>,
    request_id: String,
    reply: Option<shell::target::Reply>,
) -> bool {
    state.shells.targets.answer(&request_id, reply)
}

/// The directory a terminal starts in. The workspace goes through `resolve`, the
/// same containment check the Files tab uses, so a workspace that was deleted or
/// renamed answers a readable error instead of opening a shell in `/`.
pub(super) fn terminal_cwd(workspace: &str) -> Result<PathBuf, String> {
    crate::workspace::resolve(workspace, "")
}

/// S2: opens one terminal in the workspace and answers the session its
/// `shell-output` events carry.
#[tauri::command]
pub fn shell_open(state: State<'_, AppState>, workspace: String) -> Result<ShellSession, String> {
    let cwd = terminal_cwd(&workspace)?;
    // S2: the human's own shell — `$SHELL`, then zsh, then bash. Resolved here so
    // the tab can show what it actually runs.
    let shell = shell::resolve_shell();
    state
        .shells
        .open_with(
            &shell,
            &[],
            &cwd,
            shell::DEFAULT_COLS,
            shell::DEFAULT_ROWS,
            Arc::clone(&state.shell_sink),
        )
        .map_err(display_err)
}

/// S2: what the human typed, byte for byte. No newline is added here; xterm
/// sends the carriage return itself. `false` means the session is unknown or
/// already finished, which is not an error.
#[tauri::command]
pub fn shell_write(
    state: State<'_, AppState>,
    session_id: String,
    data: String,
) -> Result<bool, String> {
    state.shells.write(&session_id, &data).map_err(display_err)
}

/// S2: the panel's new size, so the shell reflows and full-screen programs get
/// their resize signal.
#[tauri::command]
pub fn shell_resize(
    state: State<'_, AppState>,
    session_id: String,
    cols: u16,
    rows: u16,
) -> Result<bool, String> {
    state
        .shells
        .resize(&session_id, cols, rows)
        .map_err(display_err)
}

/// S2: kills the shell and forgets the session. Idempotent, like `stop`: a tab
/// that closes twice is not an error.
#[tauri::command]
pub fn shell_close(state: State<'_, AppState>, session_id: String) -> Result<bool, String> {
    Ok(state.shells.close(&session_id))
}
