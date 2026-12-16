use super::*;

// S5: opening an already-open session reuses its process. One spawn attempt
// proves no second child was started, and the pid must be the same one: the
// row id is the runtime key (S1).
#[cfg(unix)]
#[test]
fn open_session_twice_reuses_the_same_process() {
    let fixture = SessionFixture::new("open_idempotent");
    let script = fixture.write_fake_pi("fake-pi.sh");
    fixture.write_settings(&script);
    let row = fixture.add_session("s1.jsonl", true, "");
    let runtime = lifecycle_runtime();
    let key = row.id.to_string();
    let gate = registered_gate();

    let first = block_on(open_session_core(
        &fixture.store,
        &runtime,
        &fixture.config_dir(),
        &gate,
        &key,
    ))
    .expect("first open");
    assert_eq!(first.status, RuntimeStatus::Ready);
    assert!(first.pid > 0);
    assert_eq!(
        first.pi_session_path, row.pi_session_path,
        "the answer carries the indexed session file"
    );
    assert_eq!(
        runtime.live_ids(),
        vec![key.clone()],
        "the id is the live runtime key"
    );

    let second = block_on(open_session_core(
        &fixture.store,
        &runtime,
        &fixture.config_dir(),
        &gate,
        &key,
    ))
    .expect("second open");
    assert_eq!(second.pid, first.pid, "S5: no second process per session");
    assert!(
        matches!(second.status, RuntimeStatus::Ready | RuntimeStatus::Running),
        "asking a reused child for its model may move it to running: {:?}",
        second.status
    );
    assert_eq!(
        process_attempts(&fixture),
        1,
        "an already-open session never respawns"
    );

    runtime.stop_all();
}

// S3: a closed session opens on the file the index points at, so pi resumes
// that transcript instead of starting a new one.
#[cfg(unix)]
#[test]
fn open_session_spawns_on_the_indexed_session_file() {
    let fixture = SessionFixture::new("open_session_file");
    let script = fixture.write_fake_pi("fake-pi.sh");
    fixture.write_settings(&script);
    let row = fixture.add_session("s7.jsonl", true, "");
    let runtime = lifecycle_runtime();

    let dto = block_on(open_session_core(
        &fixture.store,
        &runtime,
        &fixture.config_dir(),
        &registered_gate(),
        &row.id.to_string(),
    ))
    .expect("open session");
    assert_eq!(dto.status, RuntimeStatus::Ready);
    assert_eq!(dto.session_id, row.id.to_string());

    let argv = recorded_argv(&fixture, "fake-pi.sh");
    let session_at = argv
        .iter()
        .position(|arg| arg == "--session")
        .expect("the child must be told which session to resume");
    assert_eq!(
        argv.get(session_at + 1).map(String::as_str),
        Some(row.pi_session_path.as_str()),
        "S3: pi opens the indexed file, got {argv:?}"
    );
    // The whole invocation stays the existing shape: rpc mode plus the
    // configured provider/model (S7).
    assert_eq!(argv.first().map(String::as_str), Some("--mode"));
    assert_eq!(argv.get(1).map(String::as_str), Some("rpc"));

    runtime.stop_all();
}

// Defect L8: the wait for the boot-time registration is a synchronous
// `Condvar` wait, so it runs on a `spawn_blocking` worker, never on an async
// thread. This test runs the reopen path on a *current-thread* runtime: an
// inline wait would hold that single thread for the whole timeout, so the
// completion below could not run until it had expired.
#[cfg(unix)]
#[test]
fn the_registration_wait_never_blocks_the_async_runtime() {
    let fixture = SessionFixture::new("registration_async");
    let script = fixture.write_fake_pi("fake-pi.sh");
    fixture.write_settings(&script);
    let row = fixture.add_session("s9.jsonl", true, "");
    let runtime = lifecycle_runtime();
    let gate = Arc::new(RegistrationGate::new());

    let store = fixture.store.clone();
    let manager = runtime.clone();
    let config_dir = fixture.config_dir();
    let key = row.id.to_string();
    let waiting = gate.clone();
    let current_thread = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a current-thread runtime");

    let started = Instant::now();
    let dto = current_thread
        .block_on(async move {
            let open = tokio::spawn(async move {
                open_session_core(&store, &manager, &config_dir, &waiting, &key).await
            });
            // The task is what reaches the wait: yield so it gets there, then
            // report from this same thread. An inline wait would keep these
            // lines from running at all until the timeout had passed.
            tokio::task::yield_now().await;
            std::thread::sleep(Duration::from_millis(80));
            gate.complete(RegistrationOutcome::Registered);
            open.await.expect("the open task must not panic")
        })
        .expect("a session opens while the registration is still running");
    let elapsed = started.elapsed();

    assert_eq!(dto.status, RuntimeStatus::Ready);
    assert!(
        elapsed < Duration::from_secs(3),
        "the wait is off the async thread: the session opened after {elapsed:?}"
    );
    runtime.stop_all();
}

