//! The wire vocabulary is closed. Never accept a Tauri command name or forward a remote payload to invoke.
use iroh::endpoint::{RecvStream, SendStream};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::io;

pub const ALPN: &[u8] = b"/nabla/remote/1";
pub const MAX_FRAME: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Read,
    Control,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Target {
    pub workspace_id: i64,
    pub session_id: i64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(
    tag = "method",
    content = "params",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Call {
    #[serde(rename = "host.info")]
    Info,
    #[serde(rename = "events.subscribe")]
    Subscribe,
    #[serde(rename = "workspaces.list")]
    Workspaces,
    // These are not add_workspace: the caller can only select a host-issued
    // grant id plus individual directory names, never an absolute host path.
    #[serde(rename = "workspaces.folders")]
    Folders {
        root_id: Option<String>,
        parts: Vec<String>,
        offset: u32,
    },
    #[serde(rename = "workspaces.openFolder")]
    OpenFolder { root_id: String, parts: Vec<String> },
    #[serde(rename = "sessions.list")]
    Sessions { workspace_id: i64 },
    #[serde(rename = "sessions.historyPage")]
    History {
        target: Target,
        before: Option<Value>,
    },
    #[serde(rename = "sessions.state")]
    State(Target),
    #[serde(rename = "sessions.model")]
    Model(Target),
    #[serde(rename = "sessions.subagents")]
    Subagents(Target),
    #[serde(rename = "models.list")]
    Models,
    #[serde(rename = "tasks.list")]
    TaskList {
        workspace_id: i64,
        before: Option<String>,
    },
    #[serde(rename = "tasks.historyPage")]
    TaskHistory {
        workspace_id: i64,
        run_id: String,
        before: Option<Value>,
    },
    #[serde(rename = "tasks.run")]
    TaskRun {
        workspace_id: i64,
        task_id: String,
        revision: u64,
        request_id: String,
    },
    // Intentionally not a boolean: a remote pause can never activate a schedule.
    #[serde(rename = "tasks.pause")]
    TaskPause {
        workspace_id: i64,
        task_id: String,
        revision: u64,
    },
    #[serde(rename = "tasks.cancel")]
    TaskCancel { workspace_id: i64, run_id: String },
    #[serde(rename = "tasks.answer")]
    TaskAnswer {
        workspace_id: i64,
        run_id: String,
        request_id: String,
        answer: Value,
    },
    #[serde(rename = "sessions.start")]
    Start { workspace_id: i64 },
    #[serde(rename = "sessions.open")]
    Open(Target),
    #[serde(rename = "sessions.stop")]
    Stop(Target),
    #[serde(rename = "sessions.sendPrompt")]
    SendPrompt {
        workspace_id: i64,
        session_id: i64,
        text: String,
        #[serde(default)]
        images: Vec<Value>,
    },
    #[serde(rename = "sessions.cancelQueued")]
    CancelQueued { target: Target, item_id: String },
    #[serde(rename = "sessions.setModel")]
    SetModel {
        target: Target,
        provider: String,
        model_id: String,
    },
    #[serde(rename = "sessions.setThinkingLevel")]
    SetThinkingLevel { target: Target, level: String },
    #[serde(rename = "sessions.answerUiRequest")]
    Answer {
        target: Target,
        request_id: String,
        answer: Value,
    },
}

impl Scope {
    pub fn allows(self, call: &Call) -> bool {
        use Call::*;
        match call {
            Info
            | Subscribe
            | Workspaces
            | Sessions { .. }
            | History { .. }
            | State(_)
            | Model(_)
            | Subagents(_)
            | TaskList { .. }
            | TaskHistory { .. }
            | Models => true,
            Folders { .. }
            | OpenFolder { .. }
            | TaskRun { .. }
            | TaskPause { .. }
            | TaskCancel { .. }
            | TaskAnswer { .. }
            | Start { .. }
            | Open(_)
            | Stop(_)
            | SendPrompt { .. }
            | CancelQueued { .. }
            | SetModel { .. }
            | SetThinkingLevel { .. }
            | Answer { .. } => self == Self::Control,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Hello {
    Pair {
        token: String,
        name: String,
        platform: String,
    },
    Connect,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Welcome {
    pub name: String,
    pub platform: String,
    pub scope: Scope,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    pub id: u64,
    pub call: Call,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reply {
    pub id: u64,
    pub result: Result<Value, String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Update {
    pub seq: u64,
    pub session_id: String,
    pub event: Value,
}

pub(crate) async fn write<T: Serialize>(tx: &mut SendStream, value: &T) -> io::Result<()> {
    write_body(tx, &serde_json::to_vec(value)?).await
}

pub(crate) async fn write_reply(tx: &mut SendStream, reply: Reply) -> io::Result<()> {
    let body = serde_json::to_vec(&reply)?;
    if body.len() > MAX_FRAME {
        return write(
            tx,
            &Reply {
                id: reply.id,
                result: Err("Response too large".into()),
            },
        )
        .await;
    }
    write_body(tx, &body).await
}

async fn write_body(tx: &mut SendStream, body: &[u8]) -> io::Result<()> {
    if body.len() > MAX_FRAME {
        return Err(io::Error::other("frame too large"));
    }
    tx.write_all(&(body.len() as u32).to_be_bytes())
        .await
        .map_err(io::Error::other)?;
    tx.write_all(body).await.map_err(io::Error::other)
}

pub(crate) async fn read<T: DeserializeOwned>(rx: &mut RecvStream) -> io::Result<T> {
    read_bounded(rx, MAX_FRAME).await
}

pub(crate) async fn read_bounded<T: DeserializeOwned>(
    rx: &mut RecvStream,
    limit: usize,
) -> io::Result<T> {
    let mut prefix = [0; 4];
    rx.read_exact(&mut prefix).await.map_err(io::Error::other)?;
    let len = length(u32::from_be_bytes(prefix), limit)?;
    let mut body = vec![0; len];
    rx.read_exact(&mut body).await.map_err(io::Error::other)?;
    Ok(serde_json::from_slice(&body)?)
}

pub(crate) fn length(size: u32, limit: usize) -> io::Result<usize> {
    let len = size as usize;
    if len == 0 || len > limit.min(MAX_FRAME) {
        return Err(io::Error::other("bad frame length"));
    }
    Ok(len)
}
