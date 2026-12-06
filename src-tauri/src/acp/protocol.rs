//! Agent Client Protocol (ACP) wire translation layer.
//!
//! Translates ACP JSON-RPC 2.0 requests, responses, and `session/update`
//! notifications to and from Nabla's `AgentEvent` stream so the Vue webview
//! renders ACP sessions identically to core Nabla sessions.

use serde_json::{Value, json};

use crate::mcp_server::{Endpoint, StdioBridgeInvocation};
use crate::rpc::{AgentEvent, AssistantMessageEvent, StopReason};

/// ACP protocol version currently implemented (integer `1` per ACP spec).
pub const ACP_PROTOCOL_VERSION: u64 = 1;

/// Builds the ACP `initialize` JSON-RPC request.
pub fn build_initialize_request(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "initialize",
        "params": {
            "protocolVersion": ACP_PROTOCOL_VERSION,
            "clientCapabilities": {
                "fs": {
                    "readTextFile": false,
                    "writeTextFile": false
                },
                "terminal": false
            },
            "clientInfo": {
                "name": "Nabla",
                "title": "Nabla",
                "version": env!("CARGO_PKG_VERSION")
            }
        }
    })
}

/// Builds the ACP `authenticate` JSON-RPC request.
pub fn build_authenticate_request(id: u64, method_id: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "authenticate",
        "params": {
            "methodId": method_id
        }
    })
}

/// Transport used to inject Nabla's built-in `nabla-browser` MCP server into
/// an ACP `session/new` handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpMcpTransport {
    None,
    Http,
    Stdio,
}

/// Whether the ACP agent explicitly advertised HTTP MCP support in `initialize`.
pub fn agent_supports_http_mcp(init_result: &Value) -> bool {
    init_result
        .get("agentCapabilities")
        .and_then(|caps| caps.get("mcpCapabilities"))
        .and_then(|mcp| mcp.get("http"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Builds the ACP `session/new` JSON-RPC request, injecting Nabla's embedded
/// MCP server (`nabla-browser`) over HTTP or Nabla's built-in stdio bridge so
/// every ACP agent inherits Browser, Terminal, Drawer, Document, Web Search,
/// Memory, Session Context, and Subagents.
pub fn build_session_new_request_with_transport(
    id: u64,
    cwd: &str,
    mcp: Option<&Endpoint>,
    transport: AcpMcpTransport,
    bridge: Option<&StdioBridgeInvocation>,
) -> Value {
    let mut mcp_servers = Vec::new();
    if let Some(ep) = mcp {
        match transport {
            AcpMcpTransport::Http => {
                mcp_servers.push(json!({
                    "type": "http",
                    "name": crate::mcp_server::SERVER_NAME,
                    "url": ep.url,
                    "headers": [
                        {
                            "name": "Authorization",
                            "value": format!("Bearer {}", ep.token)
                        }
                    ]
                }));
            }
            AcpMcpTransport::Stdio => {
                if let Some(bridge) = bridge {
                    mcp_servers.push(json!({
                        "name": crate::mcp_server::SERVER_NAME,
                        "command": bridge.program.to_string_lossy(),
                        "args": bridge.args,
                        "env": [
                            {
                                "name": crate::mcp_server::STDIO_BRIDGE_URL_ENV,
                                "value": ep.url
                            },
                            {
                                "name": crate::mcp_server::STDIO_BRIDGE_TOKEN_ENV,
                                "value": ep.token
                            }
                        ]
                    }));
                }
            }
            AcpMcpTransport::None => {}
        }
    }
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/new",
        "params": {
            "cwd": cwd,
            "mcpServers": mcp_servers
        }
    })
}

/// Convenience wrapper for HTTP MCP injection used by tests.
#[cfg(test)]
pub fn build_session_new_request(id: u64, cwd: &str, mcp: Option<&Endpoint>) -> Value {
    let transport = if mcp.is_some() {
        AcpMcpTransport::Http
    } else {
        AcpMcpTransport::None
    };
    build_session_new_request_with_transport(id, cwd, mcp, transport, None)
}

/// Builds the ACP `session/set_model` JSON-RPC request to switch models live
/// inside an already-running ACP session without losing context.
pub fn build_session_set_model_request(id: u64, acp_session_id: &str, model_id: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/set_model",
        "params": {
            "sessionId": acp_session_id,
            "modelId": model_id
        }
    })
}

