use super::*;

// S2: pi's answer is the source of truth about the model it now runs. A
// response that names none (an older or newer pi) still reports the pair the
// switch was asked for, and a blank name falls back to the id: the switch did
// happen either way, and a label is never empty.
#[test]
fn set_session_model_reads_the_model_pi_names() {
    let named = serde_json::json!({
        "provider": "anthropic",
        "id": "claude-opus-4-1",
        "name": "Claude Opus 4.1",
        "api": "anthropic-messages",
        "contextWindow": 200000,
    });
    assert_eq!(
        model_info_from_data(Some(&named), "anthropic", "alias"),
        SessionModelInfo {
            provider: "anthropic".to_string(),
            id: "claude-opus-4-1".to_string(),
            name: "Claude Opus 4.1".to_string(),
        }
    );

    let nameless = serde_json::json!({ "provider": "custom", "id": "m-1", "name": "  " });
    assert_eq!(
        model_info_from_data(Some(&nameless), "custom", "m"),
        SessionModelInfo {
            provider: "custom".to_string(),
            id: "m-1".to_string(),
            name: "m-1".to_string(),
        }
    );

    assert_eq!(
        model_info_from_data(None, "custom", "m"),
        SessionModelInfo {
            provider: "custom".to_string(),
            id: "m".to_string(),
            name: "m".to_string(),
        }
    );
}

// Every session command is scoped to the workspace that indexes it: a row of
// another workspace must never reach this session's runtime key.
#[test]
fn set_session_model_refuses_a_session_of_another_workspace() {
    let fixture = SessionFixture::new("set_model_guard");
    let row = fixture.add_session("s1.jsonl", true, "");
    let other = fixture
        .store
        .add_workspace("/tmp/another-workspace", None)
        .expect("add workspace");

    let err = ensure_session_in_workspace(&fixture.store, other.id, row.id).expect_err("refuse");
    assert!(err.contains("is not indexed in workspace"), "got: {err}");

    // The workspace that does index it is accepted: the guard filters, it is
    // not a wall.
    ensure_session_in_workspace(&fixture.store, fixture.workspace_id, row.id)
        .expect("own workspace");
}

// The guard's direct read keeps the listing's rule: only a top-level chat of
// the named workspace passes. A child lives under its parent, so naming it as
// a session fails exactly like an unknown id, and a valid call hands the row
// back so the caller does not read it a second time.
#[test]
fn ensure_session_in_workspace_rejects_children_and_unknown_ids() {
    let fixture = SessionFixture::new("guard_direct");
    let parent = fixture.add_session("guard-parent.jsonl", true, "");
    let child_path = fixture
        .path("guard-child.jsonl")
        .to_string_lossy()
        .to_string();
    let child = fixture
        .store
        .ensure_child_session(&crate::store::ChildSessionNew {
            parent: &parent,
            pi_session_path: &child_path,
            title: "review",
            started_at: "2026-11-14T10:00:00Z",
            updated_at: "2026-11-14T10:00:00Z",
        })
        .expect("index child");

    let child_err = ensure_session_in_workspace(&fixture.store, fixture.workspace_id, child.id)
        .expect_err("child is not a session of its own");
    assert!(
        child_err.contains("is not indexed in workspace"),
        "got: {child_err}"
    );

    let unknown_id = parent.id + 10_000;
    let unknown_err = ensure_session_in_workspace(&fixture.store, fixture.workspace_id, unknown_id)
        .expect_err("unknown id");
    assert!(
        unknown_err.contains("is not indexed in workspace"),
        "got: {unknown_err}"
    );

    let row = ensure_session_in_workspace(&fixture.store, fixture.workspace_id, parent.id)
        .expect("own chat");
    assert_eq!(row, parent, "the guard returns the row it validated");
}

