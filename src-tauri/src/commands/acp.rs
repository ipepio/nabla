use super::{AppState, display_err};
use crate::shell;
use crate::shell::ShellSession;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::State;

// ── ACP (Agent Client Protocol) commands ───────────────────────────────────

#[tauri::command]
pub async fn acp_list_agents(
    state: State<'_, AppState>,
) -> Result<Vec<crate::acp::catalog::AcpAgentStatus>, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || crate::acp::catalog::list_agents(&data_dir))
        .await
        .map_err(|err| format!("acp catalog task failed: {err}"))
}

#[tauri::command]
pub fn acp_set_agent_enabled(
    state: State<'_, AppState>,
    agent_id: String,
    enabled: bool,
) -> Result<Vec<crate::acp::catalog::AcpAgentStatus>, String> {
    crate::acp::catalog::set_agent_enabled(&state.data_dir, &agent_id, enabled)
}

#[tauri::command]
pub fn acp_set_agent_extra_args(
    state: State<'_, AppState>,
    agent_id: String,
    extra_args: Vec<String>,
) -> Result<Vec<crate::acp::catalog::AcpAgentStatus>, String> {
    crate::acp::catalog::set_agent_extra_args(&state.data_dir, &agent_id, extra_args)
}

#[tauri::command]
pub fn acp_save_custom_agent(
    state: State<'_, AppState>,
    draft: crate::acp::catalog::CustomAcpAgentDraft,
) -> Result<Vec<crate::acp::catalog::AcpAgentStatus>, String> {
    crate::acp::catalog::save_custom_agent(&state.data_dir, draft)
}

#[tauri::command]
pub fn acp_delete_custom_agent(
    state: State<'_, AppState>,
    agent_id: String,
) -> Result<Vec<crate::acp::catalog::AcpAgentStatus>, String> {
    crate::acp::catalog::delete_custom_agent(&state.data_dir, &agent_id)
}

#[tauri::command]
pub fn acp_start_login(
    state: State<'_, AppState>,
    agent_id: String,
    workspace: Option<String>,
) -> Result<ShellSession, String> {
    let agents = crate::acp::catalog::list_agents(&state.data_dir);
    let agent = agents
        .into_iter()
        .find(|a| a.id == agent_id)
        .ok_or_else(|| format!("unknown ACP agent: {agent_id}"))?;
    let cwd = workspace
        .as_deref()
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| state.home_dir.clone());
    let shell = shell::resolve_shell();
    let opened = state
        .shells
        .open_with(
            &shell,
            &[],
            &cwd,
            shell::DEFAULT_COLS,
            shell::DEFAULT_ROWS,
            Arc::clone(&state.shell_sink),
        )
        .map_err(display_err)?;
    let mut cmd_line = agent.login_command.clone();
    for arg in &agent.login_args {
        cmd_line.push(' ');
        cmd_line.push_str(arg);
    }
    cmd_line.push('\r');
    let _ = state.shells.write(&opened.session_id, &cmd_line);
    Ok(opened)
}
