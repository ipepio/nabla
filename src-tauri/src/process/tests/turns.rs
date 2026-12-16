use super::*;

#[cfg(unix)]
#[test]
fn retirement_vetoes_streaming_then_releases_only_the_idle_child() {
    let scratch = Scratch::new("hibernate");
    let script = write_script(
        &scratch,
        "idle.sh",
        &scratch.path("tries"),
        &scratch.path("done"),
        r#"#!/bin/sh
printf '%s\n' '{"type":"response","id":"__startup_probe__","success":true}'
active=true
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([0-9]*\)".*/\1/p')
  [ -n "$id" ] || continue
  printf '{"type":"response","id":"%s","success":true,"data":{"isStreaming":%s,"isCompacting":false,"pendingMessageCount":0}}\n' "$id" "$active"
  active=false
done
"#,
    );
    let manager = ProcessManager::with_timeouts(Arc::new(|_, _| {}), test_timeouts());
    let model = SessionModel {
        provider: TEST_PROVIDER,
        model: TEST_MODEL,
        thinking: None,
    };
    let report = manager
        .spawn(
            "1",
            script.to_str().unwrap(),
            &scratch.path("one.jsonl"),
            model,
            &scratch.dir,
        )
        .unwrap();
    assert_eq!(report.status, RuntimeStatus::Ready);
    assert!(!manager.hibernate_idle("1"));
    assert!(manager.hibernate_idle("1"));
    assert!(manager.live_ids().is_empty());
}

// S2 of `turn-continuity.md`: a stop goes through pi's own `abort` and waits
// for the turn to settle, so the session — and the turn it just closed —
// survive instead of dying with the pipe.
#[cfg(unix)]
#[test]
fn abort_settles_the_turn_and_keeps_the_session_alive() {
    let scratch = Scratch::new("abort_settles");
    let attempts = scratch.path("attempts");
    let marker = scratch.path("marker");
    let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI_ABORT);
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

    // A turn really is running, so the abort has something to close.
    let prompt = manager
        .send("s1", "prompt", {
            let mut map = Map::new();
            map.insert("message".to_string(), json!("hi"));
            map
        })
        .expect("prompt response");
    assert!(prompt.success);
    assert_eq!(
        manager.status("s1").map(|s| s.status),
        Some(RuntimeStatus::Running)
    );

    let started = Instant::now();
    let outcome = manager.abort_and_wait("s1").expect("abort");
    let waited = started.elapsed();

    assert_eq!(outcome, AbortOutcome::Settled, "pi closed the turn itself");
    assert!(
        waited < test_timeouts().abort_grace,
        "a settled abort returns inside the grace instead of waiting it out: {waited:?}"
    );
    // S2: the session survives, addressable, with no kill behind the stop.
    assert!(
        manager.contains("s1"),
        "a settled stop must not unregister the session"
    );
    assert_eq!(
        manager.status("s1").map(|s| s.status),
        Some(RuntimeStatus::Ready),
        "the process is idle again, not stopped"
    );
    let events = collected.snapshot();
    assert!(
        !events
            .iter()
            .any(|(_, event)| matches!(event, AgentEvent::ProcessExit { .. })),
        "nothing was killed, so nothing exited: {events:#?}"
    );
    // The turn ended through the protocol, with the reason the UI needs.
    assert!(
        events.iter().any(|(key, event)| key == "s1"
            && matches!(
                event,
                AgentEvent::TurnEnd {
                    stop_reason: Some(StopReason::Aborted),
                    ..
                }
            )),
        "the aborted turn is forwarded with its reason: {events:#?}"
    );
    // The request reached the child as the protocol's own frame, once, with
    // our id and no empty payload fields.
    let aborts = recorded_aborts(&scratch, "fake-pi.sh");
    assert_eq!(aborts.len(), 1, "exactly one abort frame: {aborts:?}");
    let frame: Value = serde_json::from_str(&aborts[0]).expect("one JSON line");
    assert_eq!(frame["type"], json!("abort"));
    assert_eq!(
        frame["id"],
        json!("2"),
        "the id is ours, minted like every other request"
    );
    assert_eq!(
        frame.as_object().map(Map::len),
        Some(2),
        "nothing but the type and the id travels: {}",
        aborts[0]
    );

    // And the session still takes work: the same child answers a new turn.
    let again = manager
        .send("s1", "prompt", {
            let mut map = Map::new();
            map.insert("message".to_string(), json!("again"));
            map
        })
        .expect("the session must stay usable after a settled stop");
    assert!(again.success);
    assert_eq!(
        attempts_count(&attempts),
        1,
        "the stop never respawned the child"
    );
    manager.stop_all();
}

// S2: the fallback is today's behaviour, unchanged. A child that ignores the
// abort is killed after the bounded wait, unregistered, and reported Stopped
// with its synthetic exit — exactly what a stop did before this feature.
#[cfg(unix)]
#[test]
fn a_child_that_never_settles_is_killed_after_the_grace() {
    let scratch = Scratch::new("abort_deaf");
    let attempts = scratch.path("attempts");
    let marker = scratch.path("marker");
    let script = write_script(
        &scratch,
        "fake-pi.sh",
        &attempts,
        &marker,
        FAKE_PI_ABORT_DEAF,
    );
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

    let started = Instant::now();
    let outcome = manager.abort_and_wait("s1").expect("abort");
    let waited = started.elapsed();

    assert_eq!(
        outcome,
        AbortOutcome::Killed,
        "a child that never settles is killed"
    );
    assert!(
        waited >= test_timeouts().abort_grace,
        "the abort is given its whole grace before the kill: {waited:?}"
    );
    assert_eq!(
        recorded_aborts(&scratch, "fake-pi.sh").len(),
        1,
        "the abort was really sent before the kill"
    );
    assert!(
        !manager.contains("s1"),
        "a killed session is no longer registered"
    );
    assert_eq!(manager.status("s1"), None);
    let events = collected.wait_for("stopped status", |events| {
        statuses(events).contains(&RuntimeStatus::Stopped)
    });
    assert!(
        events.iter().any(|(key, event)| key == "s1"
            && matches!(event, AgentEvent::ProcessExit { code: Some(0), .. })),
        "the kill still reports the synthetic exit: {events:#?}"
    );
}

// S2 keeps `stop_and_wait`'s contract on this new path too: a stop for a key
// nothing runs under is nothing to abort and nothing to kill, not an error.
#[test]
fn abort_without_a_session_reports_nothing_running() {
    let collected = Arc::new(Collected::default());
    let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());
    assert_eq!(
        manager.abort_and_wait("ghost").expect("idempotent"),
        AbortOutcome::NotRunning
    );
    assert!(
        collected.snapshot().is_empty(),
        "nothing to stop, nothing announced"
    );
}