// v8: the read is exact for one id, and the global selector cannot move a
// session that already has its own pair. Two sessions answer two pairs while
// `settings.json` says a third.
#[test]
fn get_session_model_is_exact_per_session_and_ignores_later_global_changes() {
    let fixture = SessionFixture::new("session_model_exact");
    let first = fixture.add_session("first.jsonl", true, "");
    let second = fixture.add_session("second.jsonl", true, "");
    fixture
        .store
        .set_session_model(first.id, "openai", "gpt-6.1-sol")
        .expect("first pair");
    fixture
        .store
        .set_session_model(second.id, "anthropic", "claude-sonnet-4-5")
        .expect("second pair");

    let (config_dir, models, catalog, credentials) = image_paths(&fixture);
    let lookup = SessionModelLookup {
        store: &fixture.store,
        config_dir: &config_dir,
        data_dir: &fixture.dir,
        models: &models,
        catalog: &catalog,
        credentials: &credentials,
        runtime: None,
        acp: None,
    };
    assert_eq!(
        session_model_info_for(&lookup, fixture.workspace_id, first.id).expect("first"),
        SessionModelInfo {
            provider: "openai".to_string(),
            id: "gpt-6.1-sol".to_string(),
            name: "gpt-6.1-sol".to_string(),
        }
    );
    assert_eq!(
        session_model_info_for(&lookup, fixture.workspace_id, second.id).expect("second"),
        SessionModelInfo {
            provider: "anthropic".to_string(),
            id: "claude-sonnet-4-5".to_string(),
            name: "claude-sonnet-4-5".to_string(),
        }
    );

    // Changing the defaults for future sessions changes neither answer.
    settings::save(
        &settings_file(&config_dir),
        &Settings {
            provider: "nan".to_string(),
            model: "global-default".to_string(),
            ..Settings::default()
        },
    )
    .expect("change global defaults");
    assert_eq!(
        session_model_info_for(&lookup, fixture.workspace_id, first.id)
            .expect("first after global change")
            .provider,
        "openai"
    );
    assert_eq!(
        session_model_info_for(&lookup, fixture.workspace_id, second.id)
            .expect("second after global change")
            .id,
        "claude-sonnet-4-5"
    );
}

// v8: a new session snapshots the global pair when it is created, so later
// changes to the default never rewrite a conversation that already exists.
#[test]
fn new_session_snapshots_the_global_pair_once() {
    let fixture = SessionFixture::new("session_model_new_snapshot");
    settings::save(
        &settings_file(&fixture.config_dir()),
        &Settings {
            provider: "nan".to_string(),
            model: "first-model".to_string(),
            ..Settings::default()
        },
    )
    .expect("save first default");
    let pending = prepare_session_start(
        &fixture.store,
        &fixture.config_dir(),
        &fixture.dir,
        &lifecycle_runtime(),
        fixture.workspace_id,
    )
    .expect("prepare");
    let row = fixture
        .store
        .session_by_id(pending.session.session_id.parse().expect("id"))
        .expect("lookup")
        .expect("indexed");
    assert_eq!(
        fixture.store.session_model(row.id).expect("stored"),
        Some(SessionModelPair {
            provider: "nan".to_string(),
            model: "first-model".to_string(),
        })
    );

    settings::save(
        &settings_file(&fixture.config_dir()),
        &Settings {
            provider: "openai".to_string(),
            model: "second-model".to_string(),
            ..Settings::default()
        },
    )
    .expect("save second default");
    assert_eq!(
        resolve_session_model_pair(&fixture.store, &fixture.config_dir(), &row).expect("resolve"),
        SessionModelPair {
            provider: "nan".to_string(),
            model: "first-model".to_string(),
        },
        "the session keeps the pair it was born with"
    );
}

// v8: a legacy session takes the latest signal of its ACTIVE Pi branch, not
// an abandoned sibling, and fixes that choice once instead of following a
// later global settings change.
#[test]
fn legacy_session_model_is_resolved_from_the_active_branch_and_fixed_once() {
    let fixture = SessionFixture::new("session_model_legacy_branch");
    let row = fixture.add_session(
        "legacy.jsonl",
        true,
        concat!(
            r#"{"type":"session","version":3,"id":"s"}"#,
            "\n",
            r#"{"type":"model_change","id":"a","parentId":null,"provider":"openai","modelId":"gpt-a"}"#,
            "\n",
            r#"{"type":"model_change","id":"b","parentId":"a","provider":"nan","modelId":"glm5.3"}"#,
            "\n",
            r#"{"type":"model_change","id":"abandoned","parentId":"a","provider":"openai","modelId":"gpt-abandoned"}"#,
            "\n",
            r#"{"type":"message","id":"leaf","parentId":"b","message":{"role":"user","content":"hi"}}"#,
            "\n",
        ),
    );
    fixture.write_settings(&fixture.path("fake-pi.sh"));

    let resolved =
        resolve_session_model_pair(&fixture.store, &fixture.config_dir(), &row).expect("resolve");
    assert_eq!(
        resolved,
        SessionModelPair {
            provider: "nan".to_string(),
            model: "glm5.3".to_string(),
        },
        "the active branch's latest model_change wins"
    );
    assert_eq!(
        fixture.store.session_model(row.id).expect("stored"),
        Some(resolved),
        "the legacy resolution is persisted on the session row"
    );

    settings::save(
        &settings_file(&fixture.config_dir()),
        &Settings {
            provider: "anthropic".to_string(),
            model: "claude-sonnet-4-5".to_string(),
            ..Settings::default()
        },
    )
    .expect("change global defaults");
    assert_eq!(
        resolve_session_model_pair(&fixture.store, &fixture.config_dir(), &row)
            .expect("resolve again"),
        SessionModelPair {
            provider: "nan".to_string(),
            model: "glm5.3".to_string(),
        },
        "a fixed session model does not follow the global selector"
    );
}

