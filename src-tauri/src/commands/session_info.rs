use super::providers_api::{catalog_path, credentials_path, models_path};
use super::session_index::{ensure_session_in_workspace, unknown_session};
use super::{AppState, display_err, settings_file};
use crate::mcp_server::RegistrationGate;
use crate::process::ProcessManager;
use crate::rpc::RuntimeStatus;
use crate::settings;
use crate::store::{SessionModelPair, SessionRow, Store};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::State;

/// The model one session uses (S2 of `models-by-provider.md`, v8). A live child
/// answers with its own `Model`, so an alias becomes the model it names; a
/// paused or spawning session answers from its persisted pair. Either way the
/// panel gets the choice of this id, never the global selector.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionModelInfo {
    /// Provider the model belongs to: model ids are provider-scoped, so a
    /// switch that answered only the id would be ambiguous.
    pub provider: String,
    pub id: String,
    /// Human label. pi always sends one; a blank falls back to the id so the
    /// selector never shows an empty name.
    pub name: String,
}

/// Paths the session-model metadata reads. One struct so the command and its
/// tests resolve names the same way instead of each assembling pi's catalogues.
pub(super) struct SessionModelLookup<'a> {
    pub(super) store: &'a Store,
    pub(super) config_dir: &'a Path,
    pub(super) data_dir: &'a Path,
    pub(super) models: &'a Path,
    pub(super) catalog: &'a Path,
    pub(super) credentials: &'a Path,
    /// Live core supervisor, when the caller wants the child's own answer.
    pub(super) runtime: Option<&'a ProcessManager>,
    /// Live ACP supervisor, for the same question on an ACP session.
    pub(super) acp: Option<&'a crate::acp::AcpManager>,
}

/// The per-session pair resolved from the store, or fixed once from pi's JSONL
/// and then the global settings. A stored row always wins, including while the
/// session is stopped or spawning: that is what makes the answer exact for one
/// id instead of "whatever the selector says today".
pub(super) fn resolve_session_model_pair(
    store: &Store,
    config_dir: &Path,
    row: &SessionRow,
) -> Result<SessionModelPair, String> {
    if let Some(pair) = store.session_model(row.id).map_err(display_err)? {
        return Ok(pair);
    }

    // A legacy session is the only case that reads pi's file: `model_change`
    // and valid ACP response metadata are the evidence of what it last ran.
    let from_file = crate::acp::transcript::latest_model_signal(Path::new(&row.pi_session_path));
    let candidate = match from_file {
        Some((provider, model)) => {
            // An ACP turn records the wire id the agent used (`…-low`, `…-max`),
            // while the catalogue and the picker speak base ids. `default` is a
            // real choice and is kept untouched.
            let model =
                if crate::acp::catalog::acp_agent_id(&provider).is_some() && model != "default" {
                    crate::acp::catalog::split_effort_suffix(&model, &model).0
                } else {
                    model
                };
            SessionModelPair { provider, model }
        }
        None => {
            // Last fallback for a legacy row with no signal. It is fixed below,
            // so a later global change never rewrites this session's history.
            let settings = settings::load(&settings_file(config_dir)).map_err(display_err)?;
            if settings.provider.trim().is_empty() || settings.model.trim().is_empty() {
                return Err(format!(
                    "cannot resolve the model of session {}: no model signal and no global default",
                    row.id
                ));
            }
            SessionModelPair {
                provider: settings.provider,
                model: settings.model,
            }
        }
    };

    store
        .ensure_session_model(row.id, &candidate.provider, &candidate.model)
        .map_err(display_err)?
        .ok_or_else(|| unknown_session(&row.id.to_string()))
}

