//! Per-invocation channel: a slow provider must not delay local totals or other accounts.
use super::aggregate_local_usage;
use super::config::load_configs_map;
use super::custom::fetch_custom_provider_quota;
use super::{ProviderQuotaSnapshot, QUOTA_TIMEOUT, UsageSnapshot};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Serialize)]
#[serde(tag = "kind", content = "data", rename_all = "camelCase")]
pub enum UsageProgress {
    Local(UsageSnapshot),
    Quota(ProviderQuotaSnapshot),
}

pub type Progress = Option<tauri::ipc::Channel<UsageProgress>>;

pub(super) async fn report(
    progress: &Progress,
    read: impl Future<Output = Option<ProviderQuotaSnapshot>>,
) -> Option<ProviderQuotaSnapshot> {
    let quota = read.await?;
    if let Some(channel) = progress {
        let _ = channel.send(UsageProgress::Quota(quota.clone()));
    }
    Some(quota)
}

pub(super) async fn local(
    dirs: [PathBuf; 2],
    now: u64,
    quotas: Vec<ProviderQuotaSnapshot>,
    progress: &Progress,
) -> Result<UsageSnapshot, String> {
    let local = tokio::task::spawn_blocking(move || aggregate_local_usage(&dirs, now))
        .await
        .map_err(|_| "Could not scan local usage.".to_string())?;
    let snapshot = UsageSnapshot {
        quotas,
        total_today_tokens: local
            .iter()
            .map(|r| r.today_tokens)
            .fold(0, u64::saturating_add),
        total_week_tokens: local
            .iter()
            .map(|r| r.week_tokens)
            .fold(0, u64::saturating_add),
        total_today_cost: local.iter().map(|r| r.today_cost).sum(),
        total_week_cost: local.iter().map(|r| r.week_cost).sum(),
        local,
        fetched_at: now,
    };
    if let Some(channel) = progress {
        let _ = channel.send(UsageProgress::Local(snapshot.clone()));
    }
    Ok(snapshot)
}

/// Bound user-configured endpoint concurrency. Stream completions immediately
/// but preserve configured order in the final, authoritative snapshot.
pub(super) async fn custom(
    data_dir: &Path,
    dir: &Path,
    progress: &Progress,
) -> Vec<ProviderQuotaSnapshot> {
    let configs = load_configs_map(data_dir)
        .into_values()
        .filter(|cfg| cfg.enabled);
    let Ok(client) = reqwest::Client::builder().timeout(QUOTA_TIMEOUT).build() else {
        return vec![];
    };
    let mut tasks = tokio::task::JoinSet::new();
    let mut results = BTreeMap::new();
    for (index, cfg) in configs.enumerate() {
        if tasks.len() >= 4
            && let Some(Ok((idx, quota))) = tasks.join_next().await
        {
            results.insert(idx, quota);
        }
        let (client, dir, progress) = (client.clone(), dir.to_owned(), progress.clone());
        tasks.spawn(async move {
            let quota = fetch_custom_provider_quota(&client, &dir, &cfg).await;
            if let Some(channel) = progress {
                let _ = channel.send(UsageProgress::Quota(quota.clone()));
            }
            (index, quota)
        });
    }
    while let Some(done) = tasks.join_next().await {
        if let Ok((index, quota)) = done {
            results.insert(index, quota);
        }
    }
    results.into_values().collect()
}