// The defect itself (L8), on the path it was reported from: a session created
// right after boot must not start pi while the `nabla-browser` entry is still
// being written, because pi reads `mcp.json` exactly once.
#[cfg(unix)]
#[test]
fn a_session_created_while_the_registration_runs_waits_before_spawning() {
    let fixture = SessionFixture::new("start_gate");
    let script = fixture.write_fake_pi("fake-pi.sh");
    fixture.write_settings(&script);
    let runtime = lifecycle_runtime();
    let gate = Arc::new(RegistrationGate::new());

    let pending = prepare_session_start(
        &fixture.store,
        &fixture.config_dir(),
        &fixture.dir,
        &runtime,
        fixture.workspace_id,
    )
    .expect("prepare a start");
    let key = pending.session.session_id.clone();

    // Exactly what the detached task runs, on a worker thread of its own.
    let booting = {
        let gate = gate.clone();
        std::thread::spawn(move || boot_session(pending.spawn, gate))
    };

    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(
        process_attempts(&fixture),
        0,
        "pi must not start inside the registration window"
    );

    gate.complete(RegistrationOutcome::Registered);
    booting.join().expect("the boot thread panicked");

    assert_eq!(
        process_attempts(&fixture),
        1,
        "pi starts once the entry is there"
    );
    assert_eq!(
        runtime.live_ids(),
        vec![key],
        "the index row id is still the runtime key"
    );

    runtime.stop_all();
}

// The honesty half of L8: a failed registration costs the browser tools, not
// the session. The pane and the app work without them, so a session that
// cannot have the tools still starts — and says so once, with its cost.
#[cfg(unix)]
#[test]
fn a_failed_registration_still_lets_the_session_start() {
    let fixture = SessionFixture::new("registration_failed");
    let script = fixture.write_fake_pi("fake-pi.sh");
    fixture.write_settings(&script);
    let row = fixture.add_session("s10.jsonl", true, "");
    let runtime = lifecycle_runtime();
    let gate = Arc::new(RegistrationGate::new());
    gate.complete(RegistrationOutcome::Failed(
        "pi is not installed".to_string(),
    ));

    let dto = block_on(open_session_core(
        &fixture.store,
        &runtime,
        &fixture.config_dir(),
        &gate,
        &row.id.to_string(),
    ))
    .expect("a failed registration must not block the session");
    assert_eq!(dto.status, RuntimeStatus::Ready);
    assert_eq!(process_attempts(&fixture), 1, "pi still starts");

    runtime.stop_all();
}

// S3 negative guard: an id that is not indexed is an error and must never
// start a process.
#[cfg(unix)]
#[test]
fn open_session_for_an_unknown_id_errors_without_spawning() {
    let fixture = SessionFixture::new("open_unknown");
    let script = fixture.write_fake_pi("fake-pi.sh");
    fixture.write_settings(&script);
    let runtime = lifecycle_runtime();

    let err = block_on(open_session_core(
        &fixture.store,
        &runtime,
        &fixture.config_dir(),
        &registered_gate(),
        "424242",
    ))
    .expect_err("an unindexed id cannot be opened");
    assert!(
        err.contains("unknown session") && err.contains("424242"),
        "the error names the id, got {err:?}"
    );
    // A non-numeric id is rejected before anything is spawned too.
    let non_numeric = block_on(open_session_core(
        &fixture.store,
        &runtime,
        &fixture.config_dir(),
        &registered_gate(),
        "not-a-number",
    ))
    .expect_err("a non-numeric id cannot be opened");
    assert!(non_numeric.contains("not-a-number"), "got {non_numeric:?}");

    assert!(runtime.live_ids().is_empty(), "no process may be created");
    assert_eq!(
        process_attempts(&fixture),
        0,
        "the engine must never be started for an absent row"
    );
}

