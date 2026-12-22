//! Cross-phase checks use the same local fake child as the manual-run tests.
use super::*;
use crate::tasks::schedule::{Frequency, Missed, Schedule};

fn automatic() -> Draft {
    Draft {
        name: "Weekly report".into(),
        instructions: "Prepare the report".into(),
        provider: "test-provider".into(),
        model: "test-model".into(),
        effort: None,
        mode: Mode::Autonomous,
        automatic: true,
        timeout_minutes: 5,
        wait_timeout_minutes: 1440,
        required_file: None,
        automation: None,
        access: None,
        schedule: Some(Schedule {
            kind: Frequency::Interval,
            zone: "UTC".into(),
            every: 60,
            start: "2026-01-01T00:00".into(),
            missed: Missed::Latest,
        }),
    }
}

#[test]
fn automatic_review_is_idempotent_and_tampering_does_not_survive_restart_as_authority() {
    let h = Harness::new("review");
    let first = h.host.save(h.ws.id, None, None, automatic()).unwrap();
    let again = h.host.save(h.ws.id, None, None, automatic()).unwrap();
    assert_eq!(again.id, first.id);
    let config = h.root.join("config/tasks.json");
    let original = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        original.replace("Prepare the report", "Different instructions"),
    )
    .unwrap();
    assert!(
        h.host
            .start(h.ws.id, &first.id, first.revision, "stale", None, true)
            .is_err()
    );
    let restarted = Host::open(
        h.root.join("config"),
        h.root.join("data"),
        h.store.clone(),
        h.runtime.clone(),
        Arc::new(|_| {}),
    )
    .unwrap();
    assert!(
        restarted
            .start(h.ws.id, &first.id, first.revision, "modified", None, true)
            .is_err()
    );
    assert_eq!(h.counts(), (0, 0, 0));
}

#[test]
fn scheduled_claim_honors_pause_and_repeated_ticks_do_not_resend() {
    let h = Harness::new("scheduled");
    let def = h.host.save(h.ws.id, None, None, automatic()).unwrap();
    let next = def
        .draft
        .schedule
        .as_ref()
        .unwrap()
        .next(jiff::Timestamp::now().as_second(), 1)
        .unwrap()[0];
    h.host.suspend(true).unwrap();
    h.host
        .lock()
        .unwrap()
        .queue
        .refresh(std::slice::from_ref(&def), next, false)
        .unwrap();
    h.host.tick().unwrap();
    assert_eq!(h.counts(), (0, 0, 0));
    h.host.suspend(false).unwrap();
    h.host.tick().unwrap();
    let run = h.host.lock().unwrap().ledger.runs()[0].clone();
    assert_eq!(h.wait_terminal(&run.id).status, Status::Completed);
    h.host.tick().unwrap();
    assert_eq!(h.counts(), (1, 1, 0));
    assert_eq!(h.host.lock().unwrap().queue.due(&def.id), None);
}

#[test]
fn a_wait_survives_ui_reattachment_but_not_expiry_or_a_late_answer() {
    let h = Harness::new("expiry");
    let (_, run, sid) = h.start_task("Ask", "ASK_QUESTION", Mode::Assisted, "expire");
    wait_until("pending question", || {
        let pending = h.host.attention().unwrap();
        pending
            .iter()
            .any(|(r, qs)| r.id == run.id && qs.len() == 1)
            .then_some(())
    });
    let mut clock = crate::tasks::clock::RunClock::new(Instant::now());
    clock.wait(
        Instant::now(),
        jiff::Timestamp::now().as_second() - 90000,
        1440,
    );
    h.host.lock().unwrap().live.get_mut(&sid).unwrap().clock = clock;
    // Reject even if the answer arrives before the scheduler's next sweep.
    assert!(
        h.host
            .answer(sid, "q-1", &UiAnswer::Value { value: "A".into() })
            .is_err()
    );
    h.host.expire_runs().unwrap();
    assert_eq!(h.wait_terminal(&run.id).status, Status::Blocked);
    assert!(
        h.host
            .answer(sid, "q-1", &UiAnswer::Value { value: "A".into() })
            .is_err()
    );
    h.assert_cleaned_up(sid);
}

