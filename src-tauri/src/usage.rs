//! CodexBar-style provider quota & local token/cost usage aggregator.
//!
//! Combines:
//! 1. Live subscription quota windows (5h / 7d) for authenticated accounts:
//!    - Pi subscriptions only from Nabla's isolated agent directory
//!    - Claude Code and Antigravity through the accounts of enabled ACP agents
//! 2. Declarative custom provider usage endpoints & native presets (e.g. NaN Builders,
//!    OpenRouter, DeepSeek) stored in `<data_dir>/provider-usage.json`. All HTTP calls
//!    and credentials stay strictly in Rust — secrets never cross IPC to the webview.
//! 3. Reported token counts and estimated costs from Nabla's local assistant
//!    entries across all providers and models (24h, 7d, 30d).

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

mod cache;
mod progress;
use progress::report;
pub use progress::{Progress, UsageProgress};

const QUOTA_TIMEOUT: Duration = Duration::from_secs(8);
const ACP_USAGE_TIMEOUT: Duration = Duration::from_secs(25);
const BILLING_TIMEOUT: Duration = Duration::from_secs(2);
const USAGE_CONFIG_FILE: &str = "provider-usage.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaWindow {
    /// Short label like `"5h"`, `"7d"`, `"Créditos"`, or model family name.
    pub label: String,
    /// Percentage of the quota window consumed (`0.0..=100.0`).
    pub used_percent: f64,
    /// Optional ISO-8601 reset timestamp.
    pub reset_at: Option<String>,
    /// Optional seconds remaining until reset.
    pub reset_in_secs: Option<i64>,
    /// Optional human-readable detail (e.g. `"$4.20 / $10.00"` or `"120 / 500 cr"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderQuotaSnapshot {
    pub provider_id: String,
    pub name: String,
    pub plan: Option<String>,
    pub windows: Vec<QuotaWindow>,
    /// `"ok"` | `"local_only"` | `"unavailable"` | `"error"`
    pub status: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalUsageRow {
    pub provider: String,
    pub model: String,
    pub today_tokens: u64,
    pub week_tokens: u64,
    pub month_tokens: u64,
    pub today_cost: f64,
    pub week_cost: f64,
    pub month_cost: f64,
    pub turns: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSnapshot {
    pub quotas: Vec<ProviderQuotaSnapshot>,
    pub local: Vec<LocalUsageRow>,
    pub total_today_tokens: u64,
    pub total_week_tokens: u64,
    pub total_today_cost: f64,
    pub total_week_cost: f64,
    pub fetched_at: u64,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn clamp_percent(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    (v.clamp(0.0, 100.0) * 10.0).round() / 10.0
}

fn unavailable(id: &str, name: &str, reason: &str) -> ProviderQuotaSnapshot {
    ProviderQuotaSnapshot {
        provider_id: id.into(),
        name: name.into(),
        plan: None,
        windows: Vec::new(),
        status: "unavailable".into(),
        error: Some(reason.into()),
    }
}

/// Collects live subscription quotas + custom provider quotas + local token/cost usage.
pub async fn collect_usage_snapshot(
    data_dir: &Path,
    pi_agent_dir: &Path,
    progress: Progress,
) -> Result<UsageSnapshot, String> {
    let local_dirs = [data_dir.join("sessions"), pi_agent_dir.join("sessions")];
    let accounts = pi_accounts(pi_agent_dir);
    let quotas = direct_openai_quota(&accounts).into_iter().collect();
    let local = progress::local(local_dirs, now_secs(), quotas, &progress);
    let agents = crate::acp::catalog::list_agents(data_dir);
    let builtin = |id: &str| agents.iter().find(|a| !a.custom && a.id == id);
    let pi = async {
        let client = reqwest::Client::builder()
            .timeout(QUOTA_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .ok()?;
        Some(tokio::join!(
            report(
                &progress,
                pi_quota(
                    &client,
                    &accounts,
                    pi_agent_dir,
                    "openai-codex",
                    "ChatGPT / Codex"
                )
            ),
            report(
                &progress,
                pi_quota(&client, &accounts, pi_agent_dir, "anthropic", "Anthropic")
            ),
        ))
    };
    let (local, pi, claude, agy, custom) = tokio::join!(
        local,
        pi,
        report(&progress, acp_quota(builtin("claude-code"))),
        report(&progress, acp_quota(builtin("antigravity"))),
        progress::custom(data_dir, pi_agent_dir, &progress),
    );
    let (codex, anthropic) = pi.unwrap_or_default();
    let mut snapshot = local?;
    snapshot
        .quotas
        .extend([codex, anthropic, claude, agy].into_iter().flatten());
    snapshot.quotas.extend(custom);
    Ok(snapshot)
}

mod acp;
mod config;
mod custom;
mod local;
mod parsers;
mod pi;

use acp::acp_quota;
pub use config::*;
pub use custom::*;
pub use local::*;
pub use parsers::*;
use pi::{direct_openai_quota, pi_accounts, pi_quota};

#[cfg(test)]
mod tests;
