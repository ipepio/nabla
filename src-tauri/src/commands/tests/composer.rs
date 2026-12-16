use super::*;

// ── composer inputs: effort, / commands and @ mentions ────────────────
// (S2, S3 of `composer-inputs.md`)

// S2: pi answers `{"levels": [...]}` for the ACTIVE model
// (pi docs/rpc-commands.md, get_available_thinking_levels). Those words are
// what the effort selector offers, in pi's order: Nabla proposes, pi decides.
#[test]
fn thinking_levels_from_response_reads_the_model_levels_in_order() {
    let data = serde_json::json!({ "levels": ["off", "minimal", "high"] });
    assert_eq!(
        thinking_levels_from_response(Some(&data)),
        vec!["off".to_string(), "minimal".to_string(), "high".to_string()]
    );

    // Nothing to offer is an empty list, never an invented one: a model
    // without reasoning support answers `["off"]`, and an answer that is
    // not a list of strings leaves the selector with nothing to choose.
    assert!(thinking_levels_from_response(None).is_empty());
    assert!(
        thinking_levels_from_response(Some(&serde_json::json!({ "levels": "high" }))).is_empty()
    );
    let mixed = serde_json::json!({ "levels": ["low", 7, "", " max "] });
    assert_eq!(
        thinking_levels_from_response(Some(&mixed)),
        vec!["low".to_string(), "max".to_string()],
        "only real, non-empty words are levels"
    );
}

// S3: pi answers `{commands: [{name, description?, source, sourceInfo}]}`.
// Nabla keeps the three fields the list renders and drops the rest — it does
// not interpret a command, it names it (the `prompt` command runs it).
#[test]
fn session_commands_from_response_keeps_name_description_and_source() {
    let data = serde_json::json!({
        "commands": [
            {
                "name": "fix-tests",
                "description": "Fix failing tests",
                "source": "prompt",
                "sourceInfo": { "path": "/work/.pi/prompts/fix-tests.md" }
            },
            { "name": "skill:commit", "source": "skill" },
            { "name": "review", "source": "extension" },
            // No name is not a command: nothing could be completed or run.
            { "description": "nameless", "source": "prompt" },
            { "name": "   ", "source": "prompt" }
        ]
    });
    let commands = session_commands_from_response(Some(&data));
    assert_eq!(commands.len(), 3, "a command needs a name: {commands:?}");
    assert_eq!(commands[0].name, "fix-tests");
    assert_eq!(
        commands[0].description.as_deref(),
        Some("Fix failing tests")
    );
    assert_eq!(commands[0].source, "prompt");
    // An absent description stays absent instead of becoming an empty string
    // the list would render as a blank line.
    assert_eq!(commands[1].description, None);
    assert_eq!(commands[1].source, "skill");
    assert_eq!(commands[2].source, "extension");

    // The webview mirrors this shape field by field (R4): no `sourceInfo`,
    // no `null` where pi sent nothing.
    let wire = serde_json::to_value(&commands[1]).expect("serialize");
    assert_eq!(
        wire,
        serde_json::json!({ "name": "skill:commit", "source": "skill" })
    );

    // An answer that carries no list at all is empty, never an error: a
    // session that has nothing to offer shows no list.
    assert!(session_commands_from_response(None).is_empty());
    assert!(session_commands_from_response(Some(&serde_json::json!({ "commands": 3 }))).is_empty());
}

// S2: a word that is not a level pi documents is refused before anything is
// written — picking one on the human's behalf would change the agent's
// reasoning on a typo.
#[test]
fn set_thinking_level_rejects_an_unknown_word_and_writes_nothing() {
    let fixture = SessionFixture::new("thinking_level_bad");
    let runtime = lifecycle_runtime();

    for bad in ["", "  ", "maximo", "on", "none"] {
        let err =
            set_thinking_level_for(&fixture.config_dir(), &runtime, "1", bad).expect_err("reject");
        assert!(
            err.contains("unknown thinking level"),
            "{bad:?} must be rejected with a reason: {err}"
        );
    }
    assert!(
        !settings_file(&fixture.config_dir()).exists(),
        "a rejected level writes no settings file"
    );
}

// S2: with no live child there is nothing to change in a session, but the
// choice is still the default the next spawn uses — that is the whole point
// of persisting it. The answer is what the file now holds.
#[test]
fn set_thinking_level_without_a_live_child_persists_the_default() {
    let fixture = SessionFixture::new("thinking_level_file");
    let runtime = lifecycle_runtime();

    assert_eq!(
        set_thinking_level_for(&fixture.config_dir(), &runtime, "1", "high").expect("set"),
        "high"
    );
    let stored = settings::load(&settings_file(&fixture.config_dir())).expect("load");
    assert_eq!(stored.thinking_level, "high");
    assert_eq!(stored.thinking(), Some("high"));

    // The word the human picked is normalized, not stored twice in two cases.
    assert_eq!(
        set_thinking_level_for(&fixture.config_dir(), &runtime, "1", "  OFF ").expect("set"),
        "off"
    );
    assert_eq!(
        settings::load(&settings_file(&fixture.config_dir()))
            .expect("load")
            .thinking_level,
        "off"
    );
}

