//! Local management commands are deliberately NOT variants of the remote protocol.
use super::{AppState, display_err, session_index::ensure_session_in_workspace};
use crate::remote::{Job, Queue, Task};
use nabla_remote::{Call, ClientAction, EndpointId, Remote, Scope, Target};
use serde_json::{Value, json};
use tauri::{Manager, State};

mod folders;
mod task_calls;
pub(crate) use folders::dispatch as remote_folders;

fn local(view: &tauri::Webview) -> Result<(), String> {
    if view.label() != "main" {
        return Err("Main webview required".into());
    }
    Ok(())
}
#[tauri::command]
pub async fn remote_client(
    webview: tauri::Webview,
    remote: State<'_, Remote>,
    action: ClientAction,
) -> Result<Value, String> {
    local(&webview)?;
    remote.client(action).await
}
#[tauri::command]
pub async fn remote_configure(
    webview: tauri::Webview,
    remote: State<'_, Remote>,
    enabled: bool,
    name: String,
    relay: Option<String>,
) -> Result<(), String> {
    local(&webview)?;
    remote.configure(enabled, name, relay).await
}
#[tauri::command]
pub async fn remote_offer(
    webview: tauri::Webview,
    remote: State<'_, Remote>,
) -> Result<Value, String> {
    use base64::prelude::{BASE64_STANDARD, Engine as _};
    local(&webview)?;
    let offer = remote.offer().await?;
    let svg = qrcode::QrCode::new(offer.code.as_bytes())
        .map_err(display_err)?
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(256, 256)
        .build();
    Ok(
        json!({"code":offer.code,"expiresAt":offer.expires_at,"qr":format!("data:image/svg+xml;base64,{}",BASE64_STANDARD.encode(svg))}),
    )
}
#[tauri::command]
pub async fn remote_decide(
    webview: tauri::Webview,
    remote: State<'_, Remote>,
    request_id: String,
    scope: Option<Scope>,
) -> Result<(), String> {
    local(&webview)?;
    remote.decide(request_id, scope).await
}
#[tauri::command]
pub async fn remote_grant(
    webview: tauri::Webview,
    remote: State<'_, Remote>,
    peer_id: EndpointId,
    scope: Option<Scope>,
) -> Result<(), String> {
    local(&webview)?;
    remote.grant(peer_id, scope).await
}
#[tauri::command]
pub async fn remote_workspace_folder(
    webview: tauri::Webview,
    remote: State<'_, Remote>,
    peer_id: EndpointId,
    change: nabla_remote::FolderChange,
) -> Result<(), String> {
    local(&webview)?;
    remote.change_folder(peer_id, change).await
}
#[tauri::command]
pub fn remote_take(
    webview: tauri::Webview,
    queue: State<'_, Queue>,
    id: String,
) -> Result<Option<Job>, String> {
    local(&webview)?;
    Ok(queue.take(&id))
}
#[tauri::command]
pub fn remote_reply(
    webview: tauri::Webview,
    queue: State<'_, Queue>,
    id: String,
    reply: Option<Value>,
) -> Result<(), String> {
    local(&webview)?;
    queue.reply(&id, reply);
    Ok(())
}

/// Do not expose local-only authorization requests, even to a controller. Validate
/// the answer against the workstation's pending question, never against a client-supplied title.
fn shareable(q: &Value) -> bool {
    if q["id"]
        .as_str()
        .is_some_and(|id| id.starts_with(crate::privilege::chat::PREFIX))
    {
        return false;
    }
    let summary = q.to_string().to_ascii_lowercase();
    summary.len() <= 16384
        && matches!(
            q["method"].as_str(),
            Some("confirm" | "select" | "input" | "editor")
        )
        && ![
            "administrator authorization",
            "sudo",
            "pkexec",
            "askpass",
            "admin_action",
            "admin_sudo",
            "password",
            "contraseña",
            "api_key",
            "api key",
            "access token",
            "bearer ",
            "settings.json",
            "auth.json",
            "mcp.json",
        ]
        .iter()
        .any(|key| summary.contains(key))
}
fn valid_answer(q: &Value, a: &Value) -> bool {
    if !shareable(q) || !a.as_object().is_some_and(|obj| obj.len() == 1) {
        return false;
    }
    if a["cancelled"] == true {
        return true;
    }
    match q["method"].as_str() {
        Some("confirm") => a["confirmed"].is_boolean(),
        Some("select") => {
            let Some(text) = a["value"].as_str() else {
                return false;
            };
            q["options"].as_array().is_some_and(|options| {
                options.contains(&a["value"])
                    || (q["allowCustom"] == true
                        && q["id"]
                            .as_str()
                            .is_some_and(|id| !id.starts_with("acp-perm-"))
                        && !text.trim().is_empty()
                        && text.len() <= 16_384)
            })
        }
        Some("input" | "editor") => a["value"].as_str().is_some_and(|s| s.len() <= 16384),
        _ => false,
    }
}
fn available(state: State<'_, AppState>) -> Result<Vec<Value>, String> {
    let mut models = Vec::new();
    for group in super::list_provider_models(state)? {
        for model in group.models.into_iter().filter(|m| m.enabled && !m.hidden) {
            models.push(json!({"provider":group.provider,"id":model.id,"name":model.name}));
        }
    }
    Ok(models)
}

