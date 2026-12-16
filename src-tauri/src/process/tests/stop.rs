use super::*;

// A sink callback that synchronously stops its own in-flight spawn must not
// wait for the spawn owner thread (itself) or panic: it flags cancellation
// and the owner cleans up as soon as the callback returns.
#[cfg(unix)]
#[test]
fn reentrant_stop_from_spawn_sink_cancels_without_deadlock() {
    let scratch = Scratch::new("reentrant_stop");
    let attempts = scratch.path("attempts");
    let marker = scratch.path("marker");
    let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI);
    let manager_slot: Arc<StdMutex<Option<ProcessManager>>> = Arc::new(StdMutex::new(None));
    let stop_ok = Arc::new(StdMutex::new(None));
    let reentered = Arc::new(AtomicBool::new(false));
    let sink: EventSink = {
        let manager_slot = Arc::clone(&manager_slot);
        let stop_ok = Arc::clone(&stop_ok);
        let reentered = Arc::clone(&reentered);
        Arc::new(move |key: &str, event: &AgentEvent| {
            if matches!(
                event,
                AgentEvent::ProcessStatus {
                    status: RuntimeStatus::Spawning,
                    ..
                }
            ) && !reentered.swap(true, Ordering::SeqCst)
            {
                let manager = manager_slot
                    .lock()
                    .unwrap()
                    .clone()
                    .expect("manager installed before spawn");
                let ok = manager.stop_and_wait(key).is_ok();
                *stop_ok.lock().unwrap() = Some(ok);
            }
        })
    };
    let manager = ProcessManager::with_timeouts(sink, test_timeouts());
    *manager_slot.lock().unwrap() = Some(manager.clone());
    let binary = script.to_string_lossy().to_string();
    let session_file = scratch.path("s1.jsonl");
    let cwd = scratch.dir.clone();
    let (done_tx, done_rx) = mpsc::channel();
    let spawner = {
        let manager = manager.clone();
        thread::spawn(move || {
            let report = manager.spawn(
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
            let _ = done_tx.send(report);
        })
    };

    let report = done_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("reentrant stop must not deadlock the spawn owner")
        .expect("spawn");
    assert_eq!(report.outcome, StartupOutcome::Aborted);
    assert_eq!(report.status, RuntimeStatus::Stopped);
    assert_eq!(
        *stop_ok.lock().unwrap(),
        Some(true),
        "owner-thread cancellation is accepted without waiting"
    );
    assert_eq!(attempts_count(&attempts), 0, "no child may be started");
    assert!(!manager.contains("s1"));
    spawner.join().expect("spawn thread panicked");
    manager.stop_all();
}

// A stop for a pending start whose owner is blocked must time out bounded
// and return an error instead of claiming success or hanging.
#[cfg(unix)]
#[test]
fn stop_of_stuck_pending_spawn_is_bounded_and_not_success() {
    let scratch = Scratch::new("pending_timeout");
    let attempts = scratch.path("attempts");
    let marker = scratch.path("marker");
    let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI);
    let entered = Arc::new(AtomicBool::new(false));
    let gate = Arc::new((StdMutex::new(false), Condvar::new()));
    let sink: EventSink = {
        let entered = Arc::clone(&entered);
        let gate = Arc::clone(&gate);
        Arc::new(move |_, event: &AgentEvent| {
            if matches!(
                event,
                AgentEvent::ProcessStatus {
                    status: RuntimeStatus::Spawning,
                    ..
                }
            ) && !entered.swap(true, Ordering::SeqCst)
            {
                let (released, cv) = &*gate;
                let mut guard = released.lock().unwrap();
                while !*guard {
                    guard = cv.wait(guard).unwrap();
                }
            }
        })
    };
    let timeouts = Timeouts {
        stop_grace: Duration::from_millis(40),
        kill_grace: Duration::from_millis(40),
        ..test_timeouts()
    };
    let manager = ProcessManager::with_timeouts(sink, timeouts);
    let binary = script.to_string_lossy().to_string();
    let session_file = scratch.path("s1.jsonl");
    let cwd = scratch.dir.clone();
    let spawner = {
        let manager = manager.clone();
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
    while !entered.load(Ordering::SeqCst) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        entered.load(Ordering::SeqCst),
        "spawn never reached its sink"
    );

    let (stop_tx, stop_rx) = mpsc::channel();
    let stopper = {
        let manager = manager.clone();
        thread::spawn(move || {
            let _ = stop_tx.send(manager.stop_and_wait("s1"));
        })
    };
    let stopped = stop_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("stop must return within its bound");
    {
        let (released, cv) = &*gate;
        *released.lock().unwrap() = true;
        cv.notify_all();
    }
    assert!(
        matches!(stopped, Err(ProcessError::StopTimeout(_))),
        "a timed-out pending stop must not report success: {stopped:?}"
    );
    let report = spawner
        .join()
        .expect("spawn thread panicked")
        .expect("spawn");
    assert_eq!(report.outcome, StartupOutcome::Aborted);
    assert_eq!(attempts_count(&attempts), 0);
    stopper.join().expect("stop thread panicked");
    assert!(!manager.contains("s1"));
}

