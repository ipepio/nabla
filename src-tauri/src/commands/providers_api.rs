use super::{AppState, display_err, settings_path};
use crate::providers::{
    ModelInfo as ProviderModelInfo, ModelOption, ProviderDraft, ProviderModelDraft, ProviderModels,
    ProviderSummary,
};
use crate::settings;
use std::path::{Path, PathBuf};
use tauri::State;

// ── model selector seam (S7) ────────────────────────────────────────────────

/// One choice of the model selector (S7): the id pi is spawned with and the
/// human-readable label. camelCase like every other payload.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
}

/// Models of the NaN provider, in the order the selector shows them.
/// Source: `~/.pi/agent/models.json`, `providers.nan` (id, name). This is a
/// durable constant on purpose: the selector must work without reading pi's own
/// configuration. Replace the constant with dynamic provider discovery when pi
/// exposes it.
const NAN_MODELS: &[(&str, &str)] = &[
    ("mimo-v2.6-flash", "MiMo V2.6 Flash (NaN)"),
    ("glm5.3-flash", "GLM 5.3 Flash (NaN)"),
    ("gemma4", "Gemma4 (NaN)"),
    ("qwen3.6", "qwen3.6 (NaN)"),
    ("qwen3.8-flash", "Qwen 3.8 Flash (NaN)"),
    ("deepseek-v4-flash", "deepseek (NaN)"),
    ("hy4", "Hy4 (NaN)"),
    ("deepseek-v4-pro", "DeepSeek V4 Pro (NaN)"),
    ("glm5.3", "GLM 5.3 (NaN)"),
    ("qwen3.8-max", "Qwen 3.8 Max (NaN)"),
    ("kimi-k3.1-pro", "Kimi K3.1 Pro (NaN)"),
];

/// S7: the models the selector offers. Synchronous and stateless on purpose:
/// the list is fixed until provider discovery exists.
#[tauri::command]
pub fn list_models() -> Result<Vec<ModelInfo>, String> {
    Ok(NAN_MODELS
        .iter()
        .map(|(id, name)| ModelInfo {
            id: id.to_string(),
            name: name.to_string(),
        })
        .collect())
}

// ── providers seam (S1-S4 of `providers-pane.md`) ───────────────────────────

/// Path of pi's provider configuration inside the user's home directory. One
/// resolver for reading and writing, so both target the `models.json` pi itself
/// reads (S3).
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn models_file(home_dir: &Path) -> PathBuf {
    crate::providers::models_path(home_dir)
}

pub(super) fn models_path(state: &AppState) -> PathBuf {
    state.pi_agent_dir.join("models.json")
}

/// Path of pi's cached provider catalog. Read-only: the union of
/// `list_provider_models` needs it, and nothing here writes it.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn catalog_file(home_dir: &Path) -> PathBuf {
    crate::providers::models_store_path(home_dir)
}

pub(super) fn catalog_path(state: &AppState) -> PathBuf {
    state.pi_agent_dir.join("models-store.json")
}

/// Path of pi's credentials file. Read-only too: it decides which catalog-only
/// providers are usable, and no token ever leaves `providers`.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn credentials_file(home_dir: &Path) -> PathBuf {
    crate::providers::auth_path(home_dir)
}

pub(super) fn credentials_path(state: &AppState) -> PathBuf {
    state.pi_agent_dir.join("auth.json")
}

/// S1: the providers pi knows. The api key is reduced to `has_api_key` (S4).
#[tauri::command]
pub fn list_providers(state: State<'_, AppState>) -> Result<Vec<ProviderSummary>, String> {
    crate::providers::read_providers(&models_path(&state)).map_err(display_err)
}

/// S3: backup, merge into `providers.<id>` and atomic write; answers with the
/// summary of what the file now holds.
#[tauri::command]
pub fn save_provider(
    state: State<'_, AppState>,
    draft: ProviderDraft,
) -> Result<ProviderSummary, String> {
    crate::providers::save_provider(&models_path(&state), &draft).map_err(display_err)
}

/// S2: `GET {baseUrl}/models` from Rust, so the api key never reaches the
/// webview and CORS/CSP stay out of the way.
#[tauri::command]
pub async fn discover_models(
    base_url: String,
    api_key: String,
) -> Result<Vec<ModelOption>, String> {
    crate::providers::discover_models(&base_url, &api_key)
        .await
        .map_err(display_err)
}

/// S2/S4: refreshes the model list of a provider that is already in pi's file.
///
/// The editor sends only the id: the base url and the api key are read from
/// `~/.pi/agent/models.json` inside Rust, so the key never crosses into the
/// webview just to list models. An unknown id, a non-http url and a remote
/// provider without a key are errors before any request; a provider on the
/// machine itself (`localhost`, `127.0.0.1`, `::1`) needs no key, which is the
/// normal case for llama.cpp, Ollama or a local vLLM. The answer is the same
/// `[{ id, name }]` the create form's discovery returns.
#[tauri::command]
pub async fn discover_provider_models(
    state: State<'_, AppState>,
    provider_id: String,
) -> Result<Vec<ModelOption>, String> {
    crate::providers::discover_provider_models(&models_path(&state), &provider_id)
        .await
        .map_err(display_err)
}

