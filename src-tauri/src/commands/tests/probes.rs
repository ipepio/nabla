use super::*;

// ── F2 of `tool-drawer-and-mcp.md`: the workspace terminal ─────────────

// S2: a terminal starts in the workspace it was opened for. A workspace the
// app cannot read is refused before any pty exists, so no shell is ever
// opened in a directory nobody asked for.
#[test]
fn terminal_cwd_is_the_workspace_and_must_exist() {
    let fixture = TempSeedDir::new("terminal_cwd");
    let workspace = fixture.home();

    let cwd = terminal_cwd(&workspace.to_string_lossy()).expect("an existing workspace");
    assert_eq!(cwd, workspace.canonicalize().expect("canonical home"));
    assert!(cwd.is_dir(), "a terminal needs a directory to start in");

    let gone = workspace.join("gone");
    let err = terminal_cwd(&gone.to_string_lossy())
        .expect_err("a workspace that no longer exists is refused");
    assert!(err.contains("not readable"), "got: {err}");

    // A relative path would silently open the shell in the app's own cwd.
    let err = terminal_cwd("relative/workspace").expect_err("a relative path is refused");
    assert!(err.contains("absolute"), "got: {err}");
}

// ── the on-demand command probe (a workspace, no session) ──────────────

// The reserved prefix is what makes a probe key impossible to confuse with a
// session key, and a session key impossible to mistake for a probe: the two
// spaces cannot meet, because one is always a decimal row id.
#[test]
fn a_probe_key_can_never_be_a_session_id() {
    for workspace_id in [0, 1, 42, i64::MAX] {
        let key = probe_key(workspace_id);
        assert!(
            is_probe_key(&key),
            "the probe key carries the prefix: {key}"
        );
        assert!(
            key.parse::<i64>().is_err(),
            "a session key is a decimal row id, so this can never be one: {key}"
        );
        // ... and no session id reads as a probe.
        assert!(!is_probe_key(&workspace_id.to_string()));
    }
    assert_eq!(probe_key(7), "probe:7");
    assert_eq!(probe_file_name(7), ".probe-7.jsonl");
}

// The whole lifecycle: spawn once, ask `get_commands`, parse the answer, stop
// the child and delete the scratch transcript — and never a session row.
#[cfg(unix)]
#[test]
fn a_probe_answers_a_workspaces_commands_and_leaves_nothing_behind() {
    let fixture = SessionFixture::new("probe_answers");
    let script = fixture.write_probe_pi("probe-pi.sh", 0);
    fixture.write_settings(&script);
    let runtime = lifecycle_runtime();
    let probes = Arc::new(CommandProbes::new());
    // A transcript a previous run could have left behind: the probe owns the
    // path, so it must not survive this one either.
    std::fs::create_dir_all(fixture.probe_scratch().parent().expect("sessions dir"))
        .expect("create sessions dir");
    std::fs::write(fixture.probe_scratch(), "leftover").expect("write leftover");

    let commands = workspace_commands_core(
        &probes,
        &fixture.store,
        &fixture.config_dir(),
        &fixture.dir,
        &runtime,
        fixture.workspace_id,
    )
    .expect("the probe answers");

    let rows: Vec<(&str, Option<&str>, &str)> = commands
        .iter()
        .map(|command| {
            (
                command.name.as_str(),
                command.description.as_deref(),
                command.source.as_str(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            ("fix-tests", Some("Fix failing tests"), "prompt"),
            // An absent description stays absent instead of becoming a blank
            // subtitle, and the source crosses verbatim.
            ("skill:commit", None, "skill")
        ],
        "the answer is pi's own list"
    );

    // One child was spawned, and it was asked with the reserved key.
    assert_eq!(process_attempts(&fixture), 1, "one probe, one child");
    let stdin = recorded_stdin(&fixture, "probe-pi.sh");
    assert!(
        stdin
            .iter()
            .any(|line| line.contains("\"type\":\"get_commands\"")),
        "the child is asked for its commands: {stdin:?}"
    );

    // A probe is not a session: no row, so no ghost in the sidebar.
    assert!(
        fixture
            .store
            .list_sessions(fixture.workspace_id)
            .expect("list sessions")
            .is_empty(),
        "the probe must never index a session"
    );
    // Neither the scratch transcript nor the child survives the question.
    assert!(
        !fixture.probe_scratch().exists(),
        "the scratch transcript is deleted: {}",
        fixture.probe_scratch().display()
    );
    assert!(
        runtime.live_ids().is_empty(),
        "the probe child does not survive: {:?}",
        runtime.live_ids()
    );
    runtime.stop_all();
}

// One probe per workspace at a time: the second caller joins the first one's
// child instead of starting its own, and adopts the same answer.
#[cfg(unix)]
#[test]
fn a_concurrent_probe_spawns_no_second_child() {
    let fixture = SessionFixture::new("probe_concurrent");
    // Slow enough that both callers are inside the probe at once.
    let script = fixture.write_probe_pi("probe-pi.sh", 1);
    fixture.write_settings(&script);
    let runtime = lifecycle_runtime();
    let probes = Arc::new(CommandProbes::new());
    let barrier = Arc::new(std::sync::Barrier::new(2));

    let answers = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..2 {
            let probes = Arc::clone(&probes);
            let store = fixture.store.clone();
            let config_dir = fixture.config_dir();
            let data_dir = fixture.dir.clone();
            let runtime = runtime.clone();
            let barrier = Arc::clone(&barrier);
            let workspace_id = fixture.workspace_id;
            handles.push(scope.spawn(move || {
                // Both threads reach the guard together, from the same point.
                barrier.wait();
                workspace_commands_core(
                    &probes,
                    &store,
                    &config_dir,
                    &data_dir,
                    &runtime,
                    workspace_id,
                )
            }));
        }
        handles
            .into_iter()
            .map(|handle| handle.join().expect("the probe thread panicked"))
            .collect::<Vec<_>>()
    });

    for answer in &answers {
        let commands = answer.as_ref().expect("a probe never errors here");
        assert_eq!(
            commands.len(),
            2,
            "both callers get the shared answer, got {commands:?}"
        );
    }
    assert_eq!(&answers[0], &answers[1], "one outcome, shared");
    assert_eq!(
        process_attempts(&fixture),
        1,
        "a second concurrent call spawns no second child"
    );
    assert!(
        fixture
            .store
            .list_sessions(fixture.workspace_id)
            .expect("list sessions")
            .is_empty(),
        "no session row, ever"
    );
    assert!(
        !fixture.probe_scratch().exists(),
        "one cleanup for one probe"
    );
    assert!(runtime.live_ids().is_empty(), "no child survives");
    runtime.stop_all();
}