/// Authorization was checked at stream admission. All existing-session operations additionally
/// validate the workspace/session pair, including those whose local API takes only the row id.
pub(crate) async fn remote_dispatch(
    app: &tauri::AppHandle,
    scope: Scope,
    call: Call,
) -> Result<Value, String> {
    if !scope.allows(&call) {
        return Err("Permission denied".into());
    }
    let state = app.state::<AppState>();
    let queue = app.state::<Queue>();
    let target = match &call {
        Call::Info | Call::Subscribe | Call::Folders { .. } | Call::OpenFolder { .. } => {
            return Err("Transport only".into());
        }
        Call::TaskList { .. }
        | Call::TaskHistory { .. }
        | Call::TaskRun { .. }
        | Call::TaskPause { .. }
        | Call::TaskCancel { .. }
        | Call::TaskAnswer { .. } => {
            return task_calls::dispatch(app, scope, call).await;
        }
        Call::Workspaces => {
            return Ok(json!(
                super::list_workspaces(state)?
                    .iter()
                    .map(|w| json!({"id":w.id,"name":w.name}))
                    .collect::<Vec<_>>()
            ));
        }
        Call::Sessions { workspace_id } => {
            let live: std::collections::HashSet<_> = super::live_session_ids(state.clone())?
                .into_iter()
                .collect();
            let rows: Vec<_> = super::list_sessions(state, *workspace_id)?
                .into_iter()
                .filter(|s| s.parent_session_id.is_none() && !s.is_task())
                .map(|s| json!({"id":s.id,"title":s.title,"live":live.contains(&s.id.to_string())}))
                .collect();
            return Ok(Value::Array(rows));
        }
        Call::Models => return Ok(json!(available(state)?)),
        Call::Start { workspace_id } => {
            let session = super::start_session(state, *workspace_id).await?;
            let target = Target {
                workspace_id: *workspace_id,
                session_id: session.session_id.parse().map_err(display_err)?,
            };
            let _ = queue.run(app, target.clone(), Task::Created).await;
            return Ok(json!(target));
        }
        Call::SendPrompt {
            workspace_id,
            session_id,
            ..
        } => Target {
            workspace_id: *workspace_id,
            session_id: *session_id,
        },
        Call::State(t)
        | Call::Model(t)
        | Call::Open(t)
        | Call::Stop(t)
        | Call::Subagents(t)
        | Call::History { target: t, .. }
        | Call::SetModel { target: t, .. }
        | Call::SetThinkingLevel { target: t, .. }
        | Call::CancelQueued { target: t, .. }
        | Call::Answer { target: t, .. } => t.clone(),
    };
    let row = ensure_session_in_workspace(&state.store, target.workspace_id, target.session_id)?;
    // Guessing a Task's session row must never bypass the run identity, clock or permission gate.
    if row.is_task() {
        return Err("Task runs require a run ID".into());
    }
    dispatch_session(app, state, queue, target, scope, call).await
}

