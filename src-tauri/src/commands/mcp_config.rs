use super::{AppState, display_err, settings_path};
use crate::cli::PiCliResult;
use crate::mcp::{McpAddDraft, McpScope, McpServerSummary};
use crate::mcp_server::RegistrationOutcome;
use crate::{cli, mcp, settings};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tauri::State;

// ── MCP configuration (F0 of `tool-drawer-and-mcp.md`) ──────────────────────

/// S1: every MCP read and every MCP write is a `pi mcp` call run through the
/// allowlisted bridge. Nabla never opens `mcp.json` or `~/.pi/agent/mcp-auth.json`:
/// pi owns the schema, the merge of global and project files and the OAuth
/// tokens, so nothing here can drift from what a session sees.
///
/// The exit code is never evidence of state (L of the feature doc: `pi mcp login`
/// of an unknown server exits 0): the badges are read from `list --json`.
fn mcp_call(state: &AppState, args: &[String], timeout_ms: u64) -> Result<PiCliResult, String> {
    let settings = settings::load(&settings_path(state)).map_err(display_err)?;
    cli::run(args, Duration::from_millis(timeout_ms), &settings.pi_binary).map_err(display_err)
}

/// S1: one reading of a finished `pi mcp list --json`.
///
/// The JSON is the only evidence. A list call exits 1 when any server is
/// unhealthy — which is exactly the case the pane must paint — so a non-zero code
/// is folded into the answer instead of failing the call. A timeout is the one
/// outcome with nothing to read, and it reports an error instead of an empty list
/// that would look like "no MCP servers configured".
pub(super) fn mcp_list_from(result: &PiCliResult) -> Result<Vec<McpServerSummary>, String> {
    if result.timed_out {
        return Err(format!(
            "pi mcp list did not finish within {}s",
            mcp::LIST_TIMEOUT_MS / 1000
        ));
    }
    Ok(mcp::parse_list(&result.stdout))
}

/// S1: what a mutating `pi mcp` call means. 0 is success; anything else carries
/// pi's own diagnostic on stderr, which is more useful than "it failed".
pub(super) fn check_mcp_mutation(result: &PiCliResult, action: &str) -> Result<(), String> {
    match result.exit_code {
        Some(0) => Ok(()),
        Some(code) => Err(format!(
            "pi mcp {action} failed (exit {code}): {}",
            stderr_or_none(&result.stderr)
        )),
        None => Err(format!(
            "pi mcp {action} ended without an exit code: {}",
            stderr_or_none(&result.stderr)
        )),
    }
}

/// pi's diagnostic, or an explicit "none" so a failure is never reported as an
/// empty message.
fn stderr_or_none(stderr: &str) -> String {
    let stderr = stderr.trim();
    if stderr.is_empty() {
        "no diagnostic".to_string()
    } else {
        stderr.to_string()
    }
}

fn mcp_call_with_settings(
    settings_file: &Path,
    args: &[String],
    timeout_ms: u64,
) -> Result<PiCliResult, String> {
    let settings = settings::load(settings_file).map_err(display_err)?;
    cli::run(args, Duration::from_millis(timeout_ms), &settings.pi_binary).map_err(display_err)
}

/// S1: the MCP pane's listing, read from pi.
#[tauri::command]
pub async fn mcp_list(state: State<'_, AppState>) -> Result<Vec<McpServerSummary>, String> {
    let settings_file = settings_path(&state);
    tauri::async_runtime::spawn_blocking(move || {
        let result =
            mcp_call_with_settings(&settings_file, &mcp::list_args(), mcp::LIST_TIMEOUT_MS)?;
        mcp_list_from(&result)
    })
    .await
    .map_err(|err| format!("mcp list task failed: {err}"))?
}

/// S1: adds or replaces a server with the argv `mcp::add_args` builds, then
/// answers the refreshed listing so the pane never paints a stale row.
#[tauri::command]
pub async fn mcp_add(
    state: State<'_, AppState>,
    draft: McpAddDraft,
) -> Result<Vec<McpServerSummary>, String> {
    let args = mcp::add_args(&draft).map_err(display_err)?;
    let settings_file = settings_path(&state);
    tauri::async_runtime::spawn_blocking(move || {
        // Adding writes a config file, so the generic deadline is right here: it is
        // not the listing, which connects to every server.
        let result = mcp_call_with_settings(&settings_file, &args, cli::DEFAULT_TIMEOUT_MS)?;
        check_mcp_mutation(&result, "add")?;
        let listed =
            mcp_call_with_settings(&settings_file, &mcp::list_args(), mcp::LIST_TIMEOUT_MS)?;
        mcp_list_from(&listed)
    })
    .await
    .map_err(|err| format!("mcp add task failed: {err}"))?
}