// Stop during the startup wait cancels the pending spawn, kills its child and
// returns only after the reservation is gone; the spawn reports Aborted.
#[cfg(unix)]
#[test]
fn stop_during_pending_spawn_cancels_it_and_leaves_no_child() {
    let scratch = Scratch::new("stop_pending");
    let attempts = scratch.path("attempts");
    let marker = scratch.path("marker");
    let script = write_script(
        &scratch,
        "fake-pi.sh",
        &attempts,
        &marker,
        FAKE_PI_SLOW_START,
    );
    let collected = Arc::new(Collected::default());
    let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());
    let binary = script.to_string_lossy().to_string();
    let session_file = scratch.path("s1.jsonl");
    let cwd = scratch.dir.clone();

    let spawner = {
        let manager = manager.clone();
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
    loop {
        let snapshot = manager.status("s1");
        if matches!(&snapshot, Some(snapshot) if snapshot.status == RuntimeStatus::Spawning && snapshot.pid > 0)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the pending child never became visible: {snapshot:?}"
        );
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        manager.live_ids(),
        vec!["s1".to_string()],
        "a pending start is live until cancelled"
    );

    let started = Instant::now();
    manager.stop_and_wait("s1").expect("stop pending");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "stopping a pending startup must not wait out the whole ready deadline: {:?}",
        started.elapsed()
    );
    let report = spawner
        .join()
        .expect("spawn thread panicked")
        .expect("spawn");
    assert_eq!(report.outcome, StartupOutcome::Aborted);
    assert_eq!(report.status, RuntimeStatus::Stopped);
    assert!(!statuses(&collected.snapshot()).contains(&RuntimeStatus::Crashed));
    assert_eq!(attempts_count(&attempts), 1, "no retry after cancellation");
    assert!(!manager.contains("s1"), "the reservation must be gone");
    assert!(manager.status("s1").is_none());
    assert!(manager.live_ids().is_empty());
    let deadline = Instant::now() + Duration::from_secs(5);
    while !marker.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        std::fs::read_to_string(&marker)
            .unwrap_or_default()
            .contains("exited"),
        "the cancelled child must be reaped"
    );
}

// Shutdown uses the same pending coordination: stop_all cancels a start that
// has not registered yet instead of leaving it to become ready afterwards.
#[cfg(unix)]
#[test]
fn stop_all_during_pending_spawn_cancels_it() {
    let scratch = Scratch::new("stop_all_pending");
    let attempts = scratch.path("attempts");
    let marker = scratch.path("marker");
    let script = write_script(
        &scratch,
        "fake-pi.sh",
        &attempts,
        &marker,
        FAKE_PI_SLOW_START,
    );
    let collected = Arc::new(Collected::default());
    let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());
    let binary = script.to_string_lossy().to_string();
    let session_file = scratch.path("s1.jsonl");
    let cwd = scratch.dir.clone();

    let spawner = {
        let manager = manager.clone();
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
    while attempts_count(&attempts) == 0 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(attempts_count(&attempts), 1);

    manager.stop_all();
    let report = spawner
        .join()
        .expect("spawn thread panicked")
        .expect("spawn");
    assert_eq!(report.outcome, StartupOutcome::Aborted);
    assert!(manager.status("s1").is_none());
    assert!(manager.live_ids().is_empty());
    assert_eq!(attempts_count(&attempts), 1);
}

