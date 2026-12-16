use super::USAGE_CONFIG_FILE;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// Declarative custom provider usage configuration (Option A)
// ---------------------------------------------------------------------------

fn default_true() -> bool {
    true
}
fn default_preset() -> String {
    "declarative".to_string()
}
fn default_method() -> String {
    "GET".to_string()
}
fn default_auth_mode() -> String {
    "providerApiKey".to_string()
}
fn default_unit() -> String {
    "percent".to_string()
}

/// On-disk config for one provider's usage endpoint (`<data_dir>/provider-usage.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUsageConfig {
    pub provider_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// `"nan"` | `"declarative"`
    #[serde(default = "default_preset")]
    pub preset: String,
    #[serde(default)]
    pub url: String,
    /// `"GET"` | `"POST"`
    #[serde(default = "default_method")]
    pub method: String,
    /// `"providerApiKey"` | `"bearer"` | `"cookie"` | `"none"`
    #[serde(default = "default_auth_mode")]
    pub auth_mode: String,
    /// Optional secret (Cookie header or custom Bearer token). Never returned over IPC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_at_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_path: Option<String>,
    /// `"percent"` | `"usd"` | `"credits"` | `"tokens"`
    #[serde(default = "default_unit")]
    pub unit: String,
}

/// Safe projection sent to the webview — secrets never leave Rust.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUsageConfigSummary {
    pub provider_id: String,
    pub name: String,
    pub enabled: bool,
    pub preset: String,
    pub url: String,
    pub method: String,
    pub auth_mode: String,
    pub has_secret: bool,
    pub origin: Option<String>,
    pub referer: Option<String>,
    pub window_label: Option<String>,
    pub used_path: Option<String>,
    pub remaining_path: Option<String>,
    pub limit_path: Option<String>,
    pub reset_at_path: Option<String>,
    pub plan_path: Option<String>,
    pub unit: String,
}

/// Draft payload sent by the webview to save or test a provider's usage config.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUsageConfigDraft {
    pub provider_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_preset")]
    pub preset: String,
    #[serde(default)]
    pub url: String,
    #[serde(default = "default_method")]
    pub method: String,
    #[serde(default = "default_auth_mode")]
    pub auth_mode: String,
    /// When `None` or empty, preserves the previously stored secret unless `clear_secret` is true.
    #[serde(default)]
    pub secret: Option<String>,
    #[serde(default)]
    pub clear_secret: bool,
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(default)]
    pub referer: Option<String>,
    #[serde(default)]
    pub window_label: Option<String>,
    #[serde(default)]
    pub used_path: Option<String>,
    #[serde(default)]
    pub remaining_path: Option<String>,
    #[serde(default)]
    pub limit_path: Option<String>,
    #[serde(default)]
    pub reset_at_path: Option<String>,
    #[serde(default)]
    pub plan_path: Option<String>,
    #[serde(default = "default_unit")]
    pub unit: String,
}

impl From<&ProviderUsageConfig> for ProviderUsageConfigSummary {
    fn from(c: &ProviderUsageConfig) -> Self {
        Self {
            provider_id: c.provider_id.clone(),
            name: c.name.clone(),
            enabled: c.enabled,
            preset: c.preset.clone(),
            url: c.url.clone(),
            method: c.method.clone(),
            auth_mode: c.auth_mode.clone(),
            has_secret: c
                .secret
                .as_deref()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false),
            origin: c.origin.clone(),
            referer: c.referer.clone(),
            window_label: c.window_label.clone(),
            used_path: c.used_path.clone(),
            remaining_path: c.remaining_path.clone(),
            limit_path: c.limit_path.clone(),
            reset_at_path: c.reset_at_path.clone(),
            plan_path: c.plan_path.clone(),
            unit: c.unit.clone(),
        }
    }
}

fn clean_opt(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn config_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join(USAGE_CONFIG_FILE)
}

pub(super) fn load_configs_map(data_dir: &Path) -> BTreeMap<String, ProviderUsageConfig> {
    let path = config_file_path(data_dir);
    let Ok(raw) = fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    serde_json::from_str::<BTreeMap<String, ProviderUsageConfig>>(&raw).unwrap_or_default()
}

