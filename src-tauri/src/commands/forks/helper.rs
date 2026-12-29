//! One-shot Pi SDK operations. The preview has no model or credentials. The
//! summarizer gets the reviewed excerpt, never a path or a handle to the chat.
use super::{AppState, checked_source, revision};
use crate::store::{SessionModelPair, Store};
use crate::suggest_next_prompt::{HelperRuntime, materialize_sdk_helper, run_sdk_helper};
use crate::{pi_runtime, settings};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ForkMessage {
    role: String,
    text: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    messages: Vec<ForkMessage>,
    source_chars: usize,
    truncated: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ForkPreview {
    revision: String,
    snapshot: Snapshot,
    model: Option<SessionModelPair>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SummaryRequest {
    pub(super) workspace_id: i64,
    pub(super) source_id: i64,
    pub(super) revision: String,
    pub(super) provider: String,
    pub(super) model_id: String,
    pub(super) text: String,
    pub(super) language: String,
}

/// One dialog per desktop. A late cancellation must never kill a new request.
#[derive(Default)]
pub(crate) struct Jobs(Mutex<Pending>);

#[derive(Default)]
struct Pending {
    active: Option<(String, Arc<AtomicBool>)>,
    // Tauri may deliver a synchronous Stop before its async command starts.
    cancelled: std::collections::VecDeque<String>,
}
impl Jobs {
    pub(super) fn begin(&self, id: &str) -> Result<Arc<AtomicBool>, String> {
        let mut current = super::super::lock(&self.0);
        if id.is_empty()
            || id.len() > 64
            || current.active.is_some()
            || current.cancelled.iter().any(|key| key == id)
        {
            return Err("busy".into());
        }
        let flag = Arc::new(AtomicBool::new(false));
        current.active = Some((id.to_owned(), flag.clone()));
        Ok(flag)
    }
    pub(super) fn finish(&self, id: &str) {
        let mut current = super::super::lock(&self.0);
        if current.active.as_ref().is_some_and(|(key, _)| key == id) {
            current.active = None;
        }
    }
    pub(super) fn cancel(&self, id: &str) {
        let mut current = super::super::lock(&self.0);
        if let Some((key, flag)) = current.active.as_ref()
            && key == id
        {
            flag.store(true, Ordering::Release);
            current.active = None;
        }
        if id.len() <= 64 {
            if current.cancelled.len() >= 32 {
                current.cancelled.pop_front();
            }
            current.cancelled.push_back(id.to_owned());
        }
    }
}

pub(super) struct Helper {
    store: Store,
    data: PathBuf,
    agent: PathBuf,
    config: PathBuf,
    models: PathBuf,
}
impl Helper {
    pub(super) fn new(state: &AppState) -> Self {
        Self {
            store: state.store.clone(),
            data: state.data_dir.clone(),
            agent: state.pi_agent_dir.clone(),
            config: super::super::settings_path(state),
            models: super::super::providers_api::models_path(state),
        }
    }

    fn runtime(&self) -> Result<HelperRuntime, String> {
        let settings = settings::load(&self.config).map_err(|_| "unavailable")?;
        let sdk = pi_runtime::resolve_pi_sdk(&settings.pi_binary).ok_or("missingSdk")?;
        let helper_script = materialize_sdk_helper(
            &self.agent,
            "nabla-fork.mjs",
            include_str!("../../../../resources/nabla-fork.mjs"),
        )
        .map_err(|_| "unavailable")?;
        Ok(HelperRuntime {
            program: sdk.node,
            helper_script,
            coding_agent_entry: sdk.coding_agent_entry,
            agent_dir: self.agent.clone(),
        })
    }

    pub(super) fn preview(
        &self,
        workspace: i64,
        id: i64,
        cancel: &AtomicBool,
    ) -> Result<ForkPreview, String> {
        let row = super::ensure_session_in_workspace(&self.store, workspace, id)
            .map_err(|_| "invalidSource")?;
        let revision = revision(&self.data, &row)?;
        let request = json!({"kind":"preview", "source":row.pi_session_path});
        let raw = run_sdk_helper(
            &self.runtime()?,
            &request,
            Duration::from_secs(30),
            Some(cancel),
        );
        checked_source(&self.store, &self.data, workspace, id, &revision)?;
        let snapshot: Snapshot =
            serde_json::from_str(&raw.map_err(|_| "unavailable")?).map_err(|_| "unavailable")?;
        let model = self.store.session_model(id).map_err(|_| "unavailable")?;
        Ok(ForkPreview {
            revision,
            snapshot,
            model,
        })
    }

    pub(super) fn summarize(
        &self,
        input: SummaryRequest,
        cancel: &AtomicBool,
    ) -> Result<String, String> {
        if !matches!(input.language.as_str(), "en" | "es")
            || input.text.trim().is_empty()
            || input.text.len() > 65536
        {
            return Err("invalidDraft".into());
        }
        let validate = || {
            checked_source(
                &self.store,
                &self.data,
                input.workspace_id,
                input.source_id,
                &input.revision,
            )
        };
        validate()?;
        let request = json!({"kind":"summarize","provider":input.provider,"modelId":input.model_id,
            "text":input.text,"language":input.language,"authPath":self.agent.join("auth.json"),"modelsPath":self.models});
        let raw = run_sdk_helper(
            &self.runtime()?,
            &request,
            Duration::from_secs(95),
            Some(cancel),
        )
        .map_err(|_| "summaryFailed")?;
        validate()?;
        let value: serde_json::Value = serde_json::from_str(&raw).map_err(|_| "summaryFailed")?;
        value["summary"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.encode_utf16().count() <= 12_000)
            .map(str::to_owned)
            .ok_or_else(|| "summaryFailed".into())
    }
}
