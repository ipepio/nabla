use super::acp::*;
use super::pi::*;
use super::*;
use base64::Engine as _;
use std::fs;

#[test]
fn parses_claude_and_openai_quota_payloads() {
    let claude = parse_claude_usage_response(
        r#"{"five_hour":{"utilization":28.5,"resets_at":"2026-11-27T12:00:00Z"},"seven_day":{"utilization":64.0,"resets_at":"2026-12-01T00:00:00Z"}}"#,
    )
    .unwrap();
    assert_eq!(claude.windows.len(), 2);
    assert_eq!(claude.windows[0].label, "5h");
    assert_eq!(claude.windows[0].used_percent, 28.5);
    assert_eq!(claude.windows[1].label, "7d");
    assert_eq!(claude.windows[1].used_percent, 64.0);

    let openai = parse_openai_usage_response(
        r#"{"plan_type":"plus","rate_limit":{"primary_window":{"used_percent":19,"reset_after_seconds":5400},"secondary_window":{"used_percent":42,"reset_after_seconds":180000}}}"#,
    )
    .unwrap();
    assert_eq!(openai.plan.as_deref(), Some("plus"));
    assert_eq!(openai.windows.len(), 2);
    assert_eq!(openai.windows[0].used_percent, 19.0);
    assert_eq!(openai.windows[0].reset_in_secs, Some(5400));
}