/// Builds the ACP `session/prompt` JSON-RPC request.
pub fn build_session_prompt_request(
    id: u64,
    acp_session_id: &str,
    text: &str,
    images: &[(String, String)],
    system_context: Option<&str>,
    handoff_context: Option<&str>,
) -> Value {
    let mut prompt = Vec::new();
    if let Some(ctx) = system_context
        && !ctx.trim().is_empty()
    {
        prompt.push(json!({
            "type": "text",
            "text": format!("<nabla_environment>\n{}\n</nabla_environment>", ctx.trim())
        }));
    }
    if let Some(history) = handoff_context
        && !history.trim().is_empty()
    {
        prompt.push(json!({
            "type": "text",
            "text": history.trim()
        }));
    }
    if !text.is_empty() {
        prompt.push(json!({
            "type": "text",
            "text": text
        }));
    }
    for (data, mime_type) in images {
        prompt.push(json!({
            "type": "image",
            "data": data,
            "mimeType": mime_type
        }));
    }
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/prompt",
        "params": {
            "sessionId": acp_session_id,
            "prompt": prompt
        }
    })
}

/// Builds the ACP `session/cancel` JSON-RPC notification.
pub fn build_session_cancel_notification(acp_session_id: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "session/cancel",
        "params": {
            "sessionId": acp_session_id
        }
    })
}

/// Builds a JSON-RPC response to `session/request_permission`.
pub fn build_permission_response(request_id: &Value, selected_option_id: Option<&str>) -> Value {
    let outcome = match selected_option_id {
        Some(opt_id) => json!({
            "outcome": "selected",
            "optionId": opt_id
        }),
        None => json!({
            "outcome": "cancelled"
        }),
    };
    json!({
        "jsonrpc": "2.0",
        "id": request_id,
        "result": {
            "outcome": outcome
        }
    })
}

/// Translates an ACP `stopReason` string into Nabla's `StopReason`.
pub fn map_stop_reason(raw: Option<&str>) -> StopReason {
    match raw.unwrap_or("end_turn") {
        "end_turn" | "stop" => StopReason::Stop,
        "max_tokens" | "max_turn_requests" => StopReason::Length,
        "cancelled" | "aborted" => StopReason::Aborted,
        "refusal" => StopReason::Error,
        other => StopReason::Unknown(other.to_string()),
    }
}

/// Translates an ACP `session/update` notification's `params` into zero or more
/// `AgentEvent`s and optionally returns text appended to the assistant message.
pub fn translate_session_update(
    session_key: &str,
    params: &Value,
) -> (Vec<AgentEvent>, Option<String>) {
    let update = match params.get("update") {
        Some(u) => u,
        None => return (Vec::new(), None),
    };
    let kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or("");

    match kind {
        "agent_message_chunk" => {
            let text = extract_chunk_text(update);
            if text.is_empty() {
                return (Vec::new(), None);
            }
            let event = AgentEvent::MessageUpdate {
                session_id: Some(session_key.to_string()),
                message: json!({ "role": "assistant" }),
                assistant_message_event: AssistantMessageEvent {
                    kind: "text_delta".to_string(),
                    delta: Some(text.clone()),
                    content_index: Some(0),
                },
            };
            (vec![event], Some(text))
        }
        "agent_thought_chunk" => {
            let text = extract_chunk_text(update);
            if text.is_empty() {
                return (Vec::new(), None);
            }
            let event = AgentEvent::MessageUpdate {
                session_id: Some(session_key.to_string()),
                message: json!({ "role": "assistant" }),
                assistant_message_event: AssistantMessageEvent {
                    kind: "thinking_delta".to_string(),
                    delta: Some(text),
                    content_index: Some(0),
                },
            };
            (vec![event], None)
        }
        "tool_call" => {
            let tool_call_id = update
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let tool_name = update
                .get("title")
                .and_then(Value::as_str)
                .or_else(|| update.get("kind").and_then(Value::as_str))
                .unwrap_or("tool")
                .to_string();
            let args = update
                .get("rawInput")
                .cloned()
                .unwrap_or_else(|| json!({}));
            (
                vec![AgentEvent::ToolExecutionStart {
                    tool_call_id,
                    tool_name,
                    args,
                }],
                None,
            )
        }
        "tool_call_update" => {
            let tool_call_id = update
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            // Preserve empty string when the update omits title/kind so the
            // frontend keeps the original tool name from `tool_call`.
            let tool_name = update
                .get("title")
                .and_then(Value::as_str)
                .or_else(|| update.get("kind").and_then(Value::as_str))
                .unwrap_or("")
                .to_string();
            let status = update
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("in_progress");
            let result = extract_tool_result(update);
            match status {
                "completed" | "failed" => (
                    vec![AgentEvent::ToolExecutionEnd {
                        tool_call_id,
                        tool_name,
                        result,
                        is_error: status == "failed",
                    }],
                    None,
                ),
                _ => (
                    vec![AgentEvent::ToolExecutionUpdate {
                        tool_call_id,
                        tool_name,
                        args: update
                            .get("rawInput")
                            .cloned()
                            .unwrap_or_else(|| json!({})),
                        partial_result: result,
                    }],
                    None,
                ),
            }
        }
        _ => (Vec::new(), None),
    }
}

