use super::AppState;
use tauri::State;

// ── CodexBar-style provider quota & local usage snapshot ──────────────────

#[tauri::command]
pub async fn get_usage_snapshot(
    state: State<'_, AppState>,
    progress: tauri::ipc::Channel<crate::usage::UsageProgress>,
) -> Result<crate::usage::UsageSnapshot, String> {
    crate::usage::collect_usage_snapshot(&state.data_dir, &state.pi_agent_dir, Some(progress)).await
}

#[tauri::command]
pub fn list_provider_usage_configs(
    state: State<'_, AppState>,
) -> Result<Vec<crate::usage::ProviderUsageConfigSummary>, String> {
    Ok(crate::usage::list_provider_usage_configs(&state.data_dir))
}

#[tauri::command]
pub fn save_provider_usage_config(
    state: State<'_, AppState>,
    draft: crate::usage::ProviderUsageConfigDraft,
) -> Result<crate::usage::ProviderUsageConfigSummary, String> {
    crate::usage::save_provider_usage_config(&state.data_dir, draft)
}

#[tauri::command]
pub fn delete_provider_usage_config(
    state: State<'_, AppState>,
    provider_id: String,
) -> Result<bool, String> {
    crate::usage::delete_provider_usage_config(&state.data_dir, &provider_id)
}

#[tauri::command]
pub async fn test_provider_usage_config(
    state: State<'_, AppState>,
    draft: crate::usage::ProviderUsageConfigDraft,
) -> Result<crate::usage::ProviderQuotaSnapshot, String> {
    crate::usage::test_provider_usage_config(&state.data_dir, &state.pi_agent_dir, draft).await
}