// S2: a live session changes WITHOUT a respawn: the level leaves as the
// protocol's own `set_thinking_level` request on the child's stdin, and the
// file keeps it as the default for the next session. Asserted on the bytes
// the child received, not on the builder.
#[cfg(unix)]
#[test]
fn set_thinking_level_reaches_a_live_child_and_persists() {
    let fixture = SessionFixture::new("thinking_level_live");
    let script = fixture.write_fake_pi("fake-pi.sh");
    fixture.write_settings(&script);
    let row = fixture.add_session("s1.jsonl", true, "");
    let runtime = lifecycle_runtime();
    let key = row.id.to_string();
    let gate = registered_gate();

    block_on(open_session_core(
        &fixture.store,
        &runtime,
        &fixture.config_dir(),
        &gate,
        &key,
    ))
    .expect("open session");
    assert_eq!(
        process_attempts(&fixture),
        1,
        "S2: a level change must never respawn the session"
    );

    assert_eq!(
        set_thinking_level_for(&fixture.config_dir(), &runtime, &key, "high").expect("set"),
        "high"
    );

    let sent = recorded_stdin(&fixture, "fake-pi.sh");
    let request = sent
        .iter()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("json line"))
        .find(|value| value["type"] == "set_thinking_level")
        .expect("the child must receive set_thinking_level");
    assert_eq!(request["level"], "high", "got: {request}");
    assert_eq!(
        request["id"].as_str().map(|id| id.is_empty()),
        Some(false),
        "the request is correlated by an id Nabla allocated: {request}"
    );
    assert_eq!(
        settings::load(&settings_file(&fixture.config_dir()))
            .expect("load")
            .thinking_level,
        "high",
        "and the file keeps it as the default for the next session"
    );
    assert_eq!(process_attempts(&fixture), 1, "still no respawn");

    runtime.stop_all();
}

// S2: the levels the selector offers are the ones the session's model
// accepts, read through the child that owns the model.
#[cfg(unix)]
#[test]
fn session_thinking_levels_proxies_the_live_session() {
    let fixture = SessionFixture::new("thinking_levels_proxy");
    let script = fixture.write_fake_pi("fake-pi.sh");
    fixture.write_settings(&script);
    let row = fixture.add_session("s1.jsonl", true, "");
    let runtime = lifecycle_runtime();
    let key = row.id.to_string();

    // A session with no process cannot answer, and that is an error: an empty
    // list would claim the model supports no level at all.
    assert!(
        session_thinking_levels_for(&runtime, &key).is_err(),
        "a stopped session must not answer with an empty list"
    );

    block_on(open_session_core(
        &fixture.store,
        &runtime,
        &fixture.config_dir(),
        &registered_gate(),
        &key,
    ))
    .expect("open session");

    assert_eq!(
        session_thinking_levels_for(&runtime, &key).expect("levels"),
        vec![
            "off".to_string(),
            "minimal".to_string(),
            "low".to_string(),
            "medium".to_string(),
            "high".to_string()
        ]
    );

    runtime.stop_all();
}

// S3: the session's commands cross the seam with their source, so the list
// can wear a badge without Nabla ever reading a command's body.
#[cfg(unix)]
#[test]
fn session_commands_proxies_the_live_session() {
    let fixture = SessionFixture::new("session_commands_proxy");
    let script = fixture.write_fake_pi("fake-pi.sh");
    fixture.write_settings(&script);
    let row = fixture.add_session("s1.jsonl", true, "");
    let runtime = lifecycle_runtime();
    let key = row.id.to_string();

    assert!(
        session_commands_for(&runtime, &key).is_err(),
        "a stopped session answers no commands, and that is an error"
    );

    block_on(open_session_core(
        &fixture.store,
        &runtime,
        &fixture.config_dir(),
        &registered_gate(),
        &key,
    ))
    .expect("open session");

    let commands = session_commands_for(&runtime, &key).expect("commands");
    let pairs: Vec<(&str, &str)> = commands
        .iter()
        .map(|command| (command.name.as_str(), command.source.as_str()))
        .collect();
    assert_eq!(
        pairs,
        vec![("fix-tests", "prompt"), ("skill:commit", "skill")],
        "pi's list crosses with its own sources: {commands:?}"
    );
    assert_eq!(
        commands[0].description.as_deref(),
        Some("Fix failing tests")
    );

    runtime.stop_all();
}
