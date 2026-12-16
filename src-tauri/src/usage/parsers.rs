use super::{ProviderQuotaSnapshot, QuotaWindow, clamp_percent};
use serde_json::Value;

pub(super) fn value_as_f64(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        .filter(|n| n.is_finite())
}

// ---------------------------------------------------------------------------
// Built-in providers: Claude, OpenAI/Codex, Antigravity (local probe)
// ---------------------------------------------------------------------------

/// The embedded Anthropic subscription and Claude Code expose the same windows,
/// but the credentials, plan names and usage belong to different runtimes.
pub(super) fn claude_windows(val: &Value) -> Vec<QuotaWindow> {
    let mut windows = Vec::new();
    for (key, label) in [
        ("five_hour", "5h"),
        ("seven_day", "7d"),
        ("seven_day_opus", "Opus · 7d"),
        ("seven_day_sonnet", "Sonnet · 7d"),
        ("seven_day_oauth_apps", "OAuth apps · 7d"),
    ] {
        if let Some(obj) = val.get(key).and_then(Value::as_object)
            && let Some(util) = obj.get("utilization").and_then(Value::as_f64)
        {
            // Claude reports percentage points, including values at or below 1%.
            let reset_at = obj
                .get("resets_at")
                .and_then(Value::as_str)
                .map(str::to_string);
            windows.push(QuotaWindow {
                label: label.to_string(),
                used_percent: clamp_percent(util),
                reset_at,
                reset_in_secs: None,
                detail: None,
            });
        }
    }
    windows
}

pub fn parse_claude_usage_response(body: &str) -> Result<ProviderQuotaSnapshot, String> {
    let val: Value =
        serde_json::from_str(body).map_err(|e| format!("invalid Claude usage JSON: {e}"))?;
    let windows = claude_windows(&val);
    Ok(ProviderQuotaSnapshot {
        provider_id: "anthropic".to_string(),
        name: "Anthropic".to_string(),
        plan: val.get("plan").and_then(Value::as_str).map(str::to_string),
        windows,
        status: "ok".to_string(),
        error: None,
    })
}

/// Parses OpenAI / ChatGPT Codex's `GET https://chatgpt.com/backend-api/wham/usage` JSON.
pub fn parse_openai_usage_response(body: &str) -> Result<ProviderQuotaSnapshot, String> {
    let val: Value =
        serde_json::from_str(body).map_err(|e| format!("invalid OpenAI usage JSON: {e}"))?;
    let mut windows = Vec::new();
    if let Some(rl) = val.get("rate_limit").and_then(Value::as_object) {
        for (key, label) in [("primary_window", "5h"), ("secondary_window", "7d")] {
            if let Some(win) = rl.get(key).and_then(Value::as_object)
                && let Some(pct) = win.get("used_percent").and_then(Value::as_f64)
            {
                let reset_in = win.get("reset_after_seconds").and_then(Value::as_i64);
                windows.push(QuotaWindow {
                    label: label.to_string(),
                    used_percent: clamp_percent(pct),
                    reset_at: None,
                    reset_in_secs: reset_in,
                    detail: None,
                });
            }
        }
    }
    let plan = val
        .get("plan_type")
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok(ProviderQuotaSnapshot {
        provider_id: "openai-codex".to_string(),
        name: "ChatGPT / Codex".to_string(),
        plan,
        windows,
        status: "ok".to_string(),
        error: None,
    })
}

/// Parses `agy usage --json` and the older `/usage` command response.
pub fn parse_antigravity_quota_response(body: &str) -> Option<ProviderQuotaSnapshot> {
    // Try full body first (handles both compact and pretty JSON); if `agy` prefixed
    // log lines on stdout, fall back to the last single-line JSON object.
    let val: Value = serde_json::from_str(body.trim()).ok().or_else(|| {
        let line = body
            .lines()
            .rev()
            .map(str::trim)
            .find(|l| l.starts_with('{') && l.ends_with('}'))?;
        serde_json::from_str(line).ok()
    })?;
    if let Some(status) = val.get("status").and_then(Value::as_str)
        && !status.eq_ignore_ascii_case("success")
    {
        return None;
    }
    let groups = val
        .pointer("/command/data/groups")
        .or_else(|| val.pointer("/data/groups"))
        .or_else(|| val.get("groups"))
        .and_then(Value::as_array)?;

    let mut windows: Vec<QuotaWindow> = Vec::new();
    for group in groups {
        let group_name = group
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("Antigravity");
        let short_group = if group_name.to_lowercase().contains("gemini") {
            "Gemini"
        } else if group_name.to_lowercase().contains("claude")
            || group_name.to_lowercase().contains("gpt")
        {
            "Claude / GPT"
        } else {
            group_name
        };

        let Some(buckets) = group.get("buckets").and_then(Value::as_array) else {
            continue;
        };
        for bucket in buckets {
            let Some(rem) = bucket
                .get("remaining_fraction")
                .or_else(|| bucket.get("remainingFraction"))
                .and_then(value_as_f64)
            else {
                continue;
            };
            let win_tag = match bucket.get("window").and_then(Value::as_str) {
                Some("5h") => "5h",
                Some("weekly") => "7d",
                Some(other) if !other.is_empty() => other,
                _ => bucket
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("Quota"),
            };
            let reset_at = bucket
                .get("reset_time")
                .or_else(|| bucket.get("resetTime"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty() && !s.starts_with("1970-01-01"))
                .map(str::to_string);
            windows.push(QuotaWindow {
                label: format!("{short_group} · {win_tag}"),
                used_percent: clamp_percent((1.0 - rem) * 100.0),
                reset_at,
                reset_in_secs: None,
                detail: None,
            });
        }
    }

    if windows.is_empty() {
        return None;
    }

    Some(ProviderQuotaSnapshot {
        provider_id: "acp:antigravity".to_string(),
        name: "Antigravity".to_string(),
        plan: Some("ACP".to_string()),
        windows,
        status: "ok".to_string(),
        error: None,
    })
}
