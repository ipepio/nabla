use super::session_index::now_iso;
use super::{AppState, display_err, settings_path};
use crate::cli::{PiAuthStatus, PiCliResult};
use crate::store::{ProviderStatusRow, Store};
use crate::{cli, settings};
use std::sync::Arc;
use std::time::Duration;
use tauri::State;

// ── pi CLI bridge (S1-S4 of `pi-cli-bridge.md`) ─────────────────────────────

/// S1/S2: runs one allowlisted `pi` invocation with a mandatory deadline and
/// bounded output. The allowlist, the argv-only spawn and the kill on timeout
/// live in `cli`, so no command can bypass them.
#[tauri::command]
pub async fn pi_cli_run(
    state: State<'_, AppState>,
    args: Vec<String>,
    timeout_ms: Option<u64>,
) -> Result<PiCliResult, String> {
    let settings_file = settings_path(&state);
    tauri::async_runtime::spawn_blocking(move || {
        let settings = settings::load(&settings_file).map_err(display_err)?;
        // The binary resolution is the one the runtime already uses (S1):
        // `settings.pi_binary`, never a path invented here.
        let timeout = timeout_ms
            .map(Duration::from_millis)
            .unwrap_or_else(|| Duration::from_millis(cli::DEFAULT_TIMEOUT_MS));
        cli::run(&args, timeout, &settings.pi_binary).map_err(display_err)
    })
    .await
    .map_err(|err| format!("pi cli task failed: {err}"))?
}

/// S3: starts an interactive `pi` invocation — the OAuth device-code login — and
/// answers with the session id its `pi-cli` events carry. No timeout: the human
/// decides when the flow ends.
#[tauri::command]
pub fn pi_cli_start(state: State<'_, AppState>, args: Vec<String>) -> Result<String, String> {
    let settings = settings::load(&settings_path(&state)).map_err(display_err)?;
    state
        .cli
        .start(&args, &settings.pi_binary, Arc::clone(&state.cli_sink))
        .map_err(display_err)
}

/// S3: pastes the returned device code into the live child's stdin. `false`
/// means the session is unknown or already finished, which is not an error.
#[tauri::command]
pub fn pi_cli_write(
    state: State<'_, AppState>,
    cli_session_id: String,
    text: String,
) -> Result<bool, String> {
    state.cli.write(&cli_session_id, &text).map_err(display_err)
}

/// S3: kills the live child and forgets the session. Idempotent, like `stop`.
#[tauri::command]
pub fn pi_cli_stop(state: State<'_, AppState>, cli_session_id: String) -> Result<bool, String> {
    state.cli.stop(&cli_session_id).map_err(display_err)
}

/// S4: the typed account state of one provider, read from pi's own answer.
/// Credentials stay in pi's `auth.json`: this command never sees a secret.
#[tauri::command]
pub async fn pi_auth_check(
    state: State<'_, AppState>,
    provider: String,
) -> Result<PiAuthStatus, String> {
    let settings_file = settings_path(&state);
    tauri::async_runtime::spawn_blocking(move || {
        let settings = settings::load(&settings_file).map_err(display_err)?;
        let result = cli::run(
            &cli::auth_check_args(&provider),
            Duration::from_millis(cli::DEFAULT_TIMEOUT_MS),
            &settings.pi_binary,
        )
        .map_err(display_err)?;
        // A probe that ran out of time says nothing about the account: report it as
        // unknown instead of inventing a login state.
        Ok(cli::auth_status_from_result(&provider, &result))
    })
    .await
    .map_err(|err| format!("auth check task failed: {err}"))?
}

/// R1/S2 of `providers-pane-refinements.md`: the typed account state of many
/// providers in one IPC, probed concurrently with a bounded pool. Six providers
/// that each boot the CLI cost ~7 s one by one and two waves here.
///
/// It never fails per provider: an entry that times out, answers garbage or
/// cannot be spawned is `unknown`, so one broken provider never blanks the pane.
///
/// **Side effect (S5):** every answer is also written to the store as the last
/// known state of its provider, best effort. Writing is a cache warm-up, never a
/// precondition: a failed write is dropped and the probe still answers with what
/// it observed. The return shape is unchanged on purpose, so the UI keeps reading
/// one contract.
#[tauri::command]
pub async fn pi_auth_check_many(
    state: State<'_, AppState>,
    providers: Vec<String>,
) -> Result<Vec<PiAuthStatus>, String> {
    let settings_file = settings_path(&state);
    let store = state.store.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let settings = settings::load(&settings_file).map_err(display_err)?;
        let statuses = cli::auth_check_many(
            &providers,
            Duration::from_millis(cli::DEFAULT_TIMEOUT_MS),
            &settings.pi_binary,
        );
        // After the probe, never before: the pane gets its answer even if the store
        // is busy or broken.
        persist_provider_statuses(&store, &statuses);
        Ok(statuses)
    })
    .await
    .map_err(|err| format!("auth check task failed: {err}"))?
}

/// S5: the account state the last probe left behind, read straight from
/// `nabla.db`. Pure read: it spawns nothing, so painting the pane costs one
/// query instead of ~1.15 s per provider. The UI paints these first and lets
/// `pi_auth_check_many` correct them in the background.
#[tauri::command]
pub fn cached_provider_statuses(
    state: State<'_, AppState>,
) -> Result<Vec<ProviderStatusRow>, String> {
    cached_provider_statuses_for(&state.store)
}

/// The store read behind `cached_provider_statuses`, split out so it is testable
/// without a Tauri `State` — the same shape `session_transcript` uses.
pub(super) fn cached_provider_statuses_for(
    store: &Store,
) -> Result<Vec<ProviderStatusRow>, String> {
    store.list_provider_status().map_err(display_err)
}

/// S5: stores every probe answer as the last known state of its provider.
///
/// Best effort by design: the probe answer is the product and this is a cache,
/// so a write that fails is dropped instead of failing the call. It is not
/// silent inside the store — `cached_provider_statuses` reports a broken cache to
/// whoever reads it.
pub(super) fn persist_provider_statuses(store: &Store, statuses: &[PiAuthStatus]) {
    // One timestamp for the batch: every entry was answered by the same probe.
    let checked_at = now_iso();
    for status in statuses {
        let _ = store.upsert_provider_status(
            &status.provider,
            auth_state_label(status.state),
            status.credential,
            &checked_at,
        );
    }
}

/// The stored spelling of an account state: the `snake_case` names the
/// `PiAuthStatus` contract already uses, so the cached row and a live answer
/// carry the same word. Exhaustive on purpose — a new state must be named here
/// before it can be cached.
fn auth_state_label(state: cli::AuthState) -> &'static str {
    match state {
        cli::AuthState::Ready => "ready",
        cli::AuthState::NotReady => "not_ready",
        cli::AuthState::Invalid => "invalid",
        cli::AuthState::Unknown => "unknown",
    }
}