async fn dispatch_session(
    app: &tauri::AppHandle,
    state: State<'_, AppState>,
    queue: State<'_, Queue>,
    target: Target,
    scope: Scope,
    call: Call,
) -> Result<Value, String> {
    let (ws, id) = (target.workspace_id, target.session_id);
    let key = id.to_string();
    match call {
        Call::History { before, .. } => {
            let cursor = before
                .map(serde_json::from_value)
                .transpose()
                .map_err(display_err)?;
            Ok(
                super::history::session_history_page(state, key, cursor, false)
                    .await?
                    .remote(),
            )
        }
        Call::State(_) => {
            let status = super::session_status(state, ws, id)?;
            let mut result = queue.run(app, target, Task::State).await?;
            if scope == Scope::Read {
                result["questions"] = json!([]);
            } else if let Some(list) = result["questions"].as_array_mut() {
                list.retain(shareable);
            }
            result["status"] = json!(status.status);
            Ok(result)
        }
        Call::Subagents(_) => Ok(json!(
            super::subagent_sessions_batch(state, ws, vec![id])
                .await?
                .iter()
                .flat_map(|g| g.children.iter())
                .map(|c| json!({"name":c.name,"status":c.status}))
                .collect::<Vec<_>>()
        )),
        Call::Model(_) => {
            let model = super::get_session_model(state.clone(), ws, id).await?;
            let handle = app.clone();
            let levels = tauri::async_runtime::spawn_blocking(move || {
                super::session_thinking_levels(handle.state(), ws, id).unwrap_or_default()
            })
            .await
            .map_err(display_err)?;
            Ok(json!({"model":model,"levels":levels}))
        }
        Call::Open(_) => {
            let session = super::open_session(state, key).await?;
            Ok(json!(session.status))
        }
        Call::Stop(_) => {
            super::stop_session(app.state(), state, ws, id).await?;
            queue.run(app, target, Task::Stopped).await
        }
        Call::SetModel {
            provider, model_id, ..
        } => {
            if !available(state.clone())?
                .iter()
                .any(|m| m["provider"] == provider && m["id"] == model_id)
            {
                return Err("Unavailable model".into());
            }
            Ok(json!(
                super::set_session_model(state, ws, id, provider, model_id).await?
            ))
        }
        Call::SetThinkingLevel { level, .. } => live_effort(state, ws, id, level),
        Call::SendPrompt { text, images, .. } => {
            if text.len() > 128 * 1024 || (text.trim().is_empty() && images.is_empty()) {
                return Err("Invalid prompt".into());
            }
            let images = images
                .into_iter()
                .map(serde_json::from_value)
                .collect::<Result<Vec<_>, _>>()
                .map_err(display_err)?;
            let images =
                crate::image_input::validate_prompt_images(&images).map_err(display_err)?;
            queue.run(app, target, Task::Send { text, images }).await
        }
        Call::CancelQueued { item_id, .. } => {
            queue.run(app, target, Task::Cancel { item_id }).await
        }
        Call::Answer {
            request_id, answer, ..
        } => {
            let snapshot = queue.run(app, target.clone(), Task::State).await?;
            let question = snapshot["questions"]
                .as_array()
                .and_then(|list| {
                    list.iter()
                        .find(|q| q["id"] == request_id && valid_answer(q, &answer))
                })
                .ok_or("No eligible question")?;
            queue
                .run(
                    app,
                    target,
                    Task::Answer {
                        question: question.clone(),
                        answer,
                    },
                )
                .await
        }
        _ => Err("Not a session command".into()),
    }
}

/// Unlike the local preference control, this must never persist the workstation's global default.
fn live_effort(
    state: State<'_, AppState>,
    ws: i64,
    id: i64,
    level: String,
) -> Result<Value, String> {
    let key = id.to_string();
    if !super::session_thinking_levels(state.clone(), ws, id)?.contains(&level) {
        return Err("Unsupported effort".into());
    }
    if let Some(agent) = state.acp.agent_id_for_session(&key) {
        let model = state.acp.model_id_for_session(&key).ok_or("Not running")?;
        let wire = crate::acp::catalog::resolve_wire_model(&agent, &model, Some(&level));
        state.acp.set_model(&key, &wire)?;
    } else {
        let fields = serde_json::Map::from_iter([("level".into(), json!(level))]);
        let response = state
            .runtime
            .send(&key, "set_thinking_level", fields)
            .map_err(display_err)?;
        if !response.success {
            return Err("Rejected effort".into());
        }
    }
    Ok(json!(level))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn admin_cannot_be_approved_by_an_answer_to_a_question() {
        let admin =
            json!({"id":"1","method":"confirm","title":"Nabla — Administrator authorization"});
        assert!(!valid_answer(&admin, &json!({"confirmed":true})));
        assert!(!shareable(
            &json!({"method":"select","message":"sudo example"})
        ));
        let select = json!({"id":"2","method":"select","options":["allow","deny"]});
        assert!(valid_answer(&select, &json!({"value":"allow"})));
        assert!(!valid_answer(&select, &json!({"value":"invented"})));
        let mut custom = select.clone();
        custom["allowCustom"] = json!(true);
        assert!(valid_answer(&custom, &json!({"value":"My own reply"})));
        assert!(!valid_answer(&custom, &json!({"value":"   "})));
        assert!(!valid_answer(&custom, &json!({"value":"A".repeat(16_385)})));
        custom["id"] = json!("acp-perm-3");
        assert!(!valid_answer(&custom, &json!({"value":"My own reply"})));
        assert!(!shareable(
            &json!({"method":"local_admin","id":"local-admin:1"})
        ));
        assert!(!shareable(
            &json!({"method":"confirm","id":"local-admin:1"})
        ));
        assert!(!valid_answer(
            &select,
            &json!({"confirmed":true,"value":"allow"})
        ));
    }
}
