use super::{ProviderQuotaSnapshot, QUOTA_TIMEOUT, now_secs, unavailable};
use super::{parse_claude_usage_response, parse_openai_usage_response};
use base64::Engine as _;
use serde_json::Value;
use std::fs;
use std::path::Path;

// Treat claims only as hints for expiry and account continuity, never proof
// of identity. Pi owns authentication and refresh for this profile.
fn jwt_claims(token: &str) -> Option<Value> {
    let payload_b64 = token.split('.').nth(1)?;
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_b64)
        .ok()?;
    serde_json::from_slice(&decoded).ok()
}

pub(super) fn extract_chatgpt_account_id_from_jwt(token: &str) -> Option<String> {
    jwt_claims(token)?
        .get("https://api.openai.com/auth")
        .and_then(|v| v.get("chatgpt_account_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub(super) fn pi_accounts(pi_agent_dir: &Path) -> Value {
    fs::read(pi_agent_dir.join("auth.json"))
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or(Value::Null)
}

/// Sign in with ChatGPT grants Responses access at api.openai.com/v1, not
/// Codex quota access at chatgpt.com. Never try a different account instead.
pub(super) fn direct_openai_quota(accounts: &Value) -> Option<ProviderQuotaSnapshot> {
    let entry = accounts.get("openai")?;
    let (plan, field) = match entry.get("type")?.as_str()? {
        "oauth" => ("ChatGPT", "access"),
        "api_key" => ("API", "key"),
        _ => return None,
    };
    if entry.get(field)?.as_str()?.trim().is_empty() {
        return None;
    }
    Some(ProviderQuotaSnapshot {
        provider_id: "openai".into(),
        name: "OpenAI".into(),
        plan: Some(plan.into()),
        windows: Vec::new(),
        status: "local_only".into(),
        error: None,
    })
}

/// OAuth secrets never enter the snapshot. Only the owning application may
/// rotate them; a 401 is not permission to try a different login.
pub(super) struct Subscription {
    token: String,
    account_id: Option<String>,
    subject: Option<String>,
    needs_refresh: bool,
}

impl Subscription {
    fn can_replace(&self, prior: &Self) -> bool {
        !self.needs_refresh
            && self.token != prior.token
            && self.account_id == prior.account_id
            && self.subject == prior.subject
    }
}

pub(super) fn pi_subscription(accounts: &Value, id: &str) -> Option<Subscription> {
    let entry = accounts.get(id)?;
    if !matches!(id, "openai-codex" | "anthropic") || entry.get("type")? != "oauth" {
        return None;
    }
    let token = entry.get("access")?.as_str()?.trim();
    if token.is_empty() {
        return None;
    }
    let account_id = entry
        .get("accountId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| extract_chatgpt_account_id_from_jwt(token));
    let claims = jwt_claims(token).unwrap_or(Value::Null);
    let deadline = now_secs() + 5 * 60;
    let needs_refresh = entry["expires"]
        .as_u64()
        .is_some_and(|ms| ms <= deadline * 1000)
        || claims["exp"].as_u64().is_some_and(|exp| exp <= deadline);
    Some(Subscription {
        token: token.into(),
        account_id,
        subject: claims["sub"].as_str().map(str::to_owned),
        needs_refresh,
    })
}

async fn renewed_subscription(
    dir: &Path,
    id: &'static str,
    prior: &Subscription,
) -> Option<Subscription> {
    if crate::pi_runtime::agent_dir() != Some(dir) {
        return None;
    }
    let ready =
        tokio::task::spawn_blocking(move || crate::cli::refresh_embedded_oauth(id, QUOTA_TIMEOUT))
            .await
            .ok()?;
    if !ready {
        return None;
    }
    pi_subscription(&pi_accounts(dir), id).filter(|next| next.can_replace(prior))
}

pub(super) fn quota_request(
    client: &reqwest::Client,
    id: &str,
    auth: &Subscription,
) -> reqwest::RequestBuilder {
    let request = if id == "openai-codex" {
        let req = client.get("https://chatgpt.com/backend-api/wham/usage");
        match &auth.account_id {
            Some(account) => req.header("ChatGPT-Account-Id", account),
            None => req,
        }
    } else {
        client
            .get("https://api.anthropic.com/api/oauth/usage")
            .header("anthropic-beta", "oauth-2025-04-20")
    };
    request
        .bearer_auth(&auth.token)
        .header("Accept", "application/json")
}

pub(super) async fn subscription_quota(
    id: &'static str,
    name: &str,
    auth: Subscription,
    dir: &Path,
    request: impl Fn(&Subscription) -> reqwest::RequestBuilder,
) -> ProviderQuotaSnapshot {
    let login = || {
        unavailable(
            id,
            name,
            &format!("Reconnect {name} in Nabla → Settings → Providers to read its quota."),
        )
    };
    let failure = || {
        let mut snap = unavailable(id, name, &format!("Could not read {name} quota."));
        snap.status = "error".into();
        snap
    };
    // Ask Pi at most once: before expiry or after a rejection, never both.
    let first = if auth.needs_refresh {
        None
    } else {
        let Ok(response) = request(&auth).send().await else {
            return failure();
        };
        (response.status() != reqwest::StatusCode::UNAUTHORIZED).then_some(response)
    };
    let response = match first {
        Some(response) => response,
        None => {
            let Some(next) = renewed_subscription(dir, id, &auth).await else {
                return login();
            };
            let Ok(response) = request(&next).send().await else {
                return failure();
            };
            response
        }
    };
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return login();
    }
    if !status.is_success() {
        return unavailable(id, name, &format!("{name} usage: HTTP {}", status.as_u16()));
    }
    let Ok(body) = response.text().await else {
        return failure();
    };
    let result = if id == "openai-codex" {
        parse_openai_usage_response(&body)
    } else {
        parse_claude_usage_response(&body)
    };
    match result {
        Ok(snapshot) if snapshot.windows.is_empty() => {
            unavailable(id, name, "The provider did not return quota windows.")
        }
        Ok(snapshot) => snapshot,
        Err(_) => failure(),
    }
}

pub(super) async fn pi_quota(
    client: &reqwest::Client,
    accounts: &Value,
    dir: &Path,
    id: &'static str,
    name: &str,
) -> Option<ProviderQuotaSnapshot> {
    let auth = pi_subscription(accounts, id)?;
    Some(subscription_quota(id, name, auth, dir, |auth| quota_request(client, id, auth)).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refreshed_quota_requires_a_new_fresh_token_for_the_same_account() {
        let subscription =
            |token: &str, account: &str, subject: &str, needs_refresh| Subscription {
                token: token.into(),
                account_id: Some(account.into()),
                subject: Some(subject.into()),
                needs_refresh,
            };
        let prior = subscription("old", "one", "user", false);
        assert!(!prior.can_replace(&prior));
        assert!(!subscription("new", "one", "user", true).can_replace(&prior));
        assert!(!subscription("new", "other", "user", false).can_replace(&prior));
        assert!(!subscription("new", "one", "other", false).can_replace(&prior));
        assert!(subscription("new", "one", "user", false).can_replace(&prior));
    }
}
