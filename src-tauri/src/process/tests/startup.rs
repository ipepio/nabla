use super::*;

#[cfg(unix)]
#[test]
fn crash_before_ready_is_retried_exactly_once() {
    let scratch = Scratch::new("crash");
    let attempts = scratch.path("attempts");
    let marker = scratch.path("marker");
    let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI_CRASH);
    let collected = Arc::new(Collected::default());
    let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());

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
        .expect("spawn attempt");
    assert_eq!(report.outcome, StartupOutcome::Crashed);
    assert_eq!(report.status, RuntimeStatus::Crashed);
    assert_eq!(
        attempts_count(&attempts),
        STARTUP_MAX_ATTEMPTS,
        "a crash before ready is retried exactly once"
    );
    assert!(
        !manager.contains("s1"),
        "a crashed startup leaves no session"
    );

    let events = collected.wait_for("crashed status", |events| {
        statuses(events).contains(&RuntimeStatus::Crashed)
    });
    assert!(
        statuses(&events).contains(&RuntimeStatus::Spawning),
        "the leading Spawning transition is reported: {events:#?}"
    );
    // The startup failure is not a post-ready exit, so no process_exit is
    // invented for it.
    assert!(
        !events
            .iter()
            .any(|(_, event)| matches!(event, AgentEvent::ProcessExit { .. })),
        "startup failure must not fake a running session's exit: {events:#?}"
    );
}

#[cfg(unix)]
#[test]
fn startup_timeout_is_never_retried() {
    let scratch = Scratch::new("timeout");
    let attempts = scratch.path("attempts");
    let marker = scratch.path("marker");
    let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI_SILENT);
    let collected = Arc::new(Collected::default());
    let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());

    let started = Instant::now();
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
        .expect("spawn attempt");
    assert_eq!(report.outcome, StartupOutcome::Timeout);
    assert_eq!(report.status, RuntimeStatus::Crashed);
    assert_eq!(
        attempts_count(&attempts),
        1,
        "a timeout is never retried: respawning would burn another full deadline"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the injected deadline must bound the wait, took {:?}",
        started.elapsed()
    );
    assert_eq!(manager.status("s1"), None);
}

#[cfg(unix)]
#[test]
fn spawn_is_one_process_per_session() {
    let scratch = Scratch::new("duplicate");
    let attempts = scratch.path("attempts");
    let marker = scratch.path("marker");
    let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI);
    let collected = Arc::new(Collected::default());
    let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());

    manager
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
        .expect("first spawn");
    let second = manager.spawn(
        "s1",
        script.to_str().unwrap(),
        &scratch.path("s1.jsonl"),
        SessionModel {
            provider: TEST_PROVIDER,
            model: TEST_MODEL,
            thinking: None,
        },
        &scratch.dir,
    );
    assert!(
        matches!(second, Err(ProcessError::AlreadyRunning(_))),
        "S3: one process per session, got {second:?}"
    );
    // A second session gets its own process.
    manager
        .spawn(
            "s2",
            script.to_str().unwrap(),
            &scratch.path("s2.jsonl"),
            SessionModel {
                provider: TEST_PROVIDER,
                model: TEST_MODEL,
                thinking: None,
            },
            &scratch.dir,
        )
        .expect("second session spawn");
    assert!(manager.contains("s1") && manager.contains("s2"));
    assert_eq!(attempts_count(&attempts), 2);

    manager.stop_all();
    assert!(!manager.contains("s1") && !manager.contains("s2"));
}

// Concurrency: two spawns racing while the first is still starting must
// reserve the key atomically, so only one child is ever started.
#[cfg(unix)]
#[test]
fn concurrent_spawns_for_one_key_start_a_single_child() {
    let scratch = Scratch::new("concurrent_spawn");
    let attempts = scratch.path("attempts");
    let marker = scratch.path("marker");
    let script = write_script(
        &scratch,
        "fake-pi.sh",
        &attempts,
        &marker,
        FAKE_PI_SLOW_READY,
    );
    let collected = Arc::new(Collected::default());
    let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());
    let binary = script.to_string_lossy().to_string();
    let session_file = scratch.path("s1.jsonl");
    let cwd = scratch.dir.clone();
    let barrier = Arc::new(std::sync::Barrier::new(2));

    let results: Vec<Result<SpawnReport, ProcessError>> = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..2 {
            let manager = manager.clone();
            let binary = binary.clone();
            let session_file = session_file.clone();
            let cwd = cwd.clone();
            let barrier = Arc::clone(&barrier);
            handles.push(scope.spawn(move || {
                barrier.wait();
                manager.spawn(
                    "s1",
                    &binary,
                    &session_file,
                    SessionModel {
                        provider: TEST_PROVIDER,
                        model: TEST_MODEL,
                        thinking: None,
                    },
                    &cwd,
                )
            }));
        }
        handles
            .into_iter()
            .map(|handle| handle.join().expect("spawn thread panicked"))
            .collect()
    });

    assert_eq!(
        results.iter().filter(|result| result.is_ok()).count(),
        1,
        "exactly one spawn wins the key: {results:?}"
    );
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Err(ProcessError::AlreadyRunning(_))))
            .count(),
        1,
        "the losing spawn is rejected, never a second child: {results:?}"
    );
    assert_eq!(
        attempts_count(&attempts),
        1,
        "only one pi child may be started for the key"
    );
    assert_eq!(
        manager.status("s1").map(|snapshot| snapshot.status),
        Some(RuntimeStatus::Ready)
    );
    assert_eq!(manager.live_ids(), vec!["s1".to_string()]);
    manager.stop_all();
}

