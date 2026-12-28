//! The MCP **server**: the bridge that lets pi drive the embedded webview.
//!
//! The webview already has its commands (`embed_*`), and `mcp.rs` already covers
//! pi's *client* side — adding, listing and logging into MCP servers. What was
//! missing is the other end: something pi can connect to in order to reach the
//! view the human is looking at (`odd/tasks/webview-control.md`, S1-S2).
//!
//! The shape is deliberately boring. A local HTTP endpoint speaks MCP's
//! *streamable HTTP* binding over JSON-RPC 2.0, exposes the tools a browser agent
//! needs, and each tool calls the same driver the UI's commands call. No new
//! protocol, no second browser: the agent drives the page the human already sees.
//!
//! ```text
//! pi ──POST /mcp (JSON-RPC)──▶ this module ──WebviewDriver──▶ embed::EmbedSessions
//! ```
//!
//! Security is the whole reason this file is careful (S6). The endpoint executes
//! JavaScript in a view that navigates with the human's cookies, so it binds
//! `127.0.0.1` only, on an ephemeral port, and every request must carry the token
//! minted for this run — in the `Authorization` header or the `token` query, so a
//! URL-only registration is still possible. Without it any local process would
//! inherit that capability.

use crate::websearch::SearchGateway;
use serde_json::{Value, json};
use std::time::Duration;

/// One line on the dev terminal: `pnpm tauri dev` forwards the child's stderr,
/// which is where a native action can be watched from a shell (the webview's own
/// console belongs to the DevTools pane).
///
/// Debug-only: in a release build `cfg!` is a compile-time `false`, so nothing is
/// printed and the arguments are never evaluated. Nothing logged here carries a
/// prompt, a page url or a token — only tool names, view ids and booleans.
macro_rules! debug_line {
    ($($arg:tt)*) => {
        if cfg!(debug_assertions) {
            eprintln!("[nabla:mcp] {}", format!($($arg)*));
        }
    };
}

/// The name pi will see in `tools/list` sources and in its own tool names
/// (`mcp__nabla-browser__navigate`).
pub const SERVER_NAME: &str = "nabla-browser";

/// CLI flag that launches Nabla in headless MCP stdio-to-HTTP bridge mode so
/// ACP agents without HTTP MCP support can still reach `nabla-browser`.
pub const STDIO_BRIDGE_FLAG: &str = "--mcp-stdio-bridge";
pub const STDIO_BRIDGE_URL_ENV: &str = "NABLA_MCP_URL";
pub const STDIO_BRIDGE_TOKEN_ENV: &str = "NABLA_MCP_TOKEN";

/// How long a tool that needs a view waits for the app to open the pane
/// (`auto-open-pane.md`, S4). Bounded like `REGISTRATION_WAIT`: the pane may never
/// appear, and a tool call must not hang on that.
pub const VIEW_WAIT: Duration = Duration::from_secs(10);

/// The protocol revision this server speaks. It echoes the client's request when
/// it recognises it, and falls back to this one otherwise.
pub const PROTOCOL_VERSION: &str = "2025-06-18";

/// The endpoint one run of the app offers, and the token that opens it.
///
/// T3 of `webview-control.md` writes the url into pi's `mcp.json`; until then this
/// is what the app knows about its own server.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Endpoint {
    /// `http://127.0.0.1:<port>/mcp` — the ephemeral port of this run.
    pub url: String,
    /// The bearer token every request must carry.
    pub token: String,
}

/// A non-empty string argument, or `None`. An empty one is treated as absent:
/// it would reach the page as a selector that matches nothing.
fn argument<'a>(arguments: &'a Value, key: &str) -> Option<&'a str> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
}

/// A `tools/call` result. `isError` is how MCP reports a tool that ran but failed,
/// which is a different thing from a broken request.
fn tool_result(id: &Value, text: &str, is_error: bool) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "content": [{ "type": "text", "text": text }],
            "isError": is_error,
        }
    })
}

fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}

mod agents;
mod browser;
mod catalog;
mod documents;
mod host;
mod memory;
mod registration;
mod search;
mod skills;
mod stdio;
mod terminal;
mod transport;
mod worktrees;

use agents::*;
use browser::*;
use catalog::*;
use documents::*;
pub use host::*;
use memory::*;
pub use registration::*;
use search::*;
use skills::*;
pub use stdio::*;
use terminal::*;
pub use transport::*;
use worktrees::*;

// ── the dispatcher: JSON-RPC in, JSON-RPC out ───────────────────────────────

/// Answers one JSON-RPC message. `None` means the message was a notification and
/// MCP expects no body back.
///
/// The MCP rules this follows are the ones a client actually exercises:
/// `initialize` for the handshake, `tools/list` for discovery, `tools/call` for
/// work, and errors as JSON-RPC codes. Tool *failures* are different from
/// protocol errors on purpose: a bad selector is a normal outcome the model must
/// read, so it travels as `isError`, never as a transport failure.
pub fn dispatch(
    driver: &dyn ToolHost,
    search: &dyn SearchGateway,
    request: &Value,
) -> Option<Value> {
    dispatch_for(driver, search, request, None)
}

/// Dispatches one message attributed to `session` (the `X-Nabla-Session` header
/// of its pi child). Drawer and transcript capabilities act on that session's
/// own state; `None` keeps the previously visible behaviour for unattributed
/// callers. The protocol itself is identical for every caller.
pub fn dispatch_for(
    driver: &dyn ToolHost,
    search: &dyn SearchGateway,
    request: &Value,
    session: Option<&str>,
) -> Option<Value> {
    let id = request.get("id").cloned();
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    let params = request.get("params").cloned().unwrap_or(Value::Null);

    // A notification has no id and never gets an answer, not even an error.
    let id = id?;

    let result = match method {
        "initialize" => {
            let asked = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(PROTOCOL_VERSION);
            Some(json!({
                "protocolVersion": asked,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION") },
            }))
        }
        "ping" => Some(json!({})),
        "tools/list" => Some(json!({ "tools": visible_tool_catalog(driver) })),
        "tools/call" => return Some(call_tool(driver, search, &id, &params, session)),
        _ => None,
    };

    match result {
        Some(result) => Some(json!({ "jsonrpc": "2.0", "id": id, "result": result })),
        None => Some(error(&id, -32601, &format!("unknown method `{method}`"))),
    }
}

fn should_expose_subagent_tools(driver: &dyn AgentPaths) -> bool {
    let Some(data_dir) = driver.data_dir() else {
        // Test drivers without a data directory expose the static catalog.
        return true;
    };
    crate::agents::load(&crate::agents::config_path(&data_dir))
        .map(|cfg| cfg.delegation_active())
        .unwrap_or(false)
}

fn visible_tool_catalog(driver: &dyn AgentPaths) -> Vec<Value> {
    let expose_subagents = should_expose_subagent_tools(driver);
    tool_catalog()
        .into_iter()
        .filter(|tool| {
            if expose_subagents {
                return true;
            }
            let name = tool.get("name").and_then(Value::as_str).unwrap_or("");
            name != SUBAGENT_LIST && name != SUBAGENT_RUN
        })
        .collect()
}

