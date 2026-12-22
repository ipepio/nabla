//! Address a Task by its host workspace and immutable run ID, never by a client-provided path.
use super::{AppState, Queue, Task, display_err, shareable, valid_answer};
use crate::commands::{history, tasks};
use crate::tasks::{
    Host, Service,
    model::{Run, Status, validate_id},
    remote::RunSummary,
};
use nabla_remote::{Call, Scope, Target};
use serde_json::{Value, json};
use std::sync::Arc;
use tauri::{AppHandle, Manager};

pub(super) async fn dispatch(app: &AppHandle, scope: Scope, call: Call) -> Result<Value, String> {
    let host = tasks::host(&app.state::<Service>())?.clone();
    match call {
        Call::TaskHistory {
            workspace_id,
            run_id,
            before,
        } => {
            let run = host.run(workspace_id, &run_id)?;
            detail(app, &host, run, before, scope).await
        }
        Call::TaskAnswer {
            workspace_id,
            run_id,
            request_id,
            answer,
        } => {
            let run = host.run(workspace_id, &run_id)?;
            let target = binding(&host, &run)?;
            let (pending, _) = questions(app, &host, &run, &target).await?;
            let question = pending
                .into_iter()
                .find(|q| q["id"] == request_id && valid_answer(q, &answer))
                .ok_or("No eligible Task question")?;
            // Same one-shot lease as the local UI. answer_ui_request rechecks the live Task
            // and its deadline under the runner lock and retires the workstation ticket.
            app.state::<Queue>()
                .run(app, target, Task::Answer { question, answer })
                .await
        }
        other => tauri::async_runtime::spawn_blocking(move || manage(&host, other))
            .await
            .map_err(display_err)?,
    }
}

fn manage(host: &Arc<Host>, call: Call) -> Result<Value, String> {
    match call {
        Call::TaskList {
            workspace_id,
            before,
        } => Ok(json!(host.remote_board(workspace_id, before.as_deref())?)),
        Call::TaskRun {
            workspace_id,
            task_id,
            revision,
            request_id,
        } => {
            validate_id(&request_id, "remote request")?;
            // A linked device cannot forge a scheduler claim, choose an engine or change the draft.
            let request = format!("remote-{request_id}");
            let run = host.start(workspace_id, &task_id, revision, &request, None, false)?;
            Ok(json!(RunSummary::from(&run)))
        }
        Call::TaskPause {
            workspace_id,
            task_id,
            revision,
        } => {
            host.change(workspace_id, &task_id, revision, Some(true))?;
            Ok(json!(true))
        }
        Call::TaskCancel {
            workspace_id,
            run_id,
        } => {
            let run = host.run(workspace_id, &run_id)?;
            if run.status.terminal() {
                return Err("Run already closed".into());
            }
            binding(host, &run)?;
            host.end(workspace_id, &run_id, true)?;
            Ok(json!(true))
        }
        _ => Err("Not a Task operation".into()),
    }
}

fn binding(host: &Host, run: &Run) -> Result<Target, String> {
    let row = host.bound_session(run)?;
    Ok(Target {
        workspace_id: row.workspace_id,
        session_id: row.id,
    })
}

async fn questions(
    app: &AppHandle,
    host: &Host,
    run: &Run,
    target: &Target,
) -> Result<(Vec<Value>, Option<i64>), String> {
    if run.status != Status::WaitingForUser {
        return Ok((Vec::new(), None));
    }
    let snapshot = app
        .state::<Queue>()
        .run(app, target.clone(), Task::State)
        .await?;
    let mut pending = Vec::new();
    let mut expires = None;
    for q in snapshot["questions"].as_array().into_iter().flatten() {
        if shareable(q)
            && let Some(id) = q["id"].as_str()
            && let Some(until) = host.response_deadline(target.session_id, id)
        {
            expires = Some(until);
            pending.push(q.clone());
        }
    }
    Ok((pending, expires))
}

async fn detail(
    app: &AppHandle,
    host: &Host,
    run: Run,
    before: Option<Value>,
    scope: Scope,
) -> Result<Value, String> {
    let target = binding(host, &run)?;
    let cursor = before
        .map(serde_json::from_value)
        .transpose()
        .map_err(display_err)?;
    // No open_session: even a closed run is inspected without launching any child.
    let mut page = history::session_history_page(
        app.state::<AppState>(),
        target.session_id.to_string(),
        cursor,
        false,
    )
    .await?
    .remote();
    // User messages contain the expanded automation prompt, including local input files and notes.
    if let Some(messages) = page["messages"].as_array_mut() {
        messages.retain(|m| m["role"] == "assistant");
    }
    let (pending, expires) = match scope {
        Scope::Read => (Vec::new(), None),
        Scope::Control => questions(app, host, &run, &target).await?,
    };
    Ok(json!({"run":RunSummary::from(&run),"page":page,"questions":pending,"expiresAt":expires}))
}