/// Human label of a pair, read from pi's catalogues when they know it. A model
/// the catalogues do not list keeps its id: a label is never invented.
fn model_display_name(
    provider: &str,
    model_id: &str,
    models: &Path,
    catalog: &Path,
    credentials: &Path,
    data_dir: &Path,
) -> String {
    if model_id == "default"
        && let Some(agent_id) = crate::acp::catalog::acp_agent_id(provider)
        && let Ok(spec) = crate::acp::catalog::resolve_launch(data_dir, agent_id)
    {
        return spec.name;
    }
    let mut providers =
        crate::providers::read_provider_models_with_catalog(models, catalog, credentials)
            .unwrap_or_default();
    providers.extend(crate::acp::catalog::provider_models(data_dir));
    if let Some(model) = providers
        .iter()
        .find(|entry| entry.provider == provider)
        .and_then(|entry| entry.models.iter().find(|model| model.id == model_id))
        && !model.name.trim().is_empty()
    {
        return model.name.clone();
    }
    model_id.to_string()
}

/// S2 of `models-by-provider.md`: reads the model pi named in its answer.
///
/// The response's `data` is pi's own `Model`, so its `provider`/`id`/`name` are
/// the effective ones. The requested pair stands in only when the answer names
/// none (an older or newer pi): the switch still happened, and the words the UI
/// sent are the best available label for it.
pub(super) fn model_info_from_data(
    data: Option<&serde_json::Value>,
    provider: &str,
    model_id: &str,
) -> SessionModelInfo {
    let field = |key: &str| -> Option<String> {
        data?
            .get(key)?
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    };
    let id = field("id").unwrap_or_else(|| model_id.to_string());
    let name = field("name").unwrap_or_else(|| id.clone());
    SessionModelInfo {
        provider: field("provider").unwrap_or_else(|| provider.to_string()),
        id,
        name,
    }
}

/// The model a live core child names on `get_state`. `None` when it is not
/// live or does not answer with a complete model: the caller then falls back to
/// the session's persisted pair instead of inventing one.
pub(super) fn live_core_model_info(
    runtime: &ProcessManager,
    key: &str,
) -> Option<SessionModelInfo> {
    let status = runtime.status(key)?.status;
    if !matches!(status, RuntimeStatus::Ready | RuntimeStatus::Running) {
        return None;
    }
    let response = runtime
        .send(key, "get_state", serde_json::Map::new())
        .ok()?;
    if !response.success {
        return None;
    }
    let model = response.data.as_ref()?.get("model")?;
    let info = model_info_from_data(Some(model), "", "");
    if info.provider.trim().is_empty() || info.id.trim().is_empty() {
        return None;
    }
    Some(info)
}

fn live_acp_model_info(lookup: &SessionModelLookup<'_>, key: &str) -> Option<SessionModelInfo> {
    let acp = lookup.acp?;
    let snapshot = acp.status(key)?;
    if !matches!(
        snapshot.status,
        RuntimeStatus::Ready | RuntimeStatus::Running
    ) {
        return None;
    }
    let agent_id = acp.agent_id_for_session(key)?;
    let live = acp.model_id_for_session(key)?;
    let model = if live == "default" {
        live
    } else {
        crate::acp::catalog::split_effort_suffix(&live, &live).0
    };
    let provider = crate::acp::catalog::runtime_key(&agent_id);
    Some(SessionModelInfo {
        name: model_display_name(
            &provider,
            &model,
            lookup.models,
            lookup.catalog,
            lookup.credentials,
            lookup.data_dir,
        ),
        provider,
        id: model,
    })
}

/// The body of `get_session_model`: resolve exactly one indexed session of one
/// workspace. A live child answers first; otherwise the session's own pair wins
/// over the global selector.
pub(super) fn session_model_info_for(
    lookup: &SessionModelLookup<'_>,
    workspace_id: i64,
    session_id: i64,
) -> Result<SessionModelInfo, String> {
    let row = ensure_session_in_workspace(lookup.store, workspace_id, session_id)?;
    let pair = resolve_session_model_pair(lookup.store, lookup.config_dir, &row)?;
    let key = row.id.to_string();

    // A live child is the only authority on the model it really runs: pi may
    // have written its own `model_change`, and an ACP agent may have answered
    // with a wire id. That answer is returned and fixed on the session row.
    let live = lookup
        .runtime
        .and_then(|runtime| live_core_model_info(runtime, &key))
        .or_else(|| live_acp_model_info(lookup, &key));
    if let Some(info) = live {
        if info.provider != pair.provider || info.id != pair.model {
            let _ = lookup
                .store
                .set_session_model(row.id, &info.provider, &info.id);
        }
        return Ok(info);
    }

    Ok(SessionModelInfo {
        name: model_display_name(
            &pair.provider,
            &pair.model,
            lookup.models,
            lookup.catalog,
            lookup.credentials,
            lookup.data_dir,
        ),
        provider: pair.provider,
        id: pair.model,
    })
}

