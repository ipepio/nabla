use super::session_index::ensure_session_in_workspace;
use super::providers_api::models_path;
use super::session_info::live_core_model_info;
use super::{AppState, display_err, settings_file};
use crate::process::ProcessManager;
use crate::rpc::RuntimeStatus;
use crate::settings;
use crate::store::{SessionModelPair, SessionRow, Store};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::State;

// ── opt-in AI next-prompt suggestion ───────────────────────────────────────

/// Inputs the suggestion core needs, owned so the helper child can run on a
/// blocking worker without borrowing Tauri state.
pub(super) struct SuggestNextPromptEnv {
    pub(super) store: Store,
    pub(super) config_dir: PathBuf,
    pub(super) runtime: ProcessManager,
    pub(super) acp: crate::acp::AcpManager,
    pub(super) pi_agent_dir: PathBuf,
    pub(super) models: PathBuf,
    /// Injectable SDK resolution for tests; production resolves the bundled
    /// runtime through `pi_runtime`.
    pub(super) sdk: Option<crate::pi_runtime::ResolvedPiSdk>,
    pub(super) timeout: Duration,
}

/// The exact Pi model of one session for a suggestion. A live core child is the
/// authority on what it really runs; a stopped or spawning core session uses its
/// own persisted pair or legacy JSONL signal. ACP sessions and sessions with no
/// Pi model are refused instead of falling back to the global selector or an ACP
/// agent (no model substitution).
fn resolve_suggestion_session_model(
    store: &Store,
    runtime: &ProcessManager,
    row: &SessionRow,
) -> Result<Option<SessionModelPair>, String> {
    let key = row.id.to_string();
    if let Some(pair) = store.session_model(row.id).map_err(display_err)?
        && crate::acp::catalog::acp_agent_id(&pair.provider).is_some()
    {
        return Ok(None);
    }

    let status = runtime.status(&key).map(|snapshot| snapshot.status);
    if matches!(
        status,
        Some(RuntimeStatus::Ready) | Some(RuntimeStatus::Running)
    ) {
        let Some(info) = live_core_model_info(runtime, &key) else {
            return Ok(None);
        };
        if crate::acp::catalog::acp_agent_id(&info.provider).is_some() {
            return Ok(None);
        }
        return Ok(Some(SessionModelPair {
            provider: info.provider,
            model: info.id,
        }));
    }

    if let Some(pair) = store.session_model(row.id).map_err(display_err)? {
        return Ok(Some(pair));
    }
    if let Some((provider, model)) =
        crate::acp::transcript::latest_model_signal(Path::new(&row.pi_session_path))
    {
        if crate::acp::catalog::acp_agent_id(&provider).is_some() {
            return Ok(None);
        }
        return Ok(Some(SessionModelPair { provider, model }));
    }
    Ok(None)
}

/// Core of `suggest_next_prompt`, split out so tests can exercise opt-in
/// enforcement, model choice and bounded execution without a Tauri app handle.
pub(super) fn suggest_next_prompt_core(
    env: &SuggestNextPromptEnv,
    workspace_id: i64,
    session_id: i64,
    user_text: &str,
    assistant_text: &str,
) -> Result<Option<String>, String> {
    // Opt-in is enforced here, before validating or spawning anything: a
    // disabled preference answers null without touching model state or a child.
    let settings = settings::load(&settings_file(&env.config_dir)).map_err(display_err)?;
    if !settings.suggest_next_prompt {
        return Ok(None);
    }

    let row = ensure_session_in_workspace(&env.store, workspace_id, session_id)?;
    let Some(context) = crate::suggest_next_prompt::bound_context(user_text, assistant_text) else {
        return Ok(None);
    };

    // When the human explicitly selected a dedicated Pi model for next-prompt
    // suggestions in Settings, use it for both Pi and ACP sessions (no silent
    // substitution: this is an explicit preference). Otherwise keep the strict
    // rule: Pi sessions use their own session model and ACP sessions do not
    // substitute an unrelated Pi model (they can use native ACP suggestions).
    let pair = if let Some((provider, model)) =
        settings::parse_pi_model_pair(settings.suggest_next_prompt_model.as_deref())
    {
        SessionModelPair { provider, model }
    } else {
        let key = row.id.to_string();
        if env.acp.has_session(&key) {
            return Ok(None);
        }
        let Some(pair) = resolve_suggestion_session_model(&env.store, &env.runtime, &row)? else {
            return Ok(None);
        };
        if pair.provider.trim().is_empty()
            || pair.model.trim().is_empty()
            || crate::acp::catalog::acp_agent_id(&pair.provider).is_some()
        {
            return Ok(None);
        }
        pair
    };

    let Some(sdk) = env
        .sdk
        .clone()
        .or_else(|| crate::pi_runtime::resolve_pi_sdk(&settings.pi_binary))
    else {
        return Ok(None);
    };
    let Ok(helper_script) = crate::suggest_next_prompt::materialize_helper(&env.pi_agent_dir)
    else {
        return Ok(None);
    };
    let runtime = crate::suggest_next_prompt::HelperRuntime {
        program: sdk.node,
        helper_script,
        coding_agent_entry: sdk.coding_agent_entry,
        agent_dir: env.pi_agent_dir.clone(),
    };
    let request = crate::suggest_next_prompt::HelperRequest {
        provider: pair.provider,
        model_id: pair.model,
        user_text: context.user_text,
        assistant_text: context.assistant_text,
        auth_path: env
            .pi_agent_dir
            .join("auth.json")
            .to_string_lossy()
            .to_string(),
        models_path: env.models.to_string_lossy().to_string(),
        max_tokens: crate::suggest_next_prompt::MAX_OUTPUT_TOKENS,
        timeout_ms: crate::suggest_next_prompt::REQUEST_TIMEOUT_MS,
    };
    match crate::suggest_next_prompt::run_helper(&runtime, &request, env.timeout) {
        Ok(suggestion) => Ok(suggestion),
        // An optional suggestion degrades to absence; it never turns a chat
        // read into a failed command.
        Err(_) => Ok(None),
    }
}

/// Opt-in AI next-prompt suggestion for the composer.
///
/// Server-side opt-in is the first check: when `settings.suggestNextPrompt` is
/// false this returns `null` without spawning anything. The child is a bounded
/// one-shot Node helper using the embedded Pi SDK with either the explicitly
/// configured `settings.suggestNextPromptModel` (works for both Pi and ACP
/// sessions) or the session's actual Pi model (never ACP and never the global
/// chat default), no tools and no session history mutation. Only the two
/// supplied turn excerpts cross to it, never the composer draft.
#[tauri::command]
pub async fn suggest_next_prompt(
    state: State<'_, AppState>,
    workspace_id: i64,
    session_id: i64,
    user_text: String,
    assistant_text: String,
) -> Result<Option<String>, String> {
    let env = SuggestNextPromptEnv {
        store: state.store.clone(),
        config_dir: state.config_dir.clone(),
        runtime: state.runtime.clone(),
        acp: state.acp.clone(),
        pi_agent_dir: state.pi_agent_dir.clone(),
        models: models_path(&state),
        sdk: None,
        timeout: crate::suggest_next_prompt::HELPER_TIMEOUT,
    };
    tauri::async_runtime::spawn_blocking(move || {
        suggest_next_prompt_core(&env, workspace_id, session_id, &user_text, &assistant_text)
    })
    .await
    .map_err(|err| format!("suggest_next_prompt task failed: {err}"))?
}