#[test]
fn claude_utilization_is_already_in_percentage_points() {
    let snap = parse_claude_usage_response(r#"{"five_hour":{"utilization":1.0}}"#).unwrap();
    assert_eq!(snap.windows[0].used_percent, 1.0);
}

#[test]
fn claude_acp_uses_only_the_matching_get_usage_control_response() {
    let accounts = serde_json::json!({"anthropic":{"type":"oauth","access":"pi-only"}});
    assert!(pi_subscription(&accounts, "acp:claude-code").is_none());
    assert!(pi_subscription(&accounts, "anthropic").is_some());
    let payload = r#"{"type":"control_response","response":{"request_id":"nabla-usage","subtype":"success","response":{"subscription_type":"max","rate_limits_available":true,"rate_limits":{"five_hour":{"utilization":1,"resets_at":"2026-12-10T12:00:00Z"},"seven_day":{"utilization":50}},"session":{"private":"never forward"}}}}"#;
    let wrong_id = payload.replace("nabla-usage", "unrelated");
    assert!(parse_claude_control(&wrong_id).is_none());
    assert!(parse_claude_control(&payload.replace("success", "error")).is_none());
    let snap = parse_claude_control(&format!("log line\n{wrong_id}\n{payload}\n")).unwrap();
    assert_eq!(snap.provider_id, "acp:claude-code");
    assert_eq!(snap.plan.as_deref(), Some("max"));
    assert_eq!(snap.windows[0].used_percent, 1.0);
    assert_eq!(snap.windows[1].used_percent, 50.0);
    assert!(
        !serde_json::to_string(&snap)
            .unwrap()
            .contains("never forward")
    );
    let no_plan = parse_claude_control(&payload.replace("true", "false")).unwrap();
    assert_eq!(no_plan.status, "unavailable");
    assert!(no_plan.windows.is_empty());
}

#[test]
fn parses_antigravity_cli_usage_payload() {
    let payload = r#"{
        "status": "SUCCESS",
        "command": {
            "name": "usage",
            "data": {
                "groups": [
                    {
                        "name": "Gemini Models",
                        "buckets": [
                            { "id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.674, "reset_time": "2026-12-03T08:19:49Z" },
                            { "id": "gemini-5h", "window": "5h", "remaining_fraction": 0.64, "reset_time": "2026-11-27T12:33:15Z" }
                        ]
                    },
                    {
                        "name": "Claude and GPT models",
                        "buckets": [
                            { "id": "3p-weekly", "window": "weekly", "remaining_fraction": 1.0, "reset_time": "1970-01-01T00:00:00Z" }
                        ]
                    }
                ]
            }
        }
    }"#;
    let snap = parse_antigravity_quota_response(payload).unwrap();
    assert_eq!(snap.provider_id, "acp:antigravity");
    assert!(parse_antigravity_quota_response(&payload.replace("SUCCESS", "ERROR")).is_none());
    assert_eq!(snap.windows.len(), 3);
    assert_eq!(snap.windows[0].label, "Gemini · 7d");
    assert_eq!(snap.windows[0].used_percent, 32.6);
    assert_eq!(
        snap.windows[0].reset_at.as_deref(),
        Some("2026-12-03T08:19:49Z")
    );
    assert_eq!(snap.windows[1].label, "Gemini · 5h");
    assert_eq!(snap.windows[1].used_percent, 36.0);
    assert_eq!(snap.windows[2].label, "Claude / GPT · 7d");
    assert_eq!(snap.windows[2].used_percent, 0.0);
    assert_eq!(snap.windows[2].reset_at, None);
}

#[test]
fn parses_declarative_and_nan_payloads() {
    let cfg = ProviderUsageConfig {
        provider_id: "openrouter".into(),
        name: "OpenRouter".into(),
        enabled: true,
        preset: "declarative".into(),
        url: "https://openrouter.ai/api/v1/auth/key".into(),
        method: "GET".into(),
        auth_mode: "providerApiKey".into(),
        secret: None,
        origin: None,
        referer: None,
        window_label: Some("Credits".into()),
        used_path: Some("data.usage".into()),
        remaining_path: None,
        limit_path: Some("data.limit".into()),
        reset_at_path: None,
        plan_path: Some("data.label".into()),
        unit: "usd".into(),
    };
    let snap = parse_declarative_usage_response(
        &cfg,
        r#"{"data":{"label":"Pro","usage":4.5,"limit":10.0}}"#,
    )
    .unwrap();
    assert_eq!(snap.plan.as_deref(), Some("Pro"));
    assert_eq!(snap.windows[0].used_percent, 45.0);
    assert_eq!(snap.windows[0].detail.as_deref(), Some("$4.50 / $10.00"));

    let nan = parse_nan_credits_response(
        "nan",
        "NaN Builders",
        r#"{"allowanceCredits":500,"usedCredits":125,"packCredits":50,"periodEnd":"2026-12-01T00:00:00Z"}"#,
        Some("Plus".into()),
    )
    .unwrap();
    assert_eq!(nan.plan.as_deref(), Some("Plus"));
    assert_eq!(nan.windows.len(), 2);
    assert_eq!(nan.windows[0].used_percent, 25.0);
    assert_eq!(nan.windows[0].detail.as_deref(), Some("125 cr / 500 cr"));
    assert_eq!(nan.windows[1].label, "+ Pack créditos");
}

#[test]
fn rejects_non_https_or_localhost_declarative_urls() {
    let dir = std::env::temp_dir().join("nabla-usage-sec-test");
    let _ = fs::remove_dir_all(&dir);
    let base_draft = ProviderUsageConfigDraft {
        provider_id: "custom".into(),
        name: "Custom".into(),
        enabled: true,
        preset: "declarative".into(),
        url: "http://example.com/usage".into(),
        method: "GET".into(),
        auth_mode: "none".into(),
        secret: None,
        clear_secret: false,
        origin: None,
        referer: None,
        window_label: None,
        used_path: Some("used".into()),
        remaining_path: None,
        limit_path: None,
        reset_at_path: None,
        plan_path: None,
        unit: "percent".into(),
    };
    assert!(save_provider_usage_config(&dir, base_draft.clone()).is_err());
    let mut local_draft = base_draft;
    local_draft.url = "https://127.0.0.1:8080/usage".into();
    assert!(save_provider_usage_config(&dir, local_draft).is_err());
}

#[test]
fn aggregates_local_session_jsonl_usage() {
    let dir = std::env::temp_dir().join("nabla-usage-test");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let now = now_secs();
    let sample = format!(
        "{{\"type\":\"message\",\"message\":{{\"role\":\"assistant\",\"provider\":\"openai\",\"model\":\"gpt-5\",\"usage\":{{\"totalTokens\":1500,\"cost\":{{\"total\":0.012}}}},\"timestamp\":{}}}}}\n",
        now * 1000
    );
    fs::write(dir.join("s1.jsonl"), sample).unwrap();

    let rows = aggregate_local_usage(&[dir.clone()], now);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].provider, "openai");
    assert_eq!(rows[0].today_tokens, 1500);
    assert!((rows[0].today_cost - 0.012).abs() < 1e-6);
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn quota_refresh_respects_the_five_minute_margin_and_jwt_expiry() {
    use base64::Engine as _;
    let exp = now_secs() + 120;
    let body = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(format!(r#"{{"exp":{exp},"sub":"example"}}"#));
    let accounts = serde_json::json!({
        "openai-codex": {"type":"oauth", "access":format!("header.{body}.sig"), "expires":(exp + 3600) * 1000},
        "anthropic": {"type":"oauth", "access":"soon", "expires":exp * 1000}
    });
    let dir = std::env::temp_dir().join("nabla-not-the-embedded-agent");
    for id in ["openai-codex", "anthropic"] {
        let auth = pi_subscription(&accounts, id).unwrap();
        let snap = subscription_quota(id, "Example", auth, &dir, |_| {
            panic!("a short-lived credential must be refreshed before a quota query")
        })
        .await;
        assert_eq!(snap.status, "unavailable");
        assert!(snap.error.unwrap().contains("Example"));
    }
}

#[tokio::test]
async fn usage_does_not_send_expired_tokens_or_retry_a_rejected_account() {
    use std::io::{Read, Write};
    let dir = std::env::temp_dir().join("nabla-not-the-embedded-agent");
    let accounts = serde_json::json!({
        "openai": {"type":"oauth", "access":"direct-only"},
        "openai-codex": {"type":"oauth", "access":"codex-only", "accountId":"acct"},
        "anthropic": {"type":"oauth", "access":"expired", "expires":1}
    });
    let expired = pi_subscription(&accounts, "anthropic").unwrap();
    let quota = subscription_quota("anthropic", "Anthropic", expired, &dir, |_| {
        panic!("a known expired credential must not be sent")
    })
    .await;
    assert_eq!(quota.status, "unavailable");

    let codex = pi_subscription(&accounts, "openai-codex").unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(QUOTA_TIMEOUT)
        .build()
        .unwrap();
    let request = quota_request(&client, "openai-codex", &codex)
        .build()
        .unwrap();
    assert_eq!(request.headers()["authorization"], "Bearer codex-only");
    assert_eq!(request.headers()["chatgpt-account-id"], "acct");
    assert_eq!(request.url().host_str(), Some("chatgpt.com"));
    assert!(direct_openai_quota(&accounts).unwrap().windows.is_empty());

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/quota", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let _ = socket.read(&mut [0; 1024]).unwrap();
        socket
            .write_all(b"HTTP/1.1 401 Unauthorized\r\nConnection: close\r\n\r\nprivate-response")
            .unwrap();
    });
    let calls = std::cell::Cell::new(0);
    let denied = subscription_quota("openai-codex", "Codex", codex, &dir, |_| {
        calls.set(calls.get() + 1);
        client.get(&url)
    })
    .await;
    server.join().unwrap();
    assert_eq!(calls.get(), 1);
    assert_eq!(denied.status, "unavailable");
    assert!(denied.windows.is_empty());
    let text = serde_json::to_string(&denied).unwrap();
    assert!(text.contains("Reconnect"));
    for secret in ["direct-only", "codex-only", "private-response"] {
        assert!(!text.contains(secret));
    }
}