/// `tools/call`: resolve the view, run the tool, and turn its outcome into
/// content the model reads — including failures.
///
/// Every tool but `list_targets` acts on one view, so resolution happens once,
/// before the tool runs. When no view exists AND the caller did not name one, the
/// nine that need a view ask the app to open the pane (`auto-open-pane.md`,
/// S1/S3) and use what the UI creates with its own rect. A caller that names a
/// `viewId` is not asking for a pane: it already said which view it means, so an
/// id that is not open is answered by name, immediately (see [`resolve_view`]).
/// `list_targets` is the tool whose *answer* is the registry: an empty list is a
/// valid reply, not a failure, so it never asks for a pane.
///
/// `web_search` is the second tool that never resolves a view, and the only one
/// that is answered before the registry is read at all: it searches a SearXNG
/// instance and needs nothing from the browser (`web-search.md`, S4), so asking
/// the app for a pane would open a window nobody wanted.
///
/// A tool that hits a view which disappeared under it (the human closed the pane
/// between resolving and using it, or a registry entry outlived its webview) asks
/// for a pane once and retries once — see the block below the resolution, and
/// [`reopen`] for why a NAMED view never triggers that ask. A view that goes away
/// twice, or a pane nobody opens, answers [`NO_VIEW_ERROR`]: the platform's own
/// words would read to the model as a broken app.
fn call_tool(
    driver: &dyn ToolHost,
    search: &dyn SearchGateway,
    id: &Value,
    params: &Value,
    session: Option<&str>,
) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    if !TOOL_NAMES.contains(&name) {
        return error(id, -32602, &format!("unknown tool `{name}`"));
    }
    let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
    // Only the two host approval handlers see the per-launch suffix. All
    // ordinary tools (including delegation) receive just the numeric label.
    let origin = session;
    let session = origin.map(crate::privilege::origin::label);
    match name {
        "admin_action" => {
            let Ok(request) = serde_json::from_value::<crate::privilege::Request>(arguments) else {
                return error(id, -32602, "Expected one supported admin action, no command or options");
            };
            match driver.admin_action(origin, request) {
                Ok(()) => tool_result(id, "System operation completed.", false),
                Err(reason) => tool_result(id, &reason, true),
            }
        }
        "admin_sudo" => {
            let Ok(request) = serde_json::from_value::<crate::privilege::SudoRequest>(arguments) else {
                return error(
                    id,
                    -32602,
                    "Expected `program` and an optional plain `args` string array with no extra fields",
                );
            };
            if let Err(reason) = crate::privilege::validate_sudo_request(&request) {
                return error(id, -32602, &reason);
            }
            match driver.admin_sudo(origin, request) {
                Ok(output) => tool_result(id, &output, false),
                Err(reason) => tool_result(id, &reason, true),
            }
        }
        WEB_SEARCH => web_search_result(search, id, &arguments),
        EXPORT_DOCX => export_docx_result(driver, session, id, &arguments),
        OPEN_DOCUMENT => open_document_result(driver, session, id, &arguments),
        GET_OPEN_DOCUMENT => get_open_document_result(driver, session, id),
        MEMORY_SAVE => memory_save_result(driver, id, &arguments),
        MEMORY_SEARCH => memory_search_result(driver, id, &arguments),
        MEMORY_FORGET => memory_forget_result(driver, id, &arguments),
        TERMINAL_LIST => terminal_list_result(driver, session, id),
        TERMINAL_READ => terminal_read_result(driver, session, id, &arguments),
        TERMINAL_WRITE => terminal_write_result(driver, session, id, &arguments),
        OPEN_TOOL
            if arguments["tool"]
                .as_str()
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("terminal")) =>
        {
            open_terminal_result(driver, session, id, &arguments)
        }
        OPEN_TOOL => open_tool_result(driver, session, id, &arguments),
        SESSION_CONTEXT => session_context_result(driver, session, id, &arguments),
        SUBAGENT_LIST => subagent_list_result(driver, id),
        SUBAGENT_RUN => subagent_run_result(driver, session, id, &arguments),
        WORKTREE_LIST => worktree_list_result(id, &arguments),
        WORKTREE_CREATE => worktree_create_result(driver, id, &arguments),
        WORKTREE_REMOVE => worktree_remove_result(driver, id, &arguments),
        SKILL_LIST => skill_list_result(driver, id, &arguments),
        SKILL_GET => skill_get_result(driver, id, &arguments),
        _ => call_browser(driver, session, name, id, &arguments),
    }
}

#[cfg(test)]
mod tests;