// Concurrency across the retry: the reservation outlives a crashed first
// attempt, so a spawn arriving while the retry is starting is rejected.
#[cfg(unix)]
#[test]
fn concurrent_spawn_during_retry_is_rejected() {
    let scratch = Scratch::new("retry_reserved");
    let attempts = scratch.path("attempts");
    let marker = scratch.path("marker");
    let script = write_script(
        &scratch,
        "fake-pi.sh",
        &attempts,
        &marker,
        FAKE_PI_CRASH_THEN_SLOW_READY,
    );
    let collected = Arc::new(Collected::default());
    let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());
    let binary = script.to_string_lossy().to_string();
    let session_file = scratch.path("s1.jsonl");
    let cwd = scratch.dir.clone();

    let spawner = {
        let manager = manager.clone();
        let binary = binary.clone();
        let session_file = session_file.clone();
        let cwd = cwd.clone();
        thread::spawn(move || {
            manager.spawn(
                "s1",
                &binary,
                &session_file,
                SessionModel {
                    provider: TEST_PROVIDER,
                    model: TEST_MODEL,
                    thinking: None,
                },
                &cwd,
            )
        })
    };

    let deadline = Instant::now() + Duration::from_secs(5);
    while attempts_count(&attempts) < 2 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        attempts_count(&attempts),
        2,
        "the crashed attempt must have reached its retry"
    );
    let duplicate = manager.spawn(
        "s1",
        &binary,
        &session_file,
        SessionModel {
            provider: TEST_PROVIDER,
            model: TEST_MODEL,
            thinking: None,
        },
        &cwd,
    );
    assert!(
        matches!(duplicate, Err(ProcessError::AlreadyRunning(_))),
        "a spawn during the retry must be rejected: {duplicate:?}"
    );

    let report = spawner
        .join()
        .expect("spawn thread panicked")
        .expect("spawn");
    assert_eq!(
        report.outcome,
        StartupOutcome::Ready,
        "stderr: {:?}",
        report.stderr_tail
    );
    assert_eq!(
        attempts_count(&attempts),
        2,
        "one initial try plus one retry"
    );
    assert_eq!(manager.live_ids(), vec!["s1".to_string()]);
    manager.stop_all();
}

// A Running session is still live: it must be reported by live_ids and block
// a duplicate spawn just like Ready/Spawning.
#[cfg(unix)]
#[test]
fn running_session_counts_as_live_and_blocks_duplicate_spawn() {
    let scratch = Scratch::new("running_live");
    let attempts = scratch.path("attempts");
    let marker = scratch.path("marker");
    let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI);
    let collected = Arc::new(Collected::default());
    let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());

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
    assert_eq!(report.outcome, StartupOutcome::Ready);
    let pid = report.pid.expect("ready child has a pid");
    let response = manager
        .send("s1", "prompt", {
            let mut map = Map::new();
            map.insert("message".to_string(), json!("hi"));
            map
        })
        .expect("prompt response");
    assert!(response.success);
    assert_eq!(
        manager.status("s1").map(|snapshot| snapshot.status),
        Some(RuntimeStatus::Running)
    );
    assert_eq!(
        manager.live_ids(),
        vec!["s1".to_string()],
        "Running must count as a live session"
    );

    let duplicate = manager.spawn(
        "s1",
        script.to_str().unwrap(),
        &scratch.path("s1.jsonl"),
        SessionModel {
            provider: TEST_PROVIDER,
            model: TEST_MODEL,
            thinking: None,
        },
        &scratch.dir,
    );
    assert!(
        matches!(duplicate, Err(ProcessError::AlreadyRunning(_))),
        "a Running session must not be replaced by a competing spawn: {duplicate:?}"
    );
    assert_eq!(
        manager.status("s1"),
        Some(SessionSnapshot {
            status: RuntimeStatus::Running,
            pid,
            error: None,
        }),
        "the live Running process stays registered untouched"
    );
    assert_eq!(attempts_count(&attempts), 1);
    manager.stop_all();
}

// A late Ready must never resurrect a terminal status published by the exit
// watcher or by a stop.
#[test]
fn terminal_status_is_not_resurrected_by_late_ready() {
    let collected = Arc::new(Collected::default());
    let sink = collected.sink();
    for terminal in [RuntimeStatus::Crashed, RuntimeStatus::Stopped] {
        let status = Mutex::new(RuntimeStatus::Ready);
        let error = (terminal == RuntimeStatus::Crashed).then(|| "boom".to_string());
        set_status(&sink, "s1", &status, terminal, error);
        let final_status = set_status(&sink, "s1", &status, RuntimeStatus::Ready, None);
        assert_eq!(
            final_status, terminal,
            "a late Ready must not overwrite {terminal:?}"
        );
        assert_eq!(*lock(&status), terminal);
    }
    let seen = statuses(&collected.snapshot());
    assert!(
        !seen.contains(&RuntimeStatus::Ready),
        "no Ready event may follow a terminal one: {seen:?}"
    );
}
