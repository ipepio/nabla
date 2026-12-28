use super::*;

// ── opt-in AI next-prompt suggestion ───────────────────────────────────

#[cfg(unix)]
fn suggestion_fake_node(
    fixture: &SessionFixture,
    capture: &str,
    reply: &str,
) -> crate::pi_runtime::ResolvedPiSdk {
    let body =
        format!("#!/bin/sh\ncat > '{capture}'\nprintf '%s\\n' '{{\"suggestion\":\"{reply}\"}}'\n");
    let script = fixture.write_script("suggest-node.sh", &body);
    crate::pi_runtime::ResolvedPiSdk {
        node: script,
        coding_agent_entry: fixture.path("sdk-index.js"),
        node_modules: fixture.path("node_modules"),
    }
}

#[cfg(unix)]
fn suggestion_env(
    fixture: &SessionFixture,
    sdk: crate::pi_runtime::ResolvedPiSdk,
    enabled: bool,
) -> (SuggestNextPromptEnv, std::path::PathBuf) {
    settings::save(
        &settings_file(&fixture.config_dir()),
        &Settings {
            provider: "global-provider".to_string(),
            model: "global-model".to_string(),
            suggest_next_prompt: enabled,
            ..Settings::default()
        },
    )
    .expect("save settings");
    let capture = fixture.path("suggest-request.json");
    let env = SuggestNextPromptEnv {
        store: fixture.store.clone(),
        config_dir: fixture.config_dir(),
        runtime: lifecycle_runtime(),
        acp: {
            let sink: crate::process::EventSink = Arc::new(|_, _| {});
            crate::acp::AcpManager::new(sink, fixture.config_dir(), fixture.dir.clone())
        },
        pi_agent_dir: fixture.path("pi-agent"),
        models: fixture.path("pi-agent/models.json"),
        sdk: Some(sdk),
        timeout: Duration::from_secs(5),
    };
    (env, capture)
}

#[cfg(unix)]
#[test]
fn suggest_next_prompt_is_opt_in_server_side_and_touches_no_child_or_history() {
    let fixture = SessionFixture::new("suggest_opt_in");
    let row = fixture.add_session("turn.jsonl", true, "original transcript\n");
    let capture = fixture.path("suggest-request.json");
    let sdk = suggestion_fake_node(&fixture, &capture.to_string_lossy(), "ignored");
    let (env, _) = suggestion_env(&fixture, sdk, false);
    let before = std::fs::read_to_string(fixture.path("turn.jsonl")).expect("read transcript");

    let answer = suggest_next_prompt_core(
        &env,
        fixture.workspace_id,
        row.id,
        "user turn",
        "assistant turn",
    )
    .expect("opt-out is null");
    assert_eq!(answer, None);
    assert!(
        !capture.exists(),
        "disabled opt-in must never spawn the helper"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.path("turn.jsonl")).expect("read transcript"),
        before,
        "history is untouched"
    );
}

#[cfg(unix)]
#[test]
fn suggest_next_prompt_uses_session_model_and_bounds_context() {
    let fixture = SessionFixture::new("suggest_model");
    let row = fixture.add_session("turn.jsonl", true, "original transcript\n");
    fixture
        .store
        .set_session_model(row.id, "session-provider", "session-model")
        .expect("session pair");
    let capture = fixture.path("suggest-request.json");
    let sdk = suggestion_fake_node(&fixture, &capture.to_string_lossy(), "next prompt");
    let (env, _) = suggestion_env(&fixture, sdk, true);
    let long_user = "u".repeat(crate::suggest_next_prompt::MAX_USER_CHARS + 100);
    let long_assistant = "a".repeat(crate::suggest_next_prompt::MAX_ASSISTANT_CHARS + 100);

    let answer = suggest_next_prompt_core(
        &env,
        fixture.workspace_id,
        row.id,
        &long_user,
        &long_assistant,
    )
    .expect("suggestion");
    assert_eq!(answer, Some("next prompt".to_string()));
    let sent: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&capture).expect("captured")).expect("json");
    assert_eq!(sent["provider"], "session-provider");
    assert_eq!(sent["modelId"], "session-model");
    assert_ne!(sent["provider"], "global-provider");
    assert_ne!(sent["modelId"], "global-model");
    assert_eq!(
        sent["userText"].as_str().expect("user").chars().count(),
        crate::suggest_next_prompt::MAX_USER_CHARS
    );
    assert_eq!(
        sent["assistantText"]
            .as_str()
            .expect("assistant")
            .chars()
            .count(),
        crate::suggest_next_prompt::MAX_ASSISTANT_CHARS
    );
    assert!(sent.get("draft").is_none(), "no composer draft is sent");
    assert_eq!(
        std::fs::read_to_string(fixture.path("turn.jsonl")).expect("read transcript"),
        "original transcript\n",
        "suggestion never mutates session history"
    );
}

#[cfg(unix)]
#[test]
fn suggest_next_prompt_refuses_acp_sessions_without_falling_back() {
    let fixture = SessionFixture::new("suggest_acp");
    let row = fixture.add_session("acp.jsonl", true, "");
    fixture
        .store
        .set_session_model(row.id, "acp:antigravity", "gemini-4-neon")
        .expect("acp pair");
    let capture = fixture.path("suggest-request.json");
    let sdk = suggestion_fake_node(&fixture, &capture.to_string_lossy(), "ignored");
    let (env, _) = suggestion_env(&fixture, sdk, true);

    let answer = suggest_next_prompt_core(
        &env,
        fixture.workspace_id,
        row.id,
        "user turn",
        "assistant turn",
    )
    .expect("acp refusal is graceful");
    assert_eq!(answer, None);
    assert!(!capture.exists(), "ACP sessions never reach the helper");
}