/// S1: removes a server from the file named by its scope.
#[tauri::command]
pub async fn mcp_remove(
    state: State<'_, AppState>,
    name: String,
    scope: McpScope,
) -> Result<Vec<McpServerSummary>, String> {
    let args = mcp::remove_args(&name, scope).map_err(display_err)?;
    let settings_file = settings_path(&state);
    tauri::async_runtime::spawn_blocking(move || {
        let result = mcp_call_with_settings(&settings_file, &args, cli::DEFAULT_TIMEOUT_MS)?;
        check_mcp_mutation(&result, "remove")?;
        let listed =
            mcp_call_with_settings(&settings_file, &mcp::list_args(), mcp::LIST_TIMEOUT_MS)?;
        mcp_list_from(&listed)
    })
    .await
    .map_err(|err| format!("mcp remove task failed: {err}"))?
}

/// S1: deletes the stored OAuth credential of one server. pi keeps the server in
/// `mcp.json`; only its sign-in is gone, so the refreshed list paints the entry
/// as needing a sign-in again.
#[tauri::command]
pub async fn mcp_logout(
    state: State<'_, AppState>,
    name: String,
    scope: McpScope,
) -> Result<Vec<McpServerSummary>, String> {
    let args = mcp::logout_args(&name, scope).map_err(display_err)?;
    let settings_file = settings_path(&state);
    tauri::async_runtime::spawn_blocking(move || {
        let result = mcp_call_with_settings(&settings_file, &args, cli::DEFAULT_TIMEOUT_MS)?;
        check_mcp_mutation(&result, "logout")?;
        let listed =
            mcp_call_with_settings(&settings_file, &mcp::list_args(), mcp::LIST_TIMEOUT_MS)?;
        mcp_list_from(&listed)
    })
    .await
    .map_err(|err| format!("mcp logout task failed: {err}"))?
}

/// S1: the file a scope addresses, as an absolute path. Nothing is created: pi
/// writes the file on the first `add`, and this path only feeds the "open the
/// file" and "show me the JSON" actions.
#[tauri::command]
pub fn mcp_file_path(state: State<'_, AppState>, scope: McpScope) -> Result<String, String> {
    let project = project_root()?;
    match scope {
        McpScope::Global => {
            let path = state.pi_agent_dir.join("mcp.json");
            if !path.is_absolute() {
                return Err(format!("mcp file path is not absolute: {}", path.display()));
            }
            Ok(path.to_string_lossy().to_string())
        }
        McpScope::Project => mcp_file_path_for(&state.home_dir, &project, scope),
    }
}

/// The project root `pi` itself resolves for `-l`: the working directory of the
/// host process. The bridge inherits it and has no cwd parameter, so this is the
/// only project a `pi mcp ... -l` call can address.
fn project_root() -> Result<PathBuf, String> {
    std::env::current_dir().map_err(|err| format!("cannot resolve the project directory: {err}"))
}

/// The path resolution behind `mcp_file_path`, split out so it is testable
/// without a Tauri `State` — the same shape the settings path helpers use.
pub(super) fn mcp_file_path_for(
    home: &Path,
    project: &Path,
    scope: McpScope,
) -> Result<String, String> {
    let path = mcp::file_path(home, project, scope);
    // A relative path would name a file the app cannot open from any directory.
    if !path.is_absolute() {
        return Err(format!("mcp file path is not absolute: {}", path.display()));
    }
    Ok(path.to_string_lossy().to_string())
}

/// S1: starts the OAuth sign-in of one server as an INTERACTIVE `pi mcp login`.
///
/// It deliberately reuses the bridge's interactive session (S3 of
/// `pi-cli-bridge.md`) instead of a batch call: `pi mcp login` waits at a prompt
/// for the returned redirect URL, which only exists on a terminal. The returned
/// id is the `cliSessionId` of the `pi-cli` events, so the pane consumes the same
/// stream the provider login already consumes, and `pi_cli_write` is what pastes
/// the redirect URL into the child's stdin. No timeout: the human decides when
/// the flow ends, and `pi_cli_stop` kills it.
#[tauri::command]
pub fn mcp_login_start(
    state: State<'_, AppState>,
    name: String,
    scope: McpScope,
) -> Result<String, String> {
    let settings = settings::load(&settings_path(&state)).map_err(display_err)?;
    // No `--timeout`: pi's own default (300 s) applies, so the UI never has to
    // guess how long a human needs in a browser.
    let args = mcp::login_args(&name, scope, None).map_err(display_err)?;
    state
        .cli
        .start(&args, &settings.pi_binary, Arc::clone(&state.cli_sink))
        .map_err(display_err)
}