/// S3: removes one provider from pi's configuration, backup and atomic write
/// included. `true` means an entry was removed; an id the file does not have is
/// `false` and not an error, which keeps the delete idempotent (the same stance
/// `list_providers` takes: it never invents an entry). A malformed id is still
/// rejected before the file is touched.
#[tauri::command]
pub fn delete_provider(state: State<'_, AppState>, provider_id: String) -> Result<bool, String> {
    crate::providers::delete_provider(&models_path(&state), &provider_id).map_err(display_err)
}

/// S4: sets the api key of an existing provider in place, in pi's plain-text
/// file (the user's own decision). The entry is never created here and the
/// answer is the summary `list_providers` would report, so the pane refreshes
/// from what the file holds without ever receiving the key back.
#[tauri::command]
pub fn set_provider_key(
    state: State<'_, AppState>,
    provider_id: String,
    api_key: String,
) -> Result<ProviderSummary, String> {
    crate::providers::set_provider_key(&models_path(&state), &provider_id, &api_key)
        .map_err(display_err)
}

// ── models of one provider (S2, S3 of `models-by-provider.md`) ──────────────

/// S2: every provider with its models, read from pi's own `models.json` plus the
/// catalog pi caches in `models-store.json`.
///
/// This is what the grouped selector and the per-model editor are built on: a
/// provider with no models comes back with an empty list, a provider pi signed
/// in without ever writing `models.json` (openai, openai-codex) comes back from
/// the catalog, and the api key never crosses (the DTO has no field for it).
/// Every model says which file it came from (`source`: `configured` or
/// `catalog`), which is what tells the UI whether it may be edited. A missing or
/// corrupt catalog is not an error: it only contributes no catalog providers.
///
/// S1/S2 of `model-visibility.md`: a catalogue-only provider is listed only when
/// pi's `auth.json` proves the human signed in to it (the cache alone is not
/// evidence), and every model carries `hidden`, read from this app's settings so
/// the selector can leave a hidden model out. A corrupt settings file cannot blank
/// the listing: it only hides nothing.
#[tauri::command]
pub fn list_provider_models(state: State<'_, AppState>) -> Result<Vec<ProviderModels>, String> {
    let mut providers = crate::providers::read_provider_models_with_catalog(
        &models_path(&state),
        &catalog_path(&state),
        &credentials_path(&state),
    )
    .map_err(display_err)?;
    let hidden = settings::load(&settings_path(&state))
        .map(|settings| settings.hidden_models)
        .unwrap_or_default();
    providers.extend(crate::acp::catalog::provider_models(&state.data_dir));
    crate::providers::apply_hidden_models(&mut providers, &hidden);
    Ok(providers)
}

/// S2/S3 of `model-visibility.md`: hides or unhides one model of one provider.
///
/// Hiding is Nabla's own setting, written to `settings.json` through the same
/// writer every other preference uses: pi's `models.json` and cached catalogue
/// are read-only, so a catalogue model is hideable exactly like a configured one.
/// The answer is whether the file changed, so hiding twice (or unhiding a visible
/// model) is a successful no-op that rewrites nothing. A blank provider or model
/// id is rejected before the file is touched.
#[tauri::command]
pub fn set_model_hidden(
    state: State<'_, AppState>,
    provider: String,
    model_id: String,
    hidden: bool,
) -> Result<bool, String> {
    settings::set_hidden_model(&settings_path(&state), &provider, &model_id, hidden)
        .map_err(display_err)
}

/// S3: writes one model inside `providers.<provider>.models` — backup, merge and
/// atomic write. The answer is the entry as the file now holds it, so the editor
/// refreshes from what was written. The provider must already exist; nothing is
/// invented here.
#[tauri::command]
pub fn update_provider_model(
    state: State<'_, AppState>,
    draft: ProviderModelDraft,
) -> Result<ProviderModelInfo, String> {
    crate::providers::update_provider_model(&models_path(&state), &draft).map_err(display_err)
}

/// S3: removes one model from one provider, backup and atomic write included.
/// `true` means an entry was removed; a provider or model the file does not have
/// is `false`, which keeps the delete idempotent. A malformed id is still
/// rejected before the file is touched.
#[tauri::command]
pub fn remove_provider_model(
    state: State<'_, AppState>,
    provider: String,
    model_id: String,
) -> Result<bool, String> {
    crate::providers::remove_provider_model(&models_path(&state), &provider, &model_id)
        .map_err(display_err)
}