/// S2: the human's new model, applied to this session without a respawn when it
/// is live and persisted as this session's choice in every case. A stopped
/// session is a write only; its next open uses the pair.
#[derive(Clone)]
pub(super) struct SessionModelSwitchEnv {
    pub(super) store: Store,
    pub(super) runtime: ProcessManager,
    pub(super) acp: crate::acp::AcpManager,
    pub(super) config_dir: PathBuf,
    pub(super) data_dir: PathBuf,
    pub(super) mcp_registration: Arc<RegistrationGate>,
    pub(super) mcp: Option<crate::mcp_server::Endpoint>,
    pub(super) models: PathBuf,
    pub(super) catalog: PathBuf,
    pub(super) credentials: PathBuf,
}

impl SessionModelSwitchEnv {
    pub(super) fn display_name(&self, provider: &str, model_id: &str) -> String {
        model_display_name(
            provider,
            model_id,
            &self.models,
            &self.catalog,
            &self.credentials,
            &self.data_dir,
        )
    }

    pub(super) fn persist(
        &self,
        session_id: i64,
        provider: &str,
        model_id: &str,
    ) -> Result<(), String> {
        if self
            .store
            .set_session_model(session_id, provider, model_id)
            .map_err(display_err)?
        {
            Ok(())
        } else {
            Err(unknown_session(&session_id.to_string()))
        }
    }

    /// Whether `(provider, model_id)` is present in the current on-disk
    /// `models.json` or cached provider catalogue. Used to distinguish a
    /// newly configured model (absent only from a live `pi` child's startup
    /// snapshot) from an actually nonexistent model id.
    pub(super) fn model_exists_on_disk(&self, provider: &str, model_id: &str) -> bool {
        crate::providers::read_provider_models_with_catalog(
            &self.models,
            &self.catalog,
            &self.credentials,
        )
        .unwrap_or_default()
        .iter()
        .any(|entry| {
            entry.provider == provider
                && entry
                    .models
                    .iter()
                    .any(|model| model.enabled && model.id == model_id)
        })
    }
}

/// Matches pi's RPC `set_model` error when the requested pair is missing from
/// the child's startup `ModelRegistry` snapshot (`Model not found: <p>/<m>`).
pub(super) fn is_model_not_found_error(err: &str) -> bool {
    err.to_ascii_lowercase().contains("model not found")
}

/// v8: the model this exact session uses, even when it is stopped or spawning.
/// The answer comes from the session's own metadata (or its legacy JSONL signal),
/// never from the global selector, so two sessions can report two different
/// pairs while `settings.json` says a third.
#[tauri::command]
pub async fn get_session_model(
    state: State<'_, AppState>,
    workspace_id: i64,
    session_id: i64,
) -> Result<SessionModelInfo, String> {
    let store = state.store.clone();
    let runtime = state.runtime.clone();
    let acp = state.acp.clone();
    let config_dir = state.config_dir.clone();
    let data_dir = state.data_dir.clone();
    let models = models_path(&state);
    let catalog = catalog_path(&state);
    let credentials = credentials_path(&state);
    tauri::async_runtime::spawn_blocking(move || {
        let lookup = SessionModelLookup {
            store: &store,
            config_dir: &config_dir,
            data_dir: &data_dir,
            models: &models,
            catalog: &catalog,
            credentials: &credentials,
            runtime: Some(&runtime),
            acp: Some(&acp),
        };
        session_model_info_for(&lookup, workspace_id, session_id)
    })
    .await
    .map_err(|err| format!("the session model lookup could not run: {err}"))?
}