// v8: a legacy row with no JSONL signal gets the global pair only as a last
// fallback, and that fallback is fixed once.
#[test]
fn legacy_session_without_signal_fixes_the_global_fallback_once() {
    let fixture = SessionFixture::new("session_model_legacy_fallback");
    let row = fixture.add_session("empty.jsonl", true, "");
    settings::save(
        &settings_file(&fixture.config_dir()),
        &Settings {
            provider: "nan".to_string(),
            model: "fallback-model".to_string(),
            ..Settings::default()
        },
    )
    .expect("save fallback");

    let pair =
        resolve_session_model_pair(&fixture.store, &fixture.config_dir(), &row).expect("resolve");
    assert_eq!(
        pair,
        SessionModelPair {
            provider: "nan".to_string(),
            model: "fallback-model".to_string(),
        }
    );

    settings::save(
        &settings_file(&fixture.config_dir()),
        &Settings {
            provider: "openai".to_string(),
            model: "gpt-6.1-sol".to_string(),
            ..Settings::default()
        },
    )
    .expect("change fallback");
    assert_eq!(
        resolve_session_model_pair(&fixture.store, &fixture.config_dir(), &row)
            .expect("resolve again"),
        pair,
        "the first legacy resolution is the session's model from then on"
    );
}

// v8: an explicit switch on a paused session stores the pair for that id and
// the next open starts pi with it, not with the global selector. A model
// switch on a stopped session never spawns a child by itself.
#[cfg(unix)]
#[test]
fn set_session_model_while_paused_applies_on_reopen_and_leaves_global_settings_alone() {
    let fixture = SessionFixture::new("set_model_paused_reopen");
    let script = fixture.write_fake_pi("fake-pi.sh");
    settings::save(
        &settings_file(&fixture.config_dir()),
        &Settings {
            pi_binary: script.to_string_lossy().to_string(),
            provider: "nan".to_string(),
            model: "global-model".to_string(),
            ..Settings::default()
        },
    )
    .expect("save settings");
    let row = fixture.add_session("paused.jsonl", true, "");
    let key = row.id.to_string();
    let (config_dir, models, catalog, credentials) = image_paths(&fixture);
    let sink: crate::process::EventSink = Arc::new(|_, _| {});
    let env = SessionModelSwitchEnv {
        store: fixture.store.clone(),
        runtime: lifecycle_runtime(),
        acp: crate::acp::AcpManager::new(sink, config_dir.clone(), fixture.dir.clone()),
        config_dir,
        data_dir: fixture.dir.clone(),
        mcp_registration: registered_gate(),
        mcp: None,
        models,
        catalog,
        credentials,
    };

    let info = set_session_model_core(
        &env,
        fixture.workspace_id,
        row.id,
        "openai".to_string(),
        "gpt-6.1-sol".to_string(),
    )
    .expect("store the paused choice");
    assert_eq!(info.provider, "openai");
    assert_eq!(info.id, "gpt-6.1-sol");
    assert_eq!(
        process_attempts(&fixture),
        0,
        "a paused session stores the pair without spawning"
    );
    assert_eq!(
        fixture.store.session_model(row.id).expect("read pair"),
        Some(SessionModelPair {
            provider: "openai".to_string(),
            model: "gpt-6.1-sol".to_string(),
        })
    );

    // The global defaults are still the caller's, not the switch's.
    let stored = settings::load(&settings_file(&env.config_dir)).expect("settings");
    assert_eq!(stored.provider, "nan");
    assert_eq!(stored.model, "global-model");

    block_on(open_session_core(
        &fixture.store,
        &env.runtime,
        &env.config_dir,
        &env.mcp_registration,
        &key,
    ))
    .expect("reopen the paused session");
    let argv = recorded_argv(&fixture, "fake-pi.sh");
    let provider_at = argv
        .iter()
        .position(|arg| arg == "--provider")
        .expect("the child received --provider");
    let model_at = argv
        .iter()
        .position(|arg| arg == "--model")
        .expect("the child received --model");
    assert_eq!(
        argv.get(provider_at + 1).map(String::as_str),
        Some("openai"),
        "the reopen uses the session's provider, got {argv:?}"
    );
    assert_eq!(
        argv.get(model_at + 1).map(String::as_str),
        Some("gpt-6.1-sol"),
        "the reopen uses the session's model, got {argv:?}"
    );
    assert_eq!(process_attempts(&fixture), 1);

    env.runtime.stop_all();
}
