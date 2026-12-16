use super::config::{ProviderUsageConfig, ProviderUsageConfigDraft, validate_and_resolve_draft};
use super::parsers::value_as_f64;
use super::{BILLING_TIMEOUT, ProviderQuotaSnapshot, QUOTA_TIMEOUT, QuotaWindow, clamp_percent};
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::time::Duration;

/// Pure dot-path lookup over JSON (supports object keys and array indices like `balance_infos.0.total_balance`).
pub fn json_dot_path<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let trimmed = path.trim().trim_start_matches("$.");
    if trimmed.is_empty() {
        return None;
    }
    let mut cur = root;
    for seg in trimmed.split('.') {
        if seg.is_empty() {
            continue;
        }
        if let Some(obj) = cur.as_object() {
            cur = obj.get(seg)?;
        } else {
            let arr = cur.as_array()?;
            let idx: usize = seg.parse().ok()?;
            cur = arr.get(idx)?;
        }
    }
    Some(cur)
}

fn format_unit_amount(val: f64, unit: &str) -> String {
    match unit {
        "usd" => format!("${val:.2}"),
        "credits" => {
            if (val - val.round()).abs() < 0.05 {
                format!("{:.0} cr", val)
            } else {
                format!("{val:.1} cr")
            }
        }
        "tokens" => {
            if val >= 1_000_000.0 {
                format!("{:.1}M tok", val / 1_000_000.0)
            } else if val >= 1_000.0 {
                format!("{:.1}k tok", val / 1_000.0)
            } else {
                format!("{val:.0} tok")
            }
        }
        _ => format!("{val:.0}%"),
    }
}

