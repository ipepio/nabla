use super::*;

// ── S2 of `models-by-provider.md`: switching the LIVE session's model ───

// S2: the pick reaches the live child as the protocol's own `set_model`
// request — the same correlated line every other request uses — and what
// comes back is the model pi says it is running, not an echo of the wish.
// Asserted on the bytes the child received, and on the attempt count: a model
// switch is not a respawn.
#[cfg(unix)]
#[test]
fn set_session_model_reaches_a_live_child_and_returns_pis_answer() {
    let fixture = SessionFixture::new("set_model_live");
    let script = fixture.write_fake_pi("fake-pi.sh");
    fixture.write_settings(&script);
    let row = fixture.add_session("s1.jsonl", true, "");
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
    assert_eq!(process_attempts(&fixture), 1);

    // An alias the fake does NOT echo back: the answer below can only come
    // from the child's `set_model` response, never from the wish we sent.
    let info =
        set_session_model_for(&runtime, &key, "anthropic", "claude-alias").expect("set model");

    let sent = recorded_stdin(&fixture, "fake-pi.sh");
    let request = sent
        .iter()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("json line"))
        .find(|value| value["type"] == "set_model")
        .expect("the child must receive set_model");
    assert_eq!(request["provider"], "anthropic", "got: {request}");
    assert_eq!(request["modelId"], "claude-alias", "got: {request}");
    assert_eq!(
        request["id"].as_str().map(|id| id.is_empty()),
        Some(false),
        "the request is correlated by an id Nabla allocated: {request}"
    );

    assert_eq!(
        info,
        SessionModelInfo {
            provider: "anthropic".to_string(),
            id: "claude-sonnet-4-5".to_string(),
            name: "Claude Sonnet 4.5".to_string(),
        },
        "the answer is pi's model, read from its response"
    );
    assert_eq!(
        process_attempts(&fixture),
        1,
        "S2: a model switch must never respawn the session"
    );

    runtime.stop_all();
}

// v8: the explicit switch of a LIVE session persists what pi confirmed, not
// the alias that was asked for. A test that echoed the request would pass a
// bug that leaves the session row naming a model the child never ran.
#[cfg(unix)]
#[test]
fn set_session_model_live_persists_the_pair_pi_confirms() {
    let fixture = SessionFixture::new("set_model_live_persist");
    let script = fixture.write_fake_pi("fake-pi.sh");
    fixture.write_settings(&script);
    let row = fixture.add_session("s1.jsonl", true, "");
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

    block_on(open_session_core(
        &fixture.store,
        &env.runtime,
        &env.config_dir,
        &env.mcp_registration,
        &key,
    ))
    .expect("open session");
    let info = set_session_model_core(
        &env,
        fixture.workspace_id,
        row.id,
        "anthropic".to_string(),
        "claude-alias".to_string(),
    )
    .expect("switch the live session");
    assert_eq!(info.id, "claude-sonnet-4-5", "pi's answer, not the alias");
    assert_eq!(
        fixture
            .store
            .session_model(row.id)
            .expect("read persisted pair"),
        Some(SessionModelPair {
            provider: "anthropic".to_string(),
            model: "claude-sonnet-4-5".to_string(),
        }),
        "a live switch fixes the confirmed pair on the session row"
    );
    assert_eq!(
        process_attempts(&fixture),
        1,
        "the live switch is not a respawn"
    );

    env.runtime.stop_all();
}