fn write_configs_map(
    data_dir: &Path,
    map: &BTreeMap<String, ProviderUsageConfig>,
) -> Result<(), String> {
    fs::create_dir_all(data_dir).map_err(|e| format!("cannot create data dir: {e}"))?;
    let path = config_file_path(data_dir);
    let tmp = data_dir.join(format!("{USAGE_CONFIG_FILE}.tmp"));
    let body = serde_json::to_string_pretty(map)
        .map_err(|e| format!("cannot serialize usage config: {e}"))?;
    fs::write(&tmp, body).map_err(|e| format!("cannot write usage config: {e}"))?;
    fs::rename(&tmp, &path).map_err(|e| format!("cannot save usage config: {e}"))?;
    Ok(())
}

pub fn list_provider_usage_configs(data_dir: &Path) -> Vec<ProviderUsageConfigSummary> {
    load_configs_map(data_dir)
        .values()
        .map(ProviderUsageConfigSummary::from)
        .collect()
}

pub(super) fn validate_and_resolve_draft(
    data_dir: &Path,
    draft: ProviderUsageConfigDraft,
) -> Result<ProviderUsageConfig, String> {
    let provider_id = draft.provider_id.trim().to_string();
    if provider_id.is_empty() {
        return Err("Provider ID is required.".to_string());
    }
    let preset = match draft.preset.trim() {
        "nan" => "nan".to_string(),
        "" | "declarative" => "declarative".to_string(),
        other => return Err(format!("Unsupported usage preset: {other}")),
    };
    let method = match draft.method.trim().to_uppercase().as_str() {
        "" | "GET" => "GET".to_string(),
        "POST" => "POST".to_string(),
        other => {
            return Err(format!(
                "Unsupported HTTP method: {other} (only GET or POST)"
            ));
        }
    };
    let auth_mode = match draft.auth_mode.trim() {
        "" | "providerApiKey" => "providerApiKey".to_string(),
        "bearer" => "bearer".to_string(),
        "cookie" => "cookie".to_string(),
        "none" => "none".to_string(),
        other => return Err(format!("Unsupported auth mode: {other}")),
    };
    let unit = match draft.unit.trim() {
        "" | "percent" => "percent".to_string(),
        "usd" => "usd".to_string(),
        "credits" => "credits".to_string(),
        "tokens" => "tokens".to_string(),
        other => return Err(format!("Unsupported unit: {other}")),
    };
    let url = draft.url.trim().to_string();
    if preset == "declarative" {
        if !url.starts_with("https://") {
            return Err("Usage endpoint URL must start with https://".to_string());
        }
        let host = url
            .trim_start_matches("https://")
            .split('/')
            .next()
            .unwrap_or("")
            .split(':')
            .next()
            .unwrap_or("")
            .to_lowercase();
        if host.is_empty() || host == "localhost" || host == "127.0.0.1" || host == "::1" {
            return Err("Usage endpoint URL must target a remote HTTPS host.".to_string());
        }
    }

    let existing = load_configs_map(data_dir).remove(&provider_id);
    let secret = if draft.clear_secret {
        None
    } else if let Some(s) = clean_opt(draft.secret) {
        Some(s)
    } else {
        existing.and_then(|e| e.secret)
    };

    let name = if draft.name.trim().is_empty() {
        provider_id.clone()
    } else {
        draft.name.trim().to_string()
    };

    Ok(ProviderUsageConfig {
        provider_id,
        name,
        enabled: draft.enabled,
        preset,
        url,
        method,
        auth_mode,
        secret,
        origin: clean_opt(draft.origin),
        referer: clean_opt(draft.referer),
        window_label: clean_opt(draft.window_label),
        used_path: clean_opt(draft.used_path),
        remaining_path: clean_opt(draft.remaining_path),
        limit_path: clean_opt(draft.limit_path),
        reset_at_path: clean_opt(draft.reset_at_path),
        plan_path: clean_opt(draft.plan_path),
        unit,
    })
}

pub fn save_provider_usage_config(
    data_dir: &Path,
    draft: ProviderUsageConfigDraft,
) -> Result<ProviderUsageConfigSummary, String> {
    let config = validate_and_resolve_draft(data_dir, draft)?;
    let mut map = load_configs_map(data_dir);
    let summary = ProviderUsageConfigSummary::from(&config);
    map.insert(config.provider_id.clone(), config);
    write_configs_map(data_dir, &map)?;
    Ok(summary)
}

pub fn delete_provider_usage_config(data_dir: &Path, provider_id: &str) -> Result<bool, String> {
    let mut map = load_configs_map(data_dir);
    let removed = map.remove(provider_id.trim()).is_some();
    if removed {
        write_configs_map(data_dir, &map)?;
    }
    Ok(removed)
}