#[test]
fn cancellation_during_start_cannot_leave_a_child_or_overwrite_the_outcome() {
    let h = Harness::new("cancel");
    let (_, run, sid) = h.start_task("Cancel", "ASK_QUESTION", Mode::Assisted, "cancel");
    h.host.end(h.ws.id, &run.id, true).unwrap();
    assert_eq!(h.wait_terminal(&run.id).status, Status::Cancelled);
    h.assert_cleaned_up(sid);
}

#[test]
fn workspace_removal_cannot_drop_a_live_session_or_rearm_a_schedule() {
    let h = Harness::new("forget");
    let (def, run, _) = h.start_task("Ask", "ASK_QUESTION", Mode::Assisted, "pending");
    assert!(h.host.remove_workspace(h.ws.id).is_err());
    h.host.end(h.ws.id, &run.id, true).unwrap();
    assert!(h.host.remove_workspace(h.ws.id).is_err());
    h.host.change(h.ws.id, &def.id, def.revision, None).unwrap();
    assert!(h.host.remove_workspace(h.ws.id).unwrap());
    h.host.tick().unwrap();
    assert!(h.host.workspace(h.ws.id).is_err());
}

#[test]
fn completed_history_recovers_from_a_missing_index_row_after_definition_deletion() {
    let h = Harness::new("rebuild");
    let (def, run, sid) = h.start_task("Weekly", "Write a report", Mode::Autonomous, "first");
    let done = h.wait_terminal(&run.id);
    h.host.change(h.ws.id, &def.id, def.revision, None).unwrap();
    assert!(h.store.delete_session(sid).unwrap());
    let restarted = Host::open(
        h.root.join("config"),
        h.root.join("data"),
        h.store.clone(),
        h.runtime.clone(),
        Arc::new(|_| {}),
    )
    .unwrap();
    let restored = restarted.run(h.ws.id, &run.id).unwrap();
    assert_eq!(restored.status, Status::Completed);
    let row = h
        .store
        .session_by_id(restored.session_id.unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(
        Path::new(&row.pi_session_path),
        done.session_path(&h.root.join("data"))
    );
    assert_eq!(h.counts(), (1, 1, 0));
}

#[test]
fn chain_waits_for_capacity_and_runs_once_without_replaying_the_parent() {
    let h = Harness::new("capacity");
    let mut parent = automatic();
    parent.automatic = false;
    parent.schedule = None;
    let parent = h.host.save(h.ws.id, None, None, parent).unwrap();
    let mut child = automatic();
    child.schedule = None;
    child.automation = Some(crate::tasks::automation::Automation {
        after_task_id: Some(parent.id.clone()),
        ..Default::default()
    });
    let child = h.host.save(h.ws.id, None, None, child).unwrap();
    h.host.tick().unwrap();
    let first = h
        .host
        .start(h.ws.id, &parent.id, parent.revision, "parent", None, false)
        .unwrap();
    assert_eq!(h.wait_terminal(&first.id).status, Status::Completed);
    let (_, a, _) = h.start_task("A", "ASK_QUESTION", Mode::Assisted, "wait-a");
    let (_, b, _) = h.start_task("B", "ASK_QUESTION", Mode::Assisted, "wait-b");
    h.host.tick().unwrap();
    assert_eq!(h.host.lock().unwrap().ledger.runs().len(), 3);
    h.host.end(h.ws.id, &a.id, true).unwrap();
    h.host.tick().unwrap();
    let last = h.host.lock().unwrap().ledger.runs().last().unwrap().clone();
    assert_eq!(last.task.id, child.id);
    assert_eq!(h.wait_terminal(&last.id).status, Status::Completed);
    h.host.end(h.ws.id, &b.id, true).unwrap();
    h.host.tick().unwrap();
    assert_eq!(h.host.lock().unwrap().ledger.runs().len(), 4);
}

#[test]
fn missing_artifact_is_not_success() {
    let h = Harness::new("artifact");
    let mut draft = automatic();
    draft.required_file = Some("missing.md".into());
    let def = h.host.save(h.ws.id, None, None, draft).unwrap();
    let run = h
        .host
        .start(h.ws.id, &def.id, def.revision, "missing", None, false)
        .unwrap();
    assert_eq!(h.wait_terminal(&run.id).status, Status::Failed);
}
