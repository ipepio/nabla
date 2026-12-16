use super::*;

/// Writes the profile store the spawn reads: the master switch plus one
/// profile. Only those two booleans decide the `-e` list and the prompt
/// section, so only those two are written here.
#[cfg(unix)]
fn write_agents_json(dir: &Path, enabled: bool, profile_enabled: bool) {
    let body = serde_json::json!({
        "enabled": enabled,
        "profiles": [{
            "name": "explorer",
            "description": "where it is",
            "tools": ["read"],
            "instructions": "Find things.",
            "enabled": profile_enabled,
        }],
    });
    std::fs::write(dir.join("agents.json"), body.to_string()).expect("write agents.json");
}

/// The `--append-system-prompt` value the child received, rebuilt from the
/// argv the fake engine logged (one argument per line, so the prompt is every
/// line from the flag on). `None` when the flag never reached the child.
#[cfg(unix)]
fn spawned_prompt(args: &[String]) -> Option<String> {
    let at = args
        .iter()
        .position(|arg| arg == "--append-system-prompt")?;
    Some(args.get(at + 1..)?.join("\n"))
}

// S8: with the master switch off the spawn is exactly today's — no helper
// extension in `-e` and no routing table in the prompt. Asserted on the
// child's own argv, not on the builder.
#[cfg(unix)]
#[test]
fn the_master_switch_off_spawns_without_any_delegation() {
    let scratch = Scratch::new("agents_off");
    let attempts = scratch.path("attempts");
    let marker = scratch.path("marker");
    let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI);
    let collected = Arc::new(Collected::default());
    let helpers = scratch.path("nabla-subagents.ts");
    write_agents_json(&scratch.dir, false, true);
    let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts())
        .with_subagents_extension(helpers.clone())
        .with_data_dir(scratch.dir.clone());

    let report = manager
        .spawn(
            "s1",
            script.to_str().unwrap(),
            &scratch.path("s1.jsonl"),
            SessionModel {
                provider: TEST_PROVIDER,
                model: TEST_MODEL,
                thinking: None,
            },
            &scratch.dir,
        )
        .expect("spawn");
    assert_eq!(
        report.outcome,
        StartupOutcome::Ready,
        "stderr: {:?}",
        report.stderr_tail
    );

    let args = recorded_args(&scratch, "fake-pi.sh");
    let helper_arg = helpers.to_string_lossy().to_string();
    assert!(
        !args.contains(&helper_arg),
        "S3/S8: the master switch off must not load the helpers: {args:?}"
    );
    let prompt = spawned_prompt(&args).expect("--append-system-prompt still reaches pi");
    assert!(
        !prompt.contains("## Delegating"),
        "S7/S8: no routing table without the master switch: {prompt}"
    );
    manager.stop_all();
}

// S3/S7: switched on with one enabled profile, the helpers are loaded and the
// routing table joins the prompt — the other half of the same decision.
#[cfg(unix)]
#[test]
fn the_master_switch_on_loads_the_helpers_and_the_routing_table() {
    let scratch = Scratch::new("agents_on");
    let attempts = scratch.path("attempts");
    let marker = scratch.path("marker");
    let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI);
    let collected = Arc::new(Collected::default());
    let helpers = scratch.path("nabla-subagents.ts");
    write_agents_json(&scratch.dir, true, true);
    let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts())
        .with_subagents_extension(helpers.clone())
        .with_data_dir(scratch.dir.clone());

    let report = manager
        .spawn(
            "s1",
            script.to_str().unwrap(),
            &scratch.path("s1.jsonl"),
            SessionModel {
                provider: TEST_PROVIDER,
                model: TEST_MODEL,
                thinking: None,
            },
            &scratch.dir,
        )
        .expect("spawn");
    assert_eq!(
        report.outcome,
        StartupOutcome::Ready,
        "stderr: {:?}",
        report.stderr_tail
    );

    let args = recorded_args(&scratch, "fake-pi.sh");
    let helper_arg = helpers.to_string_lossy().to_string();
    let at = args
        .iter()
        .position(|arg| *arg == helper_arg)
        .unwrap_or_else(|| panic!("S3: an enabled profile loads the helpers: {args:?}"));
    assert_eq!(args.get(at - 1).map(String::as_str), Some("-e"));
    let prompt = spawned_prompt(&args).expect("--append-system-prompt still reaches pi");
    assert!(
        prompt.contains("## Delegating"),
        "S7: the routing table only exists when the master switch is on: {prompt}"
    );
    manager.stop_all();
}

// S3: switched on with no enabled profile there is nothing to offer, so the
// helpers stay out of the spawn and the prompt stays today's: a tool the
// model cannot use is worse than no tool at all.
#[cfg(unix)]
#[test]
fn the_master_switch_on_without_enabled_profiles_spawns_without_delegation() {
    let scratch = Scratch::new("agents_no_profiles");
    let attempts = scratch.path("attempts");
    let marker = scratch.path("marker");
    let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI);
    let collected = Arc::new(Collected::default());
    let helpers = scratch.path("nabla-subagents.ts");
    write_agents_json(&scratch.dir, true, false);
    let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts())
        .with_subagents_extension(helpers.clone())
        .with_data_dir(scratch.dir.clone());

    let report = manager
        .spawn(
            "s1",
            script.to_str().unwrap(),
            &scratch.path("s1.jsonl"),
            SessionModel {
                provider: TEST_PROVIDER,
                model: TEST_MODEL,
                thinking: None,
            },
            &scratch.dir,
        )
        .expect("spawn");
    assert_eq!(
        report.outcome,
        StartupOutcome::Ready,
        "stderr: {:?}",
        report.stderr_tail
    );

    let args = recorded_args(&scratch, "fake-pi.sh");
    assert!(
        !args.contains(&helpers.to_string_lossy().to_string()),
        "S3: nothing to offer means no helpers: {args:?}"
    );
    let prompt = spawned_prompt(&args).expect("--append-system-prompt still reaches pi");
    assert!(!prompt.contains("## Delegating"), "{prompt}");
    manager.stop_all();
}
