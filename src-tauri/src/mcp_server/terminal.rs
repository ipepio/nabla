use super::host::TerminalAccess;
use super::{error, tool_result};
use crate::shell::{ShellSessions, target::Intent};
use serde_json::{Value, json};

// ── right tool drawer & live Terminal control ────────────────────────────────

const AUTH_WAIT: &str = "Terminal is waiting for private input. Never request or type credentials. For sudo, stop and explain that the user should cancel the pending terminal command; do not retry or poll.";

// A pasted command (including a chained invocation) must not put a sudo
// password prompt in a shared PTY. Never convert terminal input into an
// elevated host command. This is a routing hint, not a shell sandbox.
fn contains_sudo(input: &str) -> bool {
    input
        .split(|c: char| c.is_whitespace() || ";|&()'\"`".contains(c))
        .any(|token| matches!(token, "sudo" | "/bin/sudo" | "/usr/bin/sudo"))
}

fn resolve_terminal_id(
    driver: &dyn TerminalAccess,
    session: Option<&str>,
    shells: &ShellSessions,
    intent: Intent,
    arguments: &Value,
) -> Result<String, String> {
    let asked = match arguments.get("sessionId") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim()),
        _ => return Err("Invalid terminal sessionId; no input sent.".into()),
    };
    let target = driver.terminal_target(session, intent, asked)?;
    let id = target
        .session_id
        .ok_or("No terminal selected in this workspace.")?;
    if asked.is_some_and(|asked| asked != id) || !target.workspace_sessions.contains(&id) {
        return Err("Terminal selection changed; no input sent.".into());
    }
    if !shells.list().iter().any(|s| s.session_id == id && s.alive) {
        return Err("Terminal has exited; no input sent.".into());
    }
    Ok(id)
}

pub(super) fn open_terminal_result(
    driver: &dyn TerminalAccess,
    session: Option<&str>,
    id: &Value,
    arguments: &Value,
) -> Value {
    let Some(shells) = driver.shells() else {
        return tool_result(id, "terminal registry is unavailable", true);
    };
    match resolve_terminal_id(driver, session, &shells, Intent::Open, arguments) {
        Ok(sid) => tool_result(
            id,
            &json!({"sessionId":sid,"selected":true}).to_string(),
            false,
        ),
        Err(msg) => tool_result(id, &msg, true),
    }
}

pub(super) fn terminal_list_result(
    driver: &dyn TerminalAccess,
    session: Option<&str>,
    id: &Value,
) -> Value {
    let Some(shells) = driver.shells() else {
        return tool_result(id, "terminal registry is unavailable", true);
    };
    let target = match driver.terminal_target(session, Intent::List, None) {
        Ok(target) => target,
        Err(msg) => return tool_result(id, &msg, true),
    };
    let list: Vec<_> = shells
        .list()
        .into_iter()
        .filter(|s| target.workspace_sessions.contains(&s.session_id))
        .map(|s| {
            let mut item = json!(s);
            item["selected"] = json!(target.session_id.as_ref() == Some(&s.session_id));
            item["awaitingAuth"] = json!(shells.awaiting_auth(&s.session_id));
            item
        })
        .collect();
    if list.is_empty() {
        return tool_result(id, "no open terminals in Nabla's tool drawer", false);
    }
    let body = serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".to_string());
    tool_result(id, &body, false)
}

pub(super) fn terminal_read_result(
    driver: &dyn TerminalAccess,
    session: Option<&str>,
    id: &Value,
    arguments: &Value,
) -> Value {
    let Some(shells) = driver.shells() else {
        return tool_result(id, "terminal registry is unavailable", true);
    };
    let session_id =
        match resolve_terminal_id(driver, session, &shells, Intent::Read, arguments) {
        Ok(sid) => sid,
        Err(msg) => return tool_result(id, &msg, true),
    };
    if shells.awaiting_auth(&session_id) {
        return tool_result(id, AUTH_WAIT, false);
    }
    let lines = arguments
        .get("lines")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or(80);
    let raw = arguments
        .get("raw")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    match shells.read_output(&session_id, lines, !raw) {
        Some(text) => tool_result(id, &text, false),
        None => tool_result(
            id,
            &format!("terminal `{session_id}` is no longer open"),
            true,
        ),
    }
}

pub(super) fn terminal_write_result(
    driver: &dyn TerminalAccess,
    session: Option<&str>,
    id: &Value,
    arguments: &Value,
) -> Value {
    let Some(shells) = driver.shells() else {
        return tool_result(id, "terminal registry is unavailable", true);
    };
    let mut payload = String::new();
    if let Some(text) = arguments.get("text").and_then(Value::as_str) {
        payload.push_str(text);
    }
    if arguments
        .get("pressEnter")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        payload.push('\r');
    }
    if let Some(key) = arguments.get("key").and_then(Value::as_str) {
        let seq = match key.trim().to_ascii_lowercase().as_str() {
            "enter" | "return" => "\r",
            "ctrl+c" | "sigint" => "\x03",
            "ctrl+d" | "eof" => "\x04",
            "esc" | "escape" => "\x1b",
            "tab" => "\t",
            "backspace" => "\x7f",
            "up" => "\x1b[A",
            "down" => "\x1b[B",
            "right" => "\x1b[C",
            "left" => "\x1b[D",
            other => {
                return error(id, -32602, &format!("unsupported terminal key `{other}`"));
            }
        };
        payload.push_str(seq);
    }
    if payload.is_empty() {
        return error(
            id,
            -32602,
            "terminal_write needs `text`, `pressEnter: true`, or `key`",
        );
    }

    if contains_sudo(&payload) {
        return tool_result(
            id,
            "Nothing sent. Use admin_action for supported operations, admin_sudo for standalone host-side graphical sudo, or one standalone sudo command via Pi bash. Never enter credentials in a terminal or chat. Do not retry if authorization was refused.",
            true,
        );
    }
    if let Err(message) = driver.allow_terminal_write() {
        return tool_result(id, &message, true);
    }
    // Validate before revealing or creating a pane. Never replay a write on
    // another PTY if the chosen shell disappears during the handoff.
    let session_id =
        match resolve_terminal_id(driver, session, &shells, Intent::Write, arguments) {
            Ok(sid) => sid,
            Err(msg) => return tool_result(id, &msg, true),
        };
    // The human may have changed mode during startup of an async pane.
    if let Err(message) = driver.allow_terminal_write() {
        return tool_result(id, &message, true);
    }
    if payload != "\x03" && shells.awaiting_auth(&session_id) {
        return tool_result(id, AUTH_WAIT, true);
    }
    match shells.write(&session_id, &payload) {
        Ok(true) => tool_result(
            id,
            &format!("wrote {} bytes to terminal `{session_id}`", payload.len()),
            false,
        ),
        Ok(false) => tool_result(id, &format!("terminal `{session_id}` has exited"), true),
        Err(err) => tool_result(id, &err.to_string(), true),
    }
}