// The composer asks this while someone is typing, so a probe that cannot be
// made is an empty list: never an error in front of a keystroke.
#[cfg(unix)]
#[test]
fn a_probe_without_a_pi_binary_answers_an_empty_list() {
    let fixture = SessionFixture::new("probe_no_binary");
    fixture.write_settings(Path::new("/nonexistent/nabla-test-pi"));
    let runtime = lifecycle_runtime();
    let probes = Arc::new(CommandProbes::new());

    let commands = workspace_commands_core(
        &probes,
        &fixture.store,
        &fixture.config_dir(),
        &fixture.dir,
        &runtime,
        fixture.workspace_id,
    )
    .expect("a missing binary is not an error");

    assert!(commands.is_empty(), "got {commands:?}");
    assert!(
        fixture
            .store
            .list_sessions(fixture.workspace_id)
            .expect("list sessions")
            .is_empty(),
        "a failed probe still writes no session row"
    );
    assert!(
        !fixture.probe_scratch().exists(),
        "and leaves no scratch file"
    );
    assert!(runtime.live_ids().is_empty());
}

// Same stance for a child that starts and dies: an empty list, not a failure.
#[cfg(unix)]
#[test]
fn a_probe_child_that_dies_answers_an_empty_list() {
    let fixture = SessionFixture::new("probe_dead_child");
    let script = fixture.write_dead_pi("dead-pi.sh");
    fixture.write_settings(&script);
    let runtime = lifecycle_runtime();
    let probes = Arc::new(CommandProbes::new());

    let commands = workspace_commands_core(
        &probes,
        &fixture.store,
        &fixture.config_dir(),
        &fixture.dir,
        &runtime,
        fixture.workspace_id,
    )
    .expect("a child that dies is not an error");

    assert!(commands.is_empty(), "got {commands:?}");
    assert!(!fixture.probe_scratch().exists());
    assert!(runtime.live_ids().is_empty());
    assert!(
        fixture
            .store
            .list_sessions(fixture.workspace_id)
            .expect("list sessions")
            .is_empty()
    );
}

// An id the store does not index is a contract violation, not a probe
// failure: it is reported, and it costs no child at all.
#[cfg(unix)]
#[test]
fn a_probe_for_an_unindexed_workspace_errors_without_spawning() {
    let fixture = SessionFixture::new("probe_unknown");
    let script = fixture.write_probe_pi("probe-pi.sh", 0);
    fixture.write_settings(&script);
    let runtime = lifecycle_runtime();
    let probes = Arc::new(CommandProbes::new());

    let err = workspace_commands_core(
        &probes,
        &fixture.store,
        &fixture.config_dir(),
        &fixture.dir,
        &runtime,
        424242,
    )
    .expect_err("an unindexed workspace cannot be probed");

    assert!(err.contains("unknown workspace"), "got {err:?}");
    assert_eq!(process_attempts(&fixture), 0, "nothing was spawned");
    assert!(runtime.live_ids().is_empty());
}