/// The MCP endpoint this run offers so the agent can drive those views, or `None`
/// when the port could not be bound (`webview-control.md` T1).
///
/// The token travels with it on purpose: it is what the registration of T3 writes
/// into pi's `mcp.json`, and it never leaves the machine.
#[tauri::command]
pub fn mcp_endpoint(state: State<'_, AppState>) -> Option<crate::mcp_server::Endpoint> {
    state.mcp_endpoint.clone()
}

/// S4 of `webview-control.md`: writes this run's endpoint into pi's global
/// `mcp.json`, so every session pi spawns already ships the `nabla-browser`
/// tools without the human configuring anything.
///
/// `remove` runs first, and its answer is ignored: a run that was killed (or a
/// crash) can leave an entry pointing at a dead port behind, and re-adding over it
/// is only safe when the old one is gone. On the normal first run there is
/// nothing to remove, which `pi mcp remove` reports as a failure — hence
/// best effort.
///
/// The caller treats this as best effort too: a missing `pi` binary must never
/// break boot, so the entry simply is not written and the app runs without agent
/// control of the browser.
///
/// The outcome is returned, not dropped, and the caller puts it on the
/// `RegistrationGate`: a session start must be able to tell "the entry is there"
/// from "it is not" (L8), and a failure nobody reads is how the browser tools
/// disappeared in silence once already.
pub fn register_mcp_server(state: &AppState) -> RegistrationOutcome {
    let Some(endpoint) = state.mcp_endpoint.as_ref() else {
        // Nothing was bound, so there is nothing to register.
        return RegistrationOutcome::Skipped;
    };
    match write_registration(state, endpoint) {
        Ok(()) => RegistrationOutcome::Registered,
        Err(reason) => RegistrationOutcome::Failed(reason),
    }
}

/// Whether `<pi_agent_dir>/mcp.json` currently appears to contain an entry for
/// `server_name`. Skipping `pi mcp remove` when absent avoids a redundant cold
/// Node/pi CLI boot during app startup (cutting registration time roughly in half).
pub(super) fn mcp_json_has_server(pi_agent_dir: &Path, server_name: &str) -> bool {
    let path = pi_agent_dir.join("mcp.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return false;
    };
    raw.contains(&format!("\"{server_name}\""))
}

/// The write itself: remove any stale entry, then `add` through pi's CLI.
fn write_registration(
    state: &AppState,
    endpoint: &crate::mcp_server::Endpoint,
) -> Result<(), String> {
    // The argv is built before the existing entry is touched: an invalid draft
    // must not leave the human with no registration at all.
    let args =
        mcp::add_args(&crate::mcp_server::registration_draft(endpoint)).map_err(display_err)?;
    if mcp_json_has_server(&state.pi_agent_dir, crate::mcp_server::SERVER_NAME) {
        let _ = unregister_mcp_server(state);
    }
    let result = mcp_call(state, &args, cli::DEFAULT_TIMEOUT_MS)?;
    if result.exit_code == Some(0) {
        return Ok(());
    }
    // Retry once after an explicit remove in case an entry existed in an
    // unexpected shape or raced with a concurrent write.
    let _ = unregister_mcp_server(state);
    let retry = mcp_call(state, &args, cli::DEFAULT_TIMEOUT_MS)?;
    check_mcp_mutation(&retry, "add")
}

/// S4: takes the entry back out when the app exits. The url names this run's
/// ephemeral port, so what stays behind after a quit is a server that can never
/// connect again.
///
/// "No such server" is not an error: it is the state the app wants, and on a run
/// whose registration never happened it is the only state there is.
pub fn unregister_mcp_server(state: &AppState) -> Result<(), String> {
    let args =
        mcp::remove_args(crate::mcp_server::SERVER_NAME, McpScope::Global).map_err(display_err)?;
    let result = mcp_call(state, &args, cli::DEFAULT_TIMEOUT_MS)?;
    if nothing_to_remove(&result) {
        return Ok(());
    }
    check_mcp_mutation(&result, "remove")
}

/// Whether `pi mcp remove` answered "there was nothing to remove".
///
/// pi exits 1 in that case and says `No global MCP server named "…" in <file>`, so
/// the exit code alone would report a normal first run as a failure. The phrase is
/// matched on a normalized copy: it is pi's wording, and a change in it only makes
/// this answer `false`, which the caller already treats as best effort.
pub(super) fn nothing_to_remove(result: &PiCliResult) -> bool {
    result
        .stderr
        .to_ascii_lowercase()
        .contains("no global mcp server named")
}
