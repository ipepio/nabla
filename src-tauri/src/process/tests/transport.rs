use super::*;

// B2 end to end: a request from the child reaches the sink typed, and the
// answer reaches the child's stdin as the exact protocol line.
#[cfg(unix)]
#[test]
fn extension_ui_request_is_forwarded_then_answered_on_stdin() {
    let scratch = Scratch::new("ui_answer");
    let attempts = scratch.path("attempts");
    let marker = scratch.path("marker");
    let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI_UI);
    let collected = Arc::new(Collected::default());
    let extension = scratch.path("nabla-ask.ts");
    let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts())
        .with_ask_extension(extension.clone());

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

    // The extension path reached the child as a second `-e`.
    let args = recorded_args(&scratch, "fake-pi.sh");
    let extension_flag = args
        .iter()
        .position(|arg| arg == extension.to_string_lossy().as_ref());
    let extension_at = extension_flag.expect("-e <path> must reach the child");
    assert_eq!(args.get(extension_at - 1).map(String::as_str), Some("-e"));

    // The question is typed on the way to the webview.
    let events = collected.wait_for("extension ui request", |events| {
        events.iter().any(|(key, event)| {
            key == "s1" && matches!(event, AgentEvent::ExtensionUiRequest { .. })
        })
    });
    let request = events
        .iter()
        .find_map(|(_, event)| match event {
            AgentEvent::ExtensionUiRequest {
                id,
                method,
                title,
                options,
                message,
                placeholder,
                ..
            } => Some((
                id.clone(),
                method.clone(),
                title.clone(),
                options.clone(),
                message.clone(),
                placeholder.clone(),
            )),
            _ => None,
        })
        .expect("typed request");
    assert_eq!(request.0, "ui-1");
    assert_eq!(request.1, "select");
    assert_eq!(request.2.as_deref(), Some("Which one?"));
    assert_eq!(request.3, Some(vec!["A".to_string(), "B".to_string()]));
    assert_eq!(request.4, None);
    assert_eq!(request.5, None);

    // The answer reaches the child as one exact line, not as a request.
    manager
        .answer_ui_request("s1", "ui-1", &UiAnswer::Value { value: "A".into() })
        .expect("answer");
    let answers = recorded_answers(&scratch, "fake-pi.sh");
    assert_eq!(
        answers,
        vec![r#"{"type":"extension_ui_response","id":"ui-1","value":"A"}"#.to_string()]
    );

    // A session with no child cannot be answered: it is an error, never silence.
    assert!(matches!(
        manager.answer_ui_request("ghost", "ui-1", &UiAnswer::Cancelled { cancelled: true }),
        Err(ProcessError::NotRunning(_))
    ));
    manager.stop_all();
}

#[cfg(unix)]
#[test]
fn only_the_current_child_can_request_approval_for_its_session() {
    let scratch = Scratch::new("chat-origin");
    let tag = scratch.path("launch-tag");
    let body = FAKE_PI.replace(
        "printf 'attempt",
        &format!(
            "printf '%s' \"$NABLA_SESSION_ID\" > '{}'\nprintf 'attempt",
            tag.display()
        ),
    );
    let script = write_script(
        &scratch,
        "owner.sh",
        &scratch.path("attempts"),
        &scratch.path("marker"),
        &body,
    );
    let manager =
        ProcessManager::with_timeouts(Arc::new(Collected::default()).sink(), test_timeouts());
    let launch = || {
        let report = manager
            .spawn(
                "17",
                script.to_str().unwrap(),
                &scratch.path("17.jsonl"),
                SessionModel {
                    provider: TEST_PROVIDER,
                    model: TEST_MODEL,
                    thinking: None,
                },
                &scratch.dir,
            )
            .unwrap();
        assert_eq!(report.outcome, StartupOutcome::Ready);
        std::fs::read_to_string(&tag).unwrap()
    };
    let first = launch();
    assert!(manager.owns_approval("17", &first));
    assert!(!manager.owns_approval("17", "17"));
    assert!(!manager.owns_approval("18", &first));
    manager.stop_and_wait("17").unwrap();
    assert!(!manager.owns_approval("17", &first));
    let second = launch();
    assert!(manager.owns_approval("17", &second));
    assert!(!manager.owns_approval("17", &first));
    manager.stop_all();
}

