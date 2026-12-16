//! Context occupancy belongs to the live Pi projection, not visible chat text.
use super::{AppState, ProcessManager, display_err, ensure_session_in_workspace};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionContext {
    tokens: Option<u64>,
    context_window: u64,
}

fn projection(data: Value) -> Option<SessionContext> {
    let usage: SessionContext = serde_json::from_value(data.get("contextUsage")?.clone()).ok()?;
    (usage.context_window > 0).then_some(usage)
}

fn should_compact(usage: &SessionContext) -> bool {
    usage
        .tokens
        .is_some_and(|tokens| u128::from(tokens) * 100 >= u128::from(usage.context_window) * 85)
}

fn read(runtime: &ProcessManager, key: &str) -> Option<SessionContext> {
    let reply = runtime
        .send(key, "get_session_stats", Default::default())
        .ok()?;
    if !reply.success {
        return None;
    }
    projection(reply.data?)
}

#[tauri::command]
pub async fn session_context(
    state: tauri::State<'_, AppState>,
    workspace_id: i64,
    session_id: i64,
) -> Result<Option<SessionContext>, String> {
    let (store, runtime) = (state.store.clone(), state.runtime.clone());
    tauri::async_runtime::spawn_blocking(move || {
        ensure_session_in_workspace(&store, workspace_id, session_id)?;
        Ok(read(&runtime, &session_id.to_string()))
    })
    .await
    .map_err(display_err)?
}

/// Opt-in. Use the actual post-switch window, after validating attachments and
/// before submitting anything. A cancelled compaction must not send the prompt.
pub(super) fn preflight(runtime: &ProcessManager, key: &str) -> Result<(), String> {
    if read(runtime, key).as_ref().is_some_and(should_compact) {
        let reply = runtime
            .send(key, "compact", Default::default())
            .map_err(display_err)?;
        if !reply.success {
            return Err(reply
                .error
                .unwrap_or_else(|| "Compaction failed; prompt not sent.".into()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn context_uses_current_window_not_cumulative_session_tokens() {
        for (used, limit, expected) in [(84, 100, false), (85, 100, true), (85, 50, true)] {
            let stats = projection(json!({"tokens":{"total":990000},
                "contextUsage":{"tokens":used,"contextWindow":limit}}))
            .unwrap();
            assert_eq!(should_compact(&stats), expected);
        }
        let unknown =
            projection(json!({"contextUsage":{"tokens":null,"contextWindow":128000}})).unwrap();
        assert!(!should_compact(&unknown));
        assert!(projection(json!({"contextUsage":{"tokens":99,"contextWindow":0}})).is_none());
        assert!(projection(json!({"tokens":{"total":999999}})).is_none());
    }
}