// When a user adds a new model to `models.json` while a `pi --mode rpc`
// child is already running, that child's startup `ModelRegistry` snapshot
// does not contain the new model and answers `Model not found`. Nabla must
// transparently reload the idle child on the same JSONL instead of forcing
// the user to restart the session manually — while still rejecting truly
// unknown models without respawning.
#[cfg(unix)]
#[test]
fn set_session_model_reloads_live_child_for_newly_configured_model() {
    let fixture = SessionFixture::new("set_model_reload_new");
    let attempts_path = fixture.path("attempts");
    let script_body = format!(
        r#"#!/bin/sh
printf 'attempt\n' >> '{attempts}'
count=$(wc -l < '{attempts}' | tr -d ' ')
printf '%s\n' '{{"type":"response","id":"__startup_probe__","command":"get_state","success":true,"data":{{}}}}'
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  case "$line" in
    *'"type":"get_state"'*)
      if [ "$count" -ge 2 ]; then
        printf '%s\n' "{{\"type\":\"response\",\"id\":\"$id\",\"command\":\"get_state\",\"success\":true,\"data\":{{\"model\":{{\"provider\":\"custom\",\"id\":\"new-model\",\"name\":\"New Model\"}}}}}}"
      else
        printf '%s\n' "{{\"type\":\"response\",\"id\":\"$id\",\"command\":\"get_state\",\"success\":true,\"data\":{{\"model\":{{\"provider\":\"anthropic\",\"id\":\"claude-sonnet-4-5\",\"name\":\"Claude Sonnet 4.5\"}}}}}}"
      fi ;;
    *'"type":"set_model"'*)
      case "$line" in
        *'"modelId":"new-model"'*)
          if [ "$count" -ge 2 ]; then
            printf '%s\n' "{{\"type\":\"response\",\"id\":\"$id\",\"command\":\"set_model\",\"success\":true,\"data\":{{\"provider\":\"custom\",\"id\":\"new-model\",\"name\":\"New Model\"}}}}"
          else
            printf '%s\n' "{{\"type\":\"response\",\"id\":\"$id\",\"command\":\"set_model\",\"success\":false,\"error\":\"Model not found: custom/new-model\"}}"
          fi ;;
        *)
          printf '%s\n' "{{\"type\":\"response\",\"id\":\"$id\",\"command\":\"set_model\",\"success\":false,\"error\":\"Model not found: custom/missing\"}}" ;;
      esac ;;
    *)
      printf '%s\n' "{{\"type\":\"response\",\"id\":\"$id\",\"success\":true,\"data\":{{}}}}" ;;
  esac
