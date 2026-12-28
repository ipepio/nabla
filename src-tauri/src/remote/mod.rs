//! Network tasks know nothing about Tauri commands. Only the main, local webview can manage links.
use nabla_remote::{Call, Events, Handler, Remote, ResponseFuture, Scope};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::oneshot;

struct Desktop(AppHandle);
impl Handler for Desktop {
    fn supports_model_switch(&self) -> bool {
        true
    }
    fn supports_folders(&self) -> bool {
        true
    }
    fn folders(&self, grant: nabla_remote::FolderGrant, call: Call) -> ResponseFuture {
        let app = self.0.clone();
        Box::pin(async move {
            crate::commands::remote_folders(app, grant, call)
                .await
                .map_err(|_| "Folder unavailable".to_owned())
        })
    }
    fn supports_tasks(&self) -> bool {
        self.0
            .try_state::<crate::tasks::Service>()
            .is_some_and(|s| s.inner().is_ok())
    }
    fn handle(&self, scope: Scope, call: Call) -> ResponseFuture {
        let app = self.0.clone();
        Box::pin(async move {
            let refresh = matches!(
                call,
                Call::Start { .. }
                    | Call::Open(_)
                    | Call::Stop(_)
                    | Call::SetModel { .. }
                    | Call::SetThinkingLevel { .. }
                    | Call::Answer { .. }
                    | Call::CancelQueued { .. }
                    | Call::SendPrompt { .. }
            );
            let task_change = match &call {
                Call::TaskPause { workspace_id, .. } | Call::TaskRun { workspace_id, .. } => {
                    Some(*workspace_id)
                }
                _ => None,
            };
            let result = crate::commands::remote_dispatch(&app, scope, call).await;
            if let Some(workspace) = task_change
                && result.is_ok()
            {
                notify_tasks(&app, workspace);
            }
            if refresh && result.is_ok() {
                app.state::<Events>().publish("", json!({"type":"changed"}));
            }
            // Errors from local commands can contain file paths, stderr or provider credentials.
            result.map_err(|_| {
                "Workstation refused the request. Refresh the session before retrying.".to_owned()
            })
        })
    }
}

/// The full local task event includes the draft and automation context. Publish only invalidation.
pub(crate) fn notify_tasks(app: &AppHandle, workspace_id: i64) {
    let events = app.state::<Events>();
    if events.has_listeners() {
        events.publish(
            "",
            json!({"type":"tasks_changed", "workspaceId":workspace_id}),
        );
    }
}

pub(crate) fn install(app: &AppHandle, dir: &Path, events: Events) {
    let handle = app.clone();
    let sink = Arc::new(
        move |peer_id: nabla_remote::EndpointId, update: nabla_remote::Update| {
            let _ = handle.emit_to(
                "main",
                "remote-event",
                json!({"peerId":peer_id,"update":update}),
            );
        },
    );
    app.manage(Queue::default());
    app.manage(events.clone());
    app.manage(Remote::new(
        dir.into(),
        Some(Arc::new(Desktop(app.clone()))),
        events,
        sink,
    ));
}

/// Only the workstation store knows about pending questions, compaction, and queued turns.
/// Emit a nonce, not an executable action. Take once, and discard expired or abandoned tickets.
#[derive(Serialize, Clone)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Task {
    State,
    Send {
        text: String,
        images: Vec<crate::image_input::PromptImage>,
    },
    Cancel {
        item_id: String,
    },
    Answer {
        question: Value,
        answer: Value,
    },
    Stopped,
    Created,
}
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub target: nabla_remote::Target,
    pub task: Task,
}
struct Ticket {
    job: Option<Job>,
    result: oneshot::Sender<Option<Value>>,
}
#[derive(Default)]
pub struct Queue(Mutex<HashMap<String, Ticket>>);
impl Queue {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Ticket>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn take(&self, id: &str) -> Option<Job> {
        let mut tickets = self.lock();
        let ticket = tickets.get_mut(id)?;
        if ticket.result.is_closed() {
            return None;
        }
        ticket.job.take()
    }
    pub fn reply(&self, id: &str, reply: Option<Value>) {
        if let Some(ticket) = self.lock().remove(id) {
            let _ = ticket.result.send(reply);
        }
    }
    pub async fn run(
        &self,
        app: &AppHandle,
        target: nabla_remote::Target,
        task: Task,
    ) -> Result<Value, String> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|_| "No request ID")?;
        let id = format!("{:032x}", u128::from_le_bytes(bytes));
        let (tx, rx) = oneshot::channel();
        {
            let mut tickets = self.lock();
            if tickets.len() >= 32 {
                return Err("Busy".into());
            }
            tickets.insert(
                id.clone(),
                Ticket {
                    job: Some(Job { target, task }),
                    result: tx,
                },
            );
        }
        struct Lease<'a>(&'a Queue, String);
        impl Drop for Lease<'_> {
            fn drop(&mut self) {
                self.0.lock().remove(&self.1);
            }
        }
        let lease = Lease(self, id);
        app.emit_to("main", "remote-job", &lease.1)
            .map_err(|e| e.to_string())?;
        tokio::time::timeout(std::time::Duration::from_secs(30), rx)
            .await
            .ok()
            .and_then(Result::ok)
            .flatten()
            .ok_or_else(|| "No workstation answer".into())
    }
}