#[cfg(unix)]
#[test]
fn spawn_reaches_ready_then_forwards_streamed_events() {
    let scratch = Scratch::new("ready");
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
    assert_eq!(report.status, RuntimeStatus::Ready);
    assert!(report.pid.unwrap_or(0) > 0);
    assert_eq!(
        attempts_count(&attempts),
        1,
        "identical process must not respawn"
    );

    // Readiness is a state transition the webview can observe (S4).
    collected.wait_for("ready status", |events| {
        statuses(events).contains(&RuntimeStatus::Ready)
    });
    assert_eq!(
        manager.status("s1").map(|s| s.status),
        Some(RuntimeStatus::Ready)
    );

    // S6: pi's streamed assistant text is decoded and forwarded per session.
    let response = manager
        .send("s1", "prompt", {
            let mut map = Map::new();
            map.insert("message".to_string(), json!("hi"));
            map
        })
        .expect("prompt response");
    assert_eq!(
        response.id.as_deref(),
        Some("1"),
        "response must echo our request id"
    );
    assert_eq!(response.command.as_deref(), Some("prompt"));
    assert!(response.success);
    assert_eq!(
        manager.status("s1").map(|s| s.status),
        Some(RuntimeStatus::Running)
    );

    let events = collected.wait_for("streamed deltas", |events| {
        message_updates(events).len() >= 2
    });
    assert_eq!(
        message_updates(&events),
        vec![
            (Some("s1".to_string()), Some("Hel".to_string())),
            (Some("s1".to_string()), Some("lo".to_string())),
        ],
        "deltas arrive in order and are stamped with their session"
    );
    let ordering = statuses(&events);
    assert_eq!(
        ordering.first(),
        Some(&RuntimeStatus::Spawning),
        "spawn announces Spawning before Ready: {ordering:?}"
    );
    assert!(ordering.contains(&RuntimeStatus::Running), "{ordering:?}");
    assert!(
        events
            .iter()
            .any(|(key, event)| key == "s1" && matches!(event, AgentEvent::AgentStart)),
        "agent_start forwarded"
    );

    // S4: a graceful stop terminates the child and reports Stopped.
    manager.stop_and_wait("s1").expect("stop");
    assert!(
        !manager.contains("s1"),
        "a stopped session must not stay registered"
    );
    assert_eq!(manager.status("s1"), None);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !marker.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    let log = std::fs::read_to_string(&marker).unwrap_or_default();
    assert!(
        log.contains("exited"),
        "fake pi never reached its exit path: {log:?}"
    );
    let events = collected.wait_for("stopped status", |events| {
        statuses(events).contains(&RuntimeStatus::Stopped)
    });
    assert!(
        events.iter().any(|(key, event)| key == "s1"
            && matches!(event, AgentEvent::ProcessExit { code: Some(0), .. })),
        "synthetic process_exit with a clean code: {events:#?}"
    );
}

#[cfg(unix)]
#[test]
fn compaction_extends_only_the_pending_prompt_without_resending() {
    let scratch = Scratch::new("compaction");
    let calls = scratch.path("calls");
    let script = write_script(
        &scratch,
        "fake-pi.sh",
        &calls,
        &scratch.path("marker"),
        r#"#!/bin/sh
printf '%s\n' '{"type":"response","id":"__startup_probe__","success":true}'
while IFS= read -r line; do
  case "$line" in
    *'"type":"prompt"'*)
      printf 'prompt\n' >> '@ATTEMPTS@'
      printf '%s\n' '{"type":"compaction_start","reason":"threshold"}'
      sleep 0.4
      printf '%s\n' '{"type":"compaction_end","aborted":false}'
      printf '%s\n' '{"type":"response","id":"1","command":"prompt","success":true}' ;;
    *'"id":"2"'*) printf '%s\n' '{"type":"compaction_start"}' ;;
  esac
done
"#,
    );
    let collected = Arc::new(Collected::default());
    let mut timeouts = test_timeouts();
    timeouts.response = Duration::from_millis(150);
    let manager = ProcessManager::with_timeouts(collected.sink(), timeouts);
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
    let reply = manager.send("s1", "prompt", Map::new()).expect("prompt");
    assert!(reply.success);
    assert_eq!(std::fs::read_to_string(calls).unwrap(), "prompt\n");
    let started = Instant::now();
    assert!(matches!(
        manager.send("s1", "get_state", Map::new()),
        Err(ProcessError::ResponseTimeout(_))
    ));
    assert!(started.elapsed() < Duration::from_secs(2));
    manager.stop_and_wait("s1").expect("stop");
}