// S1/S7: creating a session answers as soon as its index row exists. The
// engine boots behind that answer, so the caller gets `spawning` with no pid
// instead of waiting out pi's readiness probe — the wait that kept the
// composer disabled for seconds.
#[cfg(unix)]
#[test]
fn start_session_answers_spawning_before_pi_boots() {
    let fixture = SessionFixture::new("start_spawning");
    let script = fixture.write_fake_pi("fake-pi.sh");
    fixture.write_settings(&script);
    let runtime = lifecycle_runtime();

    let pending = prepare_session_start(
        &fixture.store,
        &fixture.config_dir(),
        &fixture.dir,
        &runtime,
        fixture.workspace_id,
    )
    .expect("prepare a start");

    assert_eq!(pending.session.status, RuntimeStatus::Spawning);
    assert_eq!(pending.session.pid, 0, "nothing is running yet");
    assert_eq!(pending.session.workspace_id, fixture.workspace_id);

    // The row is already readable through the index: the panel renders the
    // session before pi exists.
    let indexed = fixture
        .store
        .list_sessions(fixture.workspace_id)
        .expect("list sessions");
    assert_eq!(
        indexed.len(),
        1,
        "the index row is written before the spawn"
    );
    assert_eq!(indexed[0].id.to_string(), pending.session.session_id);
    assert_eq!(indexed[0].pi_session_path, pending.session.pi_session_path);

    // The path pi owns lives in the app's sessions directory and nothing has
    // written it yet: pi creates it.
    let session_file = PathBuf::from(&pending.session.pi_session_path);
    assert!(
        session_file.starts_with(fixture.dir.join("sessions")),
        "got {}",
        session_file.display()
    );
    assert!(!session_file.exists(), "pi owns that file, not the app");

    // Preparing is not starting: no child, not even an attempt.
    assert!(runtime.live_ids().is_empty());
    assert_eq!(process_attempts(&fixture), 0);
}

// The other half of that answer: the background spawn is not a silent one.
// Every transition reaches the sink the host forwards to the webview, so a
// start that ends `ready` — or `crashed` — is visible there and nowhere else.
#[cfg(unix)]
#[test]
fn the_background_spawn_reports_its_lifecycle_through_the_runtime_events() {
    let fixture = SessionFixture::new("start_spawn_events");
    let script = fixture.write_fake_pi("fake-pi.sh");
    fixture.write_settings(&script);
    let (runtime, seen) = recording_runtime();

    let pending = prepare_session_start(
        &fixture.store,
        &fixture.config_dir(),
        &fixture.dir,
        &runtime,
        fixture.workspace_id,
    )
    .expect("prepare a start");
    // Exactly what the detached task runs; run here so the test can assert
    // on the events instead of racing them.
    pending.spawn.run();

    let statuses = seen.lock().expect("read statuses").clone();
    assert_eq!(
        statuses.first(),
        Some(&RuntimeStatus::Spawning),
        "the attempt is announced before anything can fail: {statuses:?}"
    );
    assert!(
        statuses.contains(&RuntimeStatus::Ready),
        "a start that lands is reported as ready: {statuses:?}"
    );
    assert_eq!(process_attempts(&fixture), 1, "one child, one attempt");
    assert_eq!(
        runtime.live_ids(),
        vec![pending.session.session_id.clone()],
        "the index row id is the runtime key"
    );

    runtime.stop_all();
}

// Everything that can fail before a child exists keeps the error mapping it
// always had, and nothing is left behind when it does fail.
#[test]
fn start_session_keeps_the_error_map_of_the_steps_before_the_spawn() {
    let fixture = SessionFixture::new("start_errors");
    let runtime = lifecycle_runtime();

    let unknown = prepare_session_start(
        &fixture.store,
        &fixture.config_dir(),
        &fixture.dir,
        &runtime,
        4242,
    )
    .err()
    .expect("an unindexed workspace cannot start a session");
    assert_eq!(unknown, "unknown workspace: 4242");

    // Unreadable preferences are the same failure they were before: pi's
    // path, provider and model are configured per start.
    std::fs::create_dir_all(fixture.config_dir()).expect("create config dir");
    std::fs::write(settings_file(&fixture.config_dir()), "{not json at all")
        .expect("write broken settings");
    let broken = prepare_session_start(
        &fixture.store,
        &fixture.config_dir(),
        &fixture.dir,
        &runtime,
        fixture.workspace_id,
    )
    .err()
    .expect("unreadable settings cannot start a session");
    assert!(!broken.is_empty(), "the failure carries a reason");

    // A failed prepare leaves no row behind, so the index never lists a
    // session no process could ever be started for.
    assert!(
        fixture
            .store
            .list_sessions(fixture.workspace_id)
            .expect("list sessions")
            .is_empty(),
        "nothing is indexed when the start failed before the spawn"
    );
    assert!(runtime.live_ids().is_empty());
}