#[cfg(unix)]
#[test]
fn suggest_next_prompt_prefers_the_live_pi_model_over_stored_and_global() {
    let fixture = SessionFixture::new("suggest_live_model");
    let script = fixture.write_image_pi("fake-pi.sh", r#"["text"]"#);
    fixture.write_settings(&script);
    let row = fixture.add_session("live.jsonl", true, "");
    fixture
        .store
        .set_session_model(row.id, "openai", "stale-model")
        .expect("stale pair");
    let runtime = lifecycle_runtime();
    let key = row.id.to_string();
    block_on(open_session_core(
        &fixture.store,
        &runtime,
        &fixture.config_dir(),
        &registered_gate(),
        &key,
    ))
    .expect("open session");

    let capture = fixture.path("suggest-request.json");
    let sdk = suggestion_fake_node(&fixture, &capture.to_string_lossy(), "live next");
    settings::save(
        &settings_file(&fixture.config_dir()),
        &Settings {
            provider: "global-provider".to_string(),
            model: "global-model".to_string(),
            suggest_next_prompt: true,
            ..Settings::default()
        },
    )
    .expect("save settings");
    let env = SuggestNextPromptEnv {
        store: fixture.store.clone(),
        config_dir: fixture.config_dir(),
        runtime: runtime.clone(),
        acp: {
            let sink: crate::process::EventSink = Arc::new(|_, _| {});
            crate::acp::AcpManager::new(sink, fixture.config_dir(), fixture.dir.clone())
        },
        pi_agent_dir: fixture.path("pi-agent"),
        models: fixture.path("pi-agent/models.json"),
        sdk: Some(sdk),
        timeout: Duration::from_secs(5),
    };
    let answer = suggest_next_prompt_core(&env, fixture.workspace_id, row.id, "question", "answer")
        .expect("live suggestion");
    assert_eq!(answer, Some("live next".to_string()));
    let sent: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&capture).expect("captured")).expect("json");
    assert_eq!(sent["provider"], "nan");
    assert_eq!(sent["modelId"], "vision");
    runtime.stop_all();
}

#[cfg(unix)]
#[test]
fn suggest_next_prompt_has_no_model_substitution_without_a_session_model() {
    let fixture = SessionFixture::new("suggest_no_model");
    let row = fixture.add_session("empty.jsonl", true, "");
    let capture = fixture.path("suggest-request.json");
    let sdk = suggestion_fake_node(&fixture, &capture.to_string_lossy(), "ignored");
    let (env, _) = suggestion_env(&fixture, sdk, true);

    let answer = suggest_next_prompt_core(
        &env,
        fixture.workspace_id,
        row.id,
        "user turn",
        "assistant turn",
    )
    .expect("missing model degrades to null");
    assert_eq!(answer, None);
    assert!(
        !capture.exists(),
        "global default model must not be substituted for a session model"
    );
}

#[cfg(unix)]
#[test]
fn suggest_next_prompt_uses_configured_model_for_acp_and_pi_sessions() {
    let fixture = SessionFixture::new("suggest_configured_model");
    let row = fixture.add_session("acp.jsonl", true, "acp transcript\n");
    fixture
        .store
        .set_session_model(row.id, "acp:antigravity", "gemini-4-neon")
        .expect("acp pair");
    let capture = fixture.path("suggest-request.json");
    let sdk = suggestion_fake_node(&fixture, &capture.to_string_lossy(), "follow up");
    let (env, _) = suggestion_env(&fixture, sdk, true);
    settings::save(
        &settings_file(&fixture.config_dir()),
        &Settings {
            provider: "global-provider".to_string(),
            model: "global-model".to_string(),
            suggest_next_prompt: true,
            suggest_next_prompt_model: Some(" nan / deepseek-v4-flash ".to_string()),
            ..Settings::default()
        },
    )
    .expect("save configured model");

    let answer = suggest_next_prompt_core(
        &env,
        fixture.workspace_id,
        row.id,
        "user question",
        "assistant answer",
    )
    .expect("configured model suggestion for ACP");
    assert_eq!(answer, Some("follow up".to_string()));
    let sent: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&capture).expect("captured")).expect("json");
    assert_eq!(sent["provider"], "nan");
    assert_eq!(sent["modelId"], "deepseek-v4-flash");
    assert_eq!(
        std::fs::read_to_string(fixture.path("acp.jsonl")).expect("read transcript"),
        "acp transcript\n",
        "suggestion never mutates ACP transcript"
    );

    // An `acp:*` value in `suggest_next_prompt_model` is rejected safely.
    let _ = std::fs::remove_file(&capture);
    settings::save(
        &settings_file(&fixture.config_dir()),
        &Settings {
            provider: "global-provider".to_string(),
            model: "global-model".to_string(),
            suggest_next_prompt: true,
            suggest_next_prompt_model: Some("acp:claude-code/opus".to_string()),
            ..Settings::default()
        },
    )
    .expect("save invalid acp suggestion model");
    let rejected = suggest_next_prompt_core(
        &env,
        fixture.workspace_id,
        row.id,
        "user question",
        "assistant answer",
    )
    .expect("invalid acp suggestion model degrades to null");
    assert_eq!(rejected, None);
    assert!(!capture.exists());
}