// Stop during the retry cancels the second attempt too and never starts a
// third one.
#[cfg(unix)]
#[test]
fn stop_during_retry_cancels_the_pending_spawn() {
    let scratch = Scratch::new("stop_retry");
    let attempts = scratch.path("attempts");
    let marker = scratch.path("marker");
    let script = write_script(
        &scratch,
        "fake-pi.sh",
        &attempts,
        &marker,
        FAKE_PI_CRASH_THEN_WAIT,
    );
    let collected = Arc::new(Collected::default());
    let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());
    let binary = script.to_string_lossy().to_string();
    let session_file = scratch.path("s1.jsonl");
    let cwd = scratch.dir.clone();

    let spawner = {
        let manager = manager.clone();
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
    assert_eq!(attempts_count(&attempts), 2, "retry must have started");

    manager.stop_and_wait("s1").expect("stop retry");
    let report = spawner
        .join()
        .expect("spawn thread panicked")
        .expect("spawn");
    assert_eq!(report.outcome, StartupOutcome::Aborted);
    assert_eq!(
        attempts_count(&attempts),
        2,
        "no third attempt after cancellation"
    );
    assert!(manager.status("s1").is_none());
    assert!(manager.live_ids().is_empty());
}

// Handles are cheap to clone so a Tauri command can move one onto a worker
// thread instead of blocking the IPC thread on a spawn. Every handle shares
// the one registry, and only the last one owns the children (S1): dropping a
// clone must never kill a live pi.
#[cfg(unix)]
#[test]
fn cloning_the_manager_shares_the_registry_and_never_stops_the_children() {
    let scratch = Scratch::new("clone");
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
    assert_eq!(
        report.outcome,
        StartupOutcome::Ready,
        "stderr: {:?}",
        report.stderr_tail
    );
    let pid = report.pid.expect("a ready child has a pid");

    let worker = manager.clone();
    assert_eq!(
        worker.live_ids(),
        vec!["s1".to_string()],
        "a clone addresses the same registry, not a second one"
    );
    assert_eq!(
        worker.status("s1"),
        manager.status("s1"),
        "both handles report the same live child"
    );

    drop(worker);
    assert_eq!(
        manager.status("s1").map(|snapshot| snapshot.pid),
        Some(pid),
        "dropping a clone must not stop the child it did not start"
    );
    assert_eq!(
        manager.status("s1").map(|snapshot| snapshot.status),
        Some(RuntimeStatus::Ready),
        "the registry entry survives the clone's drop"
    );

    manager.stop_and_wait("s1").expect("stop");
    assert!(manager.live_ids().is_empty());
}

// S5: the live-id list is read from the registry, so it reflects a spawned
// session without spawning anything and drops the id once the child is
// stopped. The ids must never be empty for a live child (the list paints
// the per-session state in the UI).
#[cfg(unix)]
#[test]
fn live_ids_lists_a_spawned_session_and_drops_it_after_stop() {
    let scratch = Scratch::new("live_ids");
    let attempts = scratch.path("attempts");
    let marker = scratch.path("marker");
    let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI);
    let collected = Arc::new(Collected::default());
    let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());
    assert_eq!(
        manager.live_ids(),
        Vec::<String>::new(),
        "nothing spawned yet"
    );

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
        .expect("second spawn");
    assert_eq!(
        manager.live_ids(),
        vec!["s1".to_string(), "s2".to_string()],
        "live ids come from the registry and are stable"
    );
    assert_eq!(
        attempts_count(&attempts),
        2,
        "reading live ids never spawns"
    );

    manager.stop_and_wait("s1").expect("stop s1");
    assert_eq!(manager.live_ids(), vec!["s2".to_string()]);
    manager.stop_all();
    assert!(
        manager.live_ids().is_empty(),
        "a stopped session is not live"
    );
}

// ── the master gate (S3, S8 of `agent-profiles.md`) ──────────────────────