done
"#,
        attempts = attempts_path.display()
    );
    let script = fixture.write_script("fake-pi-reload.sh", &script_body);
    fixture.write_settings(&script);
    let row = fixture.add_session("s1.jsonl", true, "");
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
        models: models.clone(),
        catalog,
        credentials,
    };

    block_on(open_session_core(
        &fixture.store,
        &env.runtime,
        &env.config_dir,
        &env.mcp_registration,
        &key,
    ))
    .expect("open session");
    assert_eq!(process_attempts(&fixture), 1);

    // Configure `custom/new-model` in models.json AFTER the child already booted.
    std::fs::create_dir_all(models.parent().expect("models parent")).unwrap();
    std::fs::write(
        &models,
        serde_json::json!({
            "providers": {
                "custom": {
                    "baseUrl": "http://127.0.0.1:11434/v1",
                    "api": "openai-completions",
                    "models": [
                        { "id": "new-model", "name": "New Model" }
                    ]
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    let info = set_session_model_core(
        &env,
        fixture.workspace_id,
        row.id,
        "custom".to_string(),
        "new-model".to_string(),
    )
    .expect("switching to a newly configured model must reload and succeed");
    assert_eq!(info.provider, "custom");
    assert_eq!(info.id, "new-model");
    assert_eq!(
        process_attempts(&fixture),
        2,
        "child must be respawned once to load the updated models.json"
    );
    assert_eq!(
        fixture
            .store
            .session_model(row.id)
            .expect("read persisted pair"),
        Some(SessionModelPair {
            provider: "custom".to_string(),
            model: "new-model".to_string(),
        })
    );

    // A genuinely unconfigured model must still fail without respawning.
    let err = set_session_model_core(
        &env,
        fixture.workspace_id,
        row.id,
        "custom".to_string(),
        "missing".to_string(),
    )
    .expect_err("unconfigured model must fail");
    assert!(err.contains("Model not found"), "unexpected error: {err}");
    assert_eq!(
        process_attempts(&fixture),
        2,
        "an unconfigured model must not trigger a respawn"
    );

    env.runtime.stop_all();
}

// v8: reusing a live ACP child (the path open_session and send_prompt take)
// compares its confirmed base model with the session's persisted pair and
// switches only when they differ. The model it applies comes from the
// session row, never from the global selector.
#[cfg(unix)]
#[test]
fn reusing_a_live_acp_session_applies_the_sessions_persisted_pair() {
    let fixture = SessionFixture::new("acp_reuse_pair");
    let script_path = fixture.path("fake-acp.sh");
    let models_log = fixture.path("fake-acp.models");
    let body = FAKE_ACP_PI.replace("@MODELS@", &models_log.display().to_string());
    let script = fixture.write_script("fake-acp.sh", &body);
    assert_eq!(script, script_path);
    let agents = crate::acp::catalog::save_custom_agent(
        &fixture.dir,
        crate::acp::catalog::CustomAcpAgentDraft {
            name: "Fake ACP".to_string(),
            command: script.to_string_lossy().to_string(),
            args: Vec::new(),
            login_command: None,
            login_args: Vec::new(),
        },
    )
    .expect("register the fake ACP agent");
    let agent_id = agents
        .iter()
        .find(|agent| agent.custom)
        .expect("the custom agent is listed")
        .id
        .clone();
    let provider = crate::acp::catalog::runtime_key(&agent_id);
    let row = fixture.add_session("acp.jsonl", true, "");
    let key = row.id.to_string();
    fixture
        .store
        .set_session_model(row.id, &provider, "first")
        .expect("initial pair");

    let sink: crate::process::EventSink = Arc::new(|_, _| {});
    let acp = crate::acp::AcpManager::new(sink, fixture.config_dir(), fixture.dir.clone());
    acp.spawn_session(crate::acp::AcpSpawnRequest {
        session_key: &key,
        agent_id: &agent_id,
        model_id: "first",
        effort: None,
        cwd: &fixture.dir,
        transcript_path: fixture.path("acp.jsonl"),
        mcp: None,
    })
    .expect("spawn the fake ACP child");

    fixture
        .store
        .set_session_model(row.id, &provider, "second")
        .expect("switch while it is live");
    let pair = fixture
        .store
        .session_model(row.id)
        .expect("read pair")
        .expect("stored pair");
    assert!(
        align_acp_live(
            &fixture.store,
            &acp,
            &fixture.config_dir(),
            &key,
            &row,
            &pair,
        )
        .expect("align the live ACP child"),
        "the same agent and a usable status are reused"
    );

    let raw = std::fs::read_to_string(&models_log).expect("read the applied models");
    assert_eq!(
        raw.lines().collect::<Vec<_>>(),
        vec!["first", "second"],
        "reuse applied the persisted pair, not the global selector"
    );

    acp.stop_session(&key);
}

// v8: a live core child may change its model on its own (pi writes a
// `model_change`). The session read asks the child, returns what it names and
// fixes the row instead of serving a stale persisted pair.
#[cfg(unix)]
#[test]
fn get_session_model_reads_the_live_child_and_updates_the_row() {
    let fixture = SessionFixture::new("session_model_live_read");
    let script = fixture.write_image_pi("fake-pi.sh", r#"["text","image"]"#);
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

    let (config_dir, models, catalog, credentials) = image_paths(&fixture);
    let lookup = SessionModelLookup {
        store: &fixture.store,
        config_dir: &config_dir,
        data_dir: &fixture.dir,
        models: &models,
        catalog: &catalog,
        credentials: &credentials,
        runtime: Some(&runtime),
        acp: None,
    };
    assert_eq!(
        session_model_info_for(&lookup, fixture.workspace_id, row.id).expect("live info"),
        SessionModelInfo {
            provider: "nan".to_string(),
            id: "vision".to_string(),
            name: "Vision".to_string(),
        },
        "the live child's get_state model wins over the stored pair"
    );
    assert_eq!(
        fixture
            .store
            .session_model(row.id)
            .expect("read stored pair"),
        Some(SessionModelPair {
            provider: "nan".to_string(),
            model: "vision".to_string(),
        }),
        "the row follows the model the child really runs"
    );

    runtime.stop_all();
}

// v8: an ACP turn writes the agent's wire id (`…-high`), but the catalogue
// and the picker speak base ids. Legacy resolution stores the base id and
// leaves a real `default` untouched.
#[test]
fn legacy_acp_wire_model_is_stored_as_the_catalogue_base_id() {
    let fixture = SessionFixture::new("session_model_legacy_acp_wire");
    let row = fixture.add_session(
            "legacy-acp.jsonl",
            true,
            concat!(
                r#"{"type":"session","version":3,"id":"s"}"#,
                "\n",
                r#"{"type":"message","id":"m","parentId":null,"message":{"role":"assistant","content":"ok","provider":"acp:antigravity","model":"gemini-4-neon-high","stopReason":"stop"}}"#,
                "\n",
            ),
        );
    let pair =
        resolve_session_model_pair(&fixture.store, &fixture.config_dir(), &row).expect("resolve");
    assert_eq!(
        pair,
        SessionModelPair {
            provider: "acp:antigravity".to_string(),
            model: "gemini-4-neon".to_string(),
        },
        "the wire effort suffix is not a catalogue id"
    );
    assert_eq!(
        fixture.store.session_model(row.id).expect("stored"),
        Some(pair),
        "the normalized pair is what the session stores"
    );
}

// v8: a switch made while the row is still `spawning` must decide the
// detached boot too. The boot re-reads the pair after the MCP gate and starts
// pi with the new one instead of the snapshot `start_session` answered with.
#[cfg(unix)]
#[test]
fn a_model_switch_while_spawning_decides_the_detached_boot() {
    let fixture = SessionFixture::new("start_model_switch");
    let script = fixture.write_fake_pi("fake-pi.sh");
    settings::save(
        &settings_file(&fixture.config_dir()),
        &Settings {
            pi_binary: script.to_string_lossy().to_string(),
            provider: "nan".to_string(),
            model: "old-model".to_string(),
            ..Settings::default()
        },
    )
    .expect("save settings");
    let runtime = lifecycle_runtime();
    let gate = Arc::new(RegistrationGate::new());
    let PendingSessionStart { session, mut spawn } = prepare_session_start(
        &fixture.store,
        &fixture.config_dir(),
        &fixture.dir,
        &runtime,
        fixture.workspace_id,
    )
    .expect("prepare a start");
    spawn.store = Some(fixture.store.clone());
    let acp_sink: crate::process::EventSink = Arc::new(|_, _| {});
    spawn.acp = Some(crate::acp::AcpManager::new(
        acp_sink,
        fixture.config_dir(),
        fixture.dir.clone(),
    ));
    let session_id: i64 = session.session_id.parse().expect("numeric session id");

    let booting = {
        let gate = gate.clone();
        std::thread::spawn(move || boot_session(spawn, gate))
    };
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(
        process_attempts(&fixture),
        0,
        "nothing starts inside the registration window"
    );

    let (config_dir, models, catalog, credentials) = image_paths(&fixture);
    let env = SessionModelSwitchEnv {
        store: fixture.store.clone(),
        runtime: runtime.clone(),
        acp: crate::acp::AcpManager::new(
            Arc::new(|_, _| {}),
            config_dir.clone(),
            fixture.dir.clone(),
        ),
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
        session_id,
        "openai".to_string(),
        "new-model".to_string(),
    )
    .expect("the switch during spawning is stored");
    assert_eq!(info.id, "new-model");
    assert_eq!(
        fixture.store.session_model(session_id).expect("read pair"),
        Some(SessionModelPair {
            provider: "openai".to_string(),
            model: "new-model".to_string(),
        })
    );

    gate.complete(RegistrationOutcome::Registered);
    booting.join().expect("the boot thread panicked");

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
        "the boot re-read the pair, got {argv:?}"
    );
    assert_eq!(
        argv.get(model_at + 1).map(String::as_str),
        Some("new-model"),
        "the boot did not keep the old snapshot, got {argv:?}"
    );
    assert_eq!(process_attempts(&fixture), 1);

    runtime.stop_all();
}

// S2: with no live child there is nothing to switch, and the command says so
// instead of reporting a success that never happened — the persisted default
// for the next spawn is the composer's own write, not this one.
#[test]
fn set_session_model_refuses_a_session_that_is_not_live() {
    let fixture = SessionFixture::new("set_model_dead");
    let runtime = lifecycle_runtime();
    let key = "7";

    let err =
        set_session_model_for(&runtime, key, "anthropic", "claude-sonnet-4-5").expect_err("refuse");
    assert!(err.contains("not live"), "a dead session is refused: {err}");
    assert!(err.contains(key), "the error names the session: {err}");
    assert!(
        !settings_file(&fixture.config_dir()).exists(),
        "the command writes no settings: the composer owns that default"
    );
}