fn extract_chunk_text(update: &Value) -> String {
    if let Some(content) = update.get("content") {
        if let Some(text) = content.get("text").and_then(Value::as_str) {
            return text.to_string();
        }
        if let Some(arr) = content.as_array() {
            let mut out = String::new();
            for item in arr {
                if let Some(t) = item.get("text").and_then(Value::as_str) {
                    out.push_str(t);
                }
            }
            return out;
        }
    }
    String::new()
}

fn extract_tool_result(update: &Value) -> Value {
    if let Some(raw_out) = update.get("rawOutput")
        && !raw_out.is_null()
    {
        return raw_out.clone();
    }
    if let Some(content) = update.get("content").and_then(Value::as_array) {
        let mut texts = Vec::new();
        for item in content {
            if let Some(text) = item
                .get("content")
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
            {
                texts.push(text.to_string());
            } else if let Some(text) = item.get("text").and_then(Value::as_str) {
                texts.push(text.to_string());
            }
        }
        if !texts.is_empty() {
            return json!({
                "content": [{ "type": "text", "text": texts.join("\n") }]
            });
        }
    }
    json!({})
}

/// Structured view of an incoming ACP `session/request_permission` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPermissionRequest {
    pub title: String,
    pub kind: String,
    pub raw_input: Option<String>,
    pub options: Vec<(String, String, String)>,
}

/// Policy decision for an incoming ACP `session/request_permission`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionDecision {
    AutoAllow(Option<String>),
    AutoDeny {
        option_id: Option<String>,
        reason: String,
    },
    AskUser,
}