#[tokio::test]
async fn direct_openai_snapshot_ignores_external_accounts_and_disabled_acp_agents() {
    let dir = std::env::temp_dir().join(format!("nabla-openai-auth-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let pi_agent = dir.join("pi-agent");
    fs::create_dir_all(&pi_agent).unwrap();

    fs::write(
        pi_agent.join("auth.json"),
        r#"{"openai":{"type":"oauth","access":"tok-direct"}}"#,
    )
    .unwrap();
    // A stale external Codex login must never take precedence over a Nabla login.
    for path in [dir.join(".pi/agent"), dir.join(".codex")] {
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join("auth.json"),
            r#"{"openai-codex":{"type":"oauth","access":"outside"},"tokens":{"access_token":"external"}}"#,
        ).unwrap();
    }
    let accounts = pi_accounts(&pi_agent);
    assert!(pi_subscription(&accounts, "openai-codex").is_none());
    assert!(pi_subscription(&accounts, "openai").is_none());
    let snapshot = collect_usage_snapshot(&dir, &pi_agent, None).await.unwrap();
    assert_eq!(snapshot.quotas.len(), 1);
    let local = &snapshot.quotas[0];
    assert_eq!(local.provider_id, "openai");
    assert_eq!(local.status, "local_only");
    assert!(local.error.is_none());
    assert!(
        !serde_json::to_string(&snapshot)
            .unwrap()
            .contains("tok-direct")
    );
    fs::remove_file(pi_agent.join("auth.json")).unwrap();
    assert!(
        collect_usage_snapshot(&dir, &pi_agent, None)
            .await
            .unwrap()
            .quotas
            .is_empty()
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn extracts_embedded_codex_jwt_account_id() {
    let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(r#"{"https://api.openai.com/auth":{"chatgpt_account_id":"acct_123"}}"#);
    let jwt = format!("hdr.{payload}.sig");
    assert_eq!(
        extract_chatgpt_account_id_from_jwt(&jwt).as_deref(),
        Some("acct_123")
    );
}