fn read_provider_api_key(pi_agent_dir: &Path, provider_id: &str) -> Option<String> {
    let raw = fs::read_to_string(pi_agent_dir.join("models.json")).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    val.get("providers")
        .and_then(|p| p.get(provider_id))
        .and_then(|entry| entry.get("apiKey"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

// ---------------------------------------------------------------------------
// Declarative & NaN Builders quota fetchers
// ---------------------------------------------------------------------------

pub fn parse_declarative_usage_response(
    config: &ProviderUsageConfig,
    body: &str,
) -> Result<ProviderQuotaSnapshot, String> {
    let val: Value =
        serde_json::from_str(body).map_err(|e| format!("invalid JSON response: {e}"))?;
    let used = config
        .used_path
        .as_deref()
        .and_then(|p| json_dot_path(&val, p))
        .and_then(value_as_f64);
    let remaining = config
        .remaining_path
        .as_deref()
        .and_then(|p| json_dot_path(&val, p))
        .and_then(value_as_f64);
    let limit = config
        .limit_path
        .as_deref()
        .and_then(|p| json_dot_path(&val, p))
        .and_then(value_as_f64);
    let reset_at = config
        .reset_at_path
        .as_deref()
        .and_then(|p| json_dot_path(&val, p))
        .and_then(|v| v.as_str().map(str::to_string));
    let plan = config
        .plan_path
        .as_deref()
        .and_then(|p| json_dot_path(&val, p))
        .and_then(|v| v.as_str().map(str::to_string));

    let (used_percent, detail) = match (used, remaining, limit) {
        (Some(u), _, Some(lim)) if lim > 0.0 => (
            clamp_percent((u / lim) * 100.0),
            Some(format!(
                "{} / {}",
                format_unit_amount(u, &config.unit),
                format_unit_amount(lim, &config.unit)
            )),
        ),
        (_, Some(rem), Some(lim)) if lim > 0.0 => (
            clamp_percent(((lim - rem) / lim) * 100.0),
            Some(format!(
                "{} left / {}",
                format_unit_amount(rem, &config.unit),
                format_unit_amount(lim, &config.unit)
            )),
        ),
        (Some(u), Some(rem), None) if (u + rem) > 0.0 => {
            let total = u + rem;
            (
                clamp_percent((u / total) * 100.0),
                Some(format!(
                    "{} / {}",
                    format_unit_amount(u, &config.unit),
                    format_unit_amount(total, &config.unit)
                )),
            )
        }
        (Some(u), None, None) if config.unit == "percent" => {
            let pct = if u > 0.0 && u <= 1.0 { u * 100.0 } else { u };
            (clamp_percent(pct), None)
        }
        (None, Some(rem), None) if config.unit == "percent" => {
            let pct = if rem > 0.0 && rem <= 1.0 {
                (1.0 - rem) * 100.0
            } else {
                100.0 - rem
            };
            (clamp_percent(pct), None)
        }
        (None, Some(rem), None) => (
            0.0,
            Some(format!(
                "{} remaining",
                format_unit_amount(rem, &config.unit)
            )),
        ),
        (Some(u), None, None) => (
            0.0,
            Some(format!("{} used", format_unit_amount(u, &config.unit))),
        ),
        _ => {
            return Err("None of the configured JSON paths matched numeric values.".to_string());
        }
    };

    let label = config
        .window_label
        .clone()
        .unwrap_or_else(|| "Usage".to_string());

    Ok(ProviderQuotaSnapshot {
        provider_id: config.provider_id.clone(),
        name: config.name.clone(),
        plan,
        windows: vec![QuotaWindow {
            label,
            used_percent,
            reset_at,
            reset_in_secs: None,
            detail,
        }],
        status: "ok".to_string(),
        error: None,
    })
}

/// Parses NaN Builders `/api/usage/credits` response.
pub fn parse_nan_credits_response(
    provider_id: &str,
    name: &str,
    body: &str,
    plan: Option<String>,
) -> Option<ProviderQuotaSnapshot> {
    let val: Value = serde_json::from_str(body).ok()?;
    let allowance = val
        .get("allowanceCredits")
        .or_else(|| val.get("allowance_credits"))
        .and_then(value_as_f64);
    let used = val
        .get("usedCredits")
        .or_else(|| val.get("used_credits"))
        .and_then(value_as_f64);
    let remaining = val
        .get("remainingCredits")
        .or_else(|| val.get("remaining_credits"))
        .and_then(value_as_f64);
    let pack = val
        .get("packCredits")
        .or_else(|| val.get("pack_credits"))
        .and_then(value_as_f64)
        .unwrap_or(0.0);
    let pack_expires = val
        .get("packExpiresAt")
        .or_else(|| val.get("pack_expires_at"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let reset_at = val
        .get("periodEnd")
        .or_else(|| val.get("period_end"))
        .or_else(|| val.get("resetsAt"))
        .and_then(Value::as_str)
        .map(str::to_string);

    let mut windows = Vec::new();
    if let Some(lim) = allowance
        && lim > 0.0
    {
        let u = used.unwrap_or_else(|| remaining.map(|r| (lim - r).max(0.0)).unwrap_or(0.0));
        windows.push(QuotaWindow {
            label: "Créditos".to_string(),
            used_percent: clamp_percent((u / lim) * 100.0),
            reset_at,
            reset_in_secs: None,
            detail: Some(format!(
                "{} / {}",
                format_unit_amount(u, "credits"),
                format_unit_amount(lim, "credits")
            )),
        });
    }
    if pack > 0.0 {
        windows.push(QuotaWindow {
            label: "+ Pack créditos".to_string(),
            used_percent: 0.0,
            reset_at: pack_expires,
            reset_in_secs: None,
            detail: Some(format!("{} left", format_unit_amount(pack, "credits"))),
        });
    }
    if windows.is_empty() {
        return None;
    }

    let frozen = val.get("frozen").and_then(Value::as_bool).unwrap_or(false);
    let frontier_paused = val
        .get("frontierPaused")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let note = if frozen {
        Some("Account credits frozen.".to_string())
    } else if frontier_paused {
        Some("Frontier models paused.".to_string())
    } else {
        None
    };

    Some(ProviderQuotaSnapshot {
        provider_id: provider_id.to_string(),
        name: name.to_string(),
        plan,
        windows,
        status: "ok".to_string(),
        error: note,
    })
}

/// Parses NaN Builders `/api/usage/quota` legacy per-model quota response.
pub fn parse_nan_legacy_quota_response(
    provider_id: &str,
    name: &str,
    body: &str,
    plan: Option<String>,
) -> Option<ProviderQuotaSnapshot> {
    let val: Value = serde_json::from_str(body).ok()?;
    let models = val.get("models").and_then(Value::as_array)?;
    let mut windows = Vec::new();
    for item in models {
        let Some(model) = item.get("model").and_then(Value::as_str) else {
            continue;
        };
        let cap = item.get("cap").and_then(value_as_f64).unwrap_or(0.0);
        if cap <= 0.0 {
            continue;
        }
        let used = item.get("tokensUsed").and_then(value_as_f64).unwrap_or(0.0);
        let reset_at = item
            .get("periodEnd")
            .and_then(Value::as_str)
            .map(str::to_string);
        windows.push(QuotaWindow {
            label: model.to_string(),
            used_percent: clamp_percent((used / cap) * 100.0),
            reset_at,
            reset_in_secs: None,
            detail: Some(format!(
                "{} / {}",
                format_unit_amount(used, "tokens"),
                format_unit_amount(cap, "tokens")
            )),
        });
    }
    if windows.is_empty() {
        return None;
    }
    Some(ProviderQuotaSnapshot {
        provider_id: provider_id.to_string(),
        name: name.to_string(),
        plan,
        windows,
        status: "ok".to_string(),
        error: None,
    })
}

async fn fetch_nan_quota(
    client: &reqwest::Client,
    config: &ProviderUsageConfig,
) -> ProviderQuotaSnapshot {
    let Some(cookie) = config
        .secret
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return ProviderQuotaSnapshot {
            provider_id: config.provider_id.clone(),
            name: config.name.clone(),
            plan: None,
            windows: Vec::new(),
            status: "unavailable".to_string(),
            error: Some(
                "Paste your cloud.nan.builders Cookie header in Settings → Providers → Edit."
                    .to_string(),
            ),
        };
    };

    let build_req = |url: &str, timeout: Duration| {
        client
            .get(url)
            .timeout(timeout)
            .header("Cookie", cookie)
            .header("Origin", "https://cloud.nan.builders")
            .header("Referer", "https://cloud.nan.builders/")
            .header("Accept", "application/json")
    };

    // Best-effort billing tier check (2s deadline).
    let plan = match build_req(
        "https://cloud-api.nan.builders/api/billing",
        BILLING_TIMEOUT,
    )
    .send()
    .await
    {
        Ok(r) if r.status().is_success() => r.text().await.ok().and_then(|b| {
            let v: Value = serde_json::from_str(&b).ok()?;
            let premium = v
                .get("subscription")
                .and_then(|s| s.get("premium"))
                .and_then(Value::as_bool);
            match premium {
                Some(true) => Some("Plus".to_string()),
                Some(false) => Some("Free".to_string()),
                None => None,
            }
        }),
        _ => None,
    };

    // 1. Try modern credit billing endpoint first.
    let mut last_err = None;
    match build_req(
        "https://cloud-api.nan.builders/api/usage/credits",
        QUOTA_TIMEOUT,
    )
    .send()
    .await
    {
        Ok(r) if r.status().is_success() => {
            if let Ok(body) = r.text().await
                && let Some(snap) = parse_nan_credits_response(
                    &config.provider_id,
                    &config.name,
                    &body,
                    plan.clone(),
                )
            {
                return snap;
            }
        }
        Ok(r) => {
            last_err = Some(format!("HTTP {}", r.status().as_u16()));
        }
        Err(e) => {
            last_err = Some(e.to_string());
        }
    }

    // 2. Fallback to legacy per-model quota endpoint.
    match build_req(
        "https://cloud-api.nan.builders/api/usage/quota",
        QUOTA_TIMEOUT,
    )
    .send()
    .await
    {
        Ok(r) if r.status().is_success() => {
            if let Ok(body) = r.text().await
                && let Some(snap) =
                    parse_nan_legacy_quota_response(&config.provider_id, &config.name, &body, plan)
            {
                return snap;
            }
            ProviderQuotaSnapshot {
                provider_id: config.provider_id.clone(),
                name: config.name.clone(),
                plan: None,
                windows: Vec::new(),
                status: "error".to_string(),
                error: Some("NaN returned an unrecognized usage payload.".to_string()),
            }
        }
        Ok(r) => ProviderQuotaSnapshot {
            provider_id: config.provider_id.clone(),
            name: config.name.clone(),
            plan: None,
            windows: Vec::new(),
            status: "unavailable".to_string(),
            error: Some(format!(
                "HTTP {} (check your session cookie)",
                r.status().as_u16()
            )),
        },
        Err(e) => ProviderQuotaSnapshot {
            provider_id: config.provider_id.clone(),
            name: config.name.clone(),
            plan: None,
            windows: Vec::new(),
            status: "error".to_string(),
            error: last_err.or_else(|| Some(e.to_string())),
        },
    }
}

pub(super) async fn fetch_custom_provider_quota(
    client: &reqwest::Client,
    pi_agent_dir: &Path,
    config: &ProviderUsageConfig,
) -> ProviderQuotaSnapshot {
    if config.preset == "nan" {
        return fetch_nan_quota(client, config).await;
    }

    let mut req = if config.method == "POST" {
        client.post(&config.url)
    } else {
        client.get(&config.url)
    };
    req = req.header("Accept", "application/json");

    match config.auth_mode.as_str() {
        "providerApiKey" => {
            let Some(key) = read_provider_api_key(pi_agent_dir, &config.provider_id) else {
                return ProviderQuotaSnapshot {
                    provider_id: config.provider_id.clone(),
                    name: config.name.clone(),
                    plan: None,
                    windows: Vec::new(),
                    status: "unavailable".to_string(),
                    error: Some("Provider API key is not set.".to_string()),
                };
            };
            req = req.header("Authorization", format!("Bearer {key}"));
        }
        "bearer" => {
            let Some(tok) = config
                .secret
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return ProviderQuotaSnapshot {
                    provider_id: config.provider_id.clone(),
                    name: config.name.clone(),
                    plan: None,
                    windows: Vec::new(),
                    status: "unavailable".to_string(),
                    error: Some("Bearer token is not configured.".to_string()),
                };
            };
            req = req.header("Authorization", format!("Bearer {tok}"));
        }
        "cookie" => {
            let Some(cookie) = config
                .secret
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return ProviderQuotaSnapshot {
                    provider_id: config.provider_id.clone(),
                    name: config.name.clone(),
                    plan: None,
                    windows: Vec::new(),
                    status: "unavailable".to_string(),
                    error: Some("Session cookie is not configured.".to_string()),
                };
            };
            req = req.header("Cookie", cookie);
        }
        _ => {}
    }

    if let Some(origin) = config.origin.as_deref() {
        req = req.header("Origin", origin);
    }
    if let Some(referer) = config.referer.as_deref() {
        req = req.header("Referer", referer);
    }

    match req.send().await {
        Ok(r) if r.status().is_success() => match r.text().await {
            Ok(body) => match parse_declarative_usage_response(config, &body) {
                Ok(snap) => snap,
                Err(err) => ProviderQuotaSnapshot {
                    provider_id: config.provider_id.clone(),
                    name: config.name.clone(),
                    plan: None,
                    windows: Vec::new(),
                    status: "error".to_string(),
                    error: Some(err),
                },
            },
            Err(e) => ProviderQuotaSnapshot {
                provider_id: config.provider_id.clone(),
                name: config.name.clone(),
                plan: None,
                windows: Vec::new(),
                status: "error".to_string(),
                error: Some(e.to_string()),
            },
        },
        Ok(r) => ProviderQuotaSnapshot {
            provider_id: config.provider_id.clone(),
            name: config.name.clone(),
            plan: None,
            windows: Vec::new(),
            status: "unavailable".to_string(),
            error: Some(format!("HTTP {}", r.status().as_u16())),
        },
        Err(e) => ProviderQuotaSnapshot {
            provider_id: config.provider_id.clone(),
            name: config.name.clone(),
            plan: None,
            windows: Vec::new(),
            status: "error".to_string(),
            error: Some(e.to_string()),
        },
    }
}

pub async fn test_provider_usage_config(
    data_dir: &Path,
    pi_agent_dir: &Path,
    draft: ProviderUsageConfigDraft,
) -> Result<ProviderQuotaSnapshot, String> {
    let config = validate_and_resolve_draft(data_dir, draft)?;
    let client = reqwest::Client::builder()
        .timeout(QUOTA_TIMEOUT)
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;
    Ok(fetch_custom_provider_quota(&client, pi_agent_dir, &config).await)
}