/// Parses an ACP `session/request_permission` params object.
pub fn parse_permission_request(params: &Value) -> ParsedPermissionRequest {
    let tool_title = params
        .get("toolCall")
        .and_then(|tc| tc.get("title").and_then(Value::as_str))
        .unwrap_or("Permission requested");
    let tool_kind = params
        .get("toolCall")
        .and_then(|tc| tc.get("kind").and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    let raw_input = params
        .get("toolCall")
        .and_then(|tc| tc.get("rawInput"))
        .and_then(|v| serde_json::to_string_pretty(v).ok());
    let options = params
        .get("options")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|opt| {
                    let id = opt.get("optionId").and_then(Value::as_str)?.to_string();
                    let name = opt
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(&id)
                        .to_string();
                    let kind = opt
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    Some((id, name, kind))
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    ParsedPermissionRequest {
        title: tool_title.to_string(),
        kind: tool_kind,
        raw_input,
        options,
    }
}

/// Picks the best auto-approval option id for YOLO mode (`allow_always` > `allow_once`).
pub fn pick_auto_allow_option(options: &[(String, String, String)]) -> Option<String> {
    options
        .iter()
        .find(|(_, _, kind)| kind == "allow_always")
        .or_else(|| options.iter().find(|(_, _, kind)| kind == "allow_once"))
        .or_else(|| {
            options.iter().find(|(_, name, _)| {
                let lower = name.to_ascii_lowercase();
                lower.contains("allow") || lower.contains("approve")
            })
        })
        .map(|(id, _, _)| id.clone())
}

/// Picks the cleanest rejection option id when Nabla denies a permission
/// automatically (`reject_once` > `reject_always` > label match; `None` falls
/// back to ACP `"cancelled"`).
pub fn pick_reject_option(options: &[(String, String, String)]) -> Option<String> {
    options
        .iter()
        .find(|(_, _, kind)| kind == "reject_once")
        .or_else(|| options.iter().find(|(_, _, kind)| kind == "reject_always"))
        .or_else(|| {
            options.iter().find(|(_, name, _)| {
                let lower = name.to_ascii_lowercase();
                lower.contains("reject") || lower.contains("deny") || lower.contains("cancel")
            })
        })
        .map(|(id, _, _)| id.clone())
}

/// Returns `true` when an ACP permission request looks like a CLI's own native
/// subagent/swarm/workflow delegation tool (excluding Nabla's own MCP tools).
pub fn is_native_subagent_request(req: &ParsedPermissionRequest) -> bool {
    let lower_title = req.title.to_ascii_lowercase();
    let lower_kind = req.kind.to_ascii_lowercase();

    // Never block Nabla's own MCP orchestration tools.
    if lower_title.contains("nabla-browser")
        || lower_title.contains("subagent_run")
        || lower_title.contains("subagent_list")
        || lower_title.contains("run_agent")
    {
        return false;
    }

    let markers = [
        "invoke_subagent",
        "define_subagent",
        "manage_subagent",
        "run_workflow",
        "swarm",
        "subagent",
        "sub-agent",
        "spawn_agent",
        "dispatch_agent",
    ];
    if markers
        .iter()
        .any(|m| lower_title.contains(m) || lower_kind.contains(m))
    {
        return true;
    }

    // Claude Code names its native subagent tool `Agent` or `Task`.
    let trimmed = lower_title.trim();
    trimmed == "agent"
        || trimmed == "task"
        || trimmed.starts_with("agent:")
        || trimmed.starts_with("task:")
        || trimmed.starts_with("agent ")
        || trimmed.starts_with("task ")
}

/// Returns `true` when an ACP permission request mutates files or executes
/// commands, and therefore must be rejected in Nabla's `read` mode.
pub fn is_mutating_or_exec_request(req: &ParsedPermissionRequest) -> bool {
    let lower_kind = req.kind.to_ascii_lowercase();
    if matches!(
        lower_kind.as_str(),
        "edit" | "delete" | "move" | "execute" | "write"
    ) {
        return true;
    }
    if matches!(lower_kind.as_str(), "read" | "search" | "think" | "fetch") {
        return false;
    }
    let lower_title = req.title.to_ascii_lowercase();
    let mutating_markers = [
        "bash",
        "shell",
        "execute",
        "run_command",
        "run command",
        "terminal",
        "write",
        "edit",
        "delete",
        "remove",
        "patch",
        "create file",
        "modify",
    ];
    mutating_markers.iter().any(|m| lower_title.contains(m))
}

/// Applies Nabla's permission mode and ACP orchestration policy to a permission
/// request coming from an ACP child process.
pub fn decide_permission(
    mode: &str,
    orchestrate_via_nabla: bool,
    req: &ParsedPermissionRequest,
) -> PermissionDecision {
    if orchestrate_via_nabla && is_native_subagent_request(req) {
        return PermissionDecision::AutoDeny {
            option_id: pick_reject_option(&req.options),
            reason: "Blocked native subagent/orchestration request (configured to orchestrate via Nabla)."
                .to_string(),
        };
    }

    if mode == "read" && is_mutating_or_exec_request(req) {
        return PermissionDecision::AutoDeny {
            option_id: pick_reject_option(&req.options),
            reason: "Blocked write or command execution in Read-only permission mode.".to_string(),
        };
    }

    if mode == "yolo" {
        return PermissionDecision::AutoAllow(pick_auto_allow_option(&req.options));
    }

    PermissionDecision::AskUser
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_new_injects_nabla_mcp_endpoint() {
        let ep = Endpoint {
            url: "http://127.0.0.1:41234/mcp".to_string(),
            token: "secret-token".to_string(),
        };
        let req = build_session_new_request(2, "/tmp/ws", Some(&ep));
        assert_eq!(req["method"], "session/new");
        assert_eq!(req["params"]["mcpServers"][0]["name"], "nabla-browser");
        assert_eq!(req["params"]["mcpServers"][0]["type"], "http");
    }

    #[test]
    fn session_new_injects_stdio_bridge_for_agents_without_http_mcp() {
        let ep = Endpoint {
            url: "http://127.0.0.1:41234/mcp".to_string(),
            token: "secret-token".to_string(),
        };
        let bridge = StdioBridgeInvocation {
            program: std::path::PathBuf::from("/usr/bin/nabla"),
            args: vec![crate::mcp_server::STDIO_BRIDGE_FLAG.to_string()],
        };
        let req = build_session_new_request_with_transport(
            2,
            "/tmp/ws",
            Some(&ep),
            AcpMcpTransport::Stdio,
            Some(&bridge),
        );
        let server = &req["params"]["mcpServers"][0];
        assert_eq!(server["name"], "nabla-browser");
        assert_eq!(server["command"], "/usr/bin/nabla");
        assert_eq!(server["args"], json!(["--mcp-stdio-bridge"]));
        assert!(server.get("type").is_none());
        assert_eq!(
            server["env"],
            json!([
                { "name": "NABLA_MCP_URL", "value": "http://127.0.0.1:41234/mcp" },
                { "name": "NABLA_MCP_TOKEN", "value": "secret-token" }
            ])
        );
    }

    #[test]
    fn detects_http_mcp_capability_from_initialize_result() {
        assert!(agent_supports_http_mcp(&json!({
            "agentCapabilities": { "mcpCapabilities": { "http": true } }
        })));
        assert!(!agent_supports_http_mcp(&json!({
            "agentCapabilities": { "mcpCapabilities": { "http": false } }
        })));
        assert!(!agent_supports_http_mcp(&json!({})));
    }

    #[test]
    fn builds_set_model_and_handoff_prompt() {
        let sm = build_session_set_model_request(3, "sid-1", "gemini-4-neon-medium");
        assert_eq!(sm["method"], "session/set_model");
        assert_eq!(sm["params"]["modelId"], "gemini-4-neon-medium");

        let pr = build_session_prompt_request(
            4,
            "sid-1",
            "Continue",
            &[],
            Some("sys"),
            Some("<conversation_history>prev</conversation_history>"),
        );
        assert_eq!(pr["params"]["prompt"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn translates_text_and_thinking_chunks() {
        let text_params = json!({
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": "Hola" }
            }
        });
        let (events, chunk) = translate_session_update("42", &text_params);
        assert_eq!(chunk.as_deref(), Some("Hola"));
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn tool_call_update_without_title_emits_empty_name_so_original_is_kept() {
        let update_params = json!({
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "tc-1",
                "status": "completed",
                "rawOutput": { "stdout": "ok\n" }
            }
        });
        let (events, _) = translate_session_update("42", &update_params);
        assert_eq!(events.len(), 1);
        match &events[0] {
            AgentEvent::ToolExecutionEnd {
                tool_call_id,
                tool_name,
                result,
                is_error,
            } => {
                assert_eq!(tool_call_id, "tc-1");
                assert_eq!(tool_name, "");
                assert_eq!(result["stdout"], "ok\n");
                assert!(!is_error);
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn decide_permission_enforces_read_mode_and_nabla_orchestration() {
        let options = vec![
            ("allow".into(), "Allow once".into(), "allow_once".into()),
            ("reject".into(), "Reject once".into(), "reject_once".into()),
        ];

        // Native subagent tool is auto-denied when orchestrate_via_nabla is on (even in yolo).
        let subagent_req = ParsedPermissionRequest {
            title: "invoke_subagent".into(),
            kind: "other".into(),
            raw_input: None,
            options: options.clone(),
        };
        assert!(matches!(
            decide_permission("yolo", true, &subagent_req),
            PermissionDecision::AutoDeny {
                option_id: Some(ref id),
                ..
            } if id == "reject"
        ));
        // Allowed to auto-approve in yolo when orchestrate_via_nabla is off.
        assert_eq!(
            decide_permission("yolo", false, &subagent_req),
            PermissionDecision::AutoAllow(Some("allow".into()))
        );

        // Nabla's own MCP subagent tool is NOT treated as a native subagent.
        let nabla_subagent = ParsedPermissionRequest {
            title: "mcp__nabla-browser__subagent_run".into(),
            kind: "other".into(),
            raw_input: None,
            options: options.clone(),
        };
        assert_eq!(
            decide_permission("write", true, &nabla_subagent),
            PermissionDecision::AskUser
        );

        // Shell execution is auto-denied in read mode, asked in write mode, allowed in yolo.
        let shell_req = ParsedPermissionRequest {
            title: "Run cargo test".into(),
            kind: "execute".into(),
            raw_input: Some(r#"{"command":"cargo test"}"#.into()),
            options: options.clone(),
        };
        assert!(matches!(
            decide_permission("read", true, &shell_req),
            PermissionDecision::AutoDeny { .. }
        ));
        assert_eq!(
            decide_permission("write", true, &shell_req),
            PermissionDecision::AskUser
        );
        assert_eq!(
            decide_permission("yolo", true, &shell_req),
            PermissionDecision::AutoAllow(Some("allow".into()))
        );

        // Read-only requests are not auto-denied in read mode.
        let read_req = ParsedPermissionRequest {
            title: "Read file".into(),
            kind: "read".into(),
            raw_input: None,
            options,
        };
        assert_eq!(
            decide_permission("read", true, &read_req),
            PermissionDecision::AskUser
        );
    }
}
