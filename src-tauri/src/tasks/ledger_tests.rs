use std::fs;
use std::path::{Path, PathBuf};

use crate::tasks::ledger::Ledger;
use crate::tasks::model::{Definition, Draft, MAX_TIMEOUT_MINUTES, Mode, Status};

struct TempProfile {
    root: PathBuf,
    config: PathBuf,
    data: PathBuf,
}

impl TempProfile {
    fn new(tag: &str) -> Self {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).expect("entropy");
        let suffix: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let root = std::env::temp_dir().join(format!(
            "nabla_tasks_test_{}_{tag}_{suffix}",
            std::process::id()
        ));
        let config = root.join("config");
        let data = root.join("data");
        fs::create_dir_all(&config).expect("create config dir");
        fs::create_dir_all(&data).expect("create data dir");
        Self { root, config, data }
    }

    fn config_file(&self) -> PathBuf {
        self.config.join("tasks.json")
    }

    fn journal_file(&self) -> PathBuf {
        self.data.join("tasks-journal.jsonl")
    }
}

impl Drop for TempProfile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn sample_draft() -> Draft {
    Draft {
        name: "Weekly report".to_string(),
        instructions: "Summarize weekly metrics into the report.".to_string(),
        provider: "nan".to_string(),
        model: "deepseek-v4-flash".to_string(),
        effort: Some("medium".to_string()),
        mode: Mode::Assisted,
        schedule: None,
        automatic: false,
        timeout_minutes: 30,
        wait_timeout_minutes: 1440,
        required_file: Some("reports/weekly.md".to_string()),
        automation: None,
        access: None,
    }
}

fn abs_workspace(name: &str) -> String {
    std::env::temp_dir()
        .join(format!("nabla_ws_{name}"))
        .to_string_lossy()
        .into_owned()
}

#[test]
fn model_camel_case_serialization_and_terminal_states() {
    assert!(!Status::Queued.terminal());
    assert!(!Status::Running.terminal());
    assert!(!Status::WaitingForUser.terminal());
    assert!(Status::Completed.terminal());
    assert!(Status::Failed.terminal());
    assert!(Status::Blocked.terminal());
    assert!(Status::Cancelled.terminal());
    assert!(Status::Interrupted.terminal());

    assert_eq!(
        serde_json::to_value(Status::WaitingForUser).unwrap(),
        serde_json::json!("waitingForUser")
    );
    assert_eq!(
        serde_json::to_value(Mode::Autonomous).unwrap(),
        serde_json::json!("autonomous")
    );

    let profile = TempProfile::new("serde");
    let ws = abs_workspace("serde");
    let mut ledger = Ledger::open(&profile.config, &profile.data).unwrap();
    let def = ledger
        .save(1, &ws, None, None, sample_draft())
        .expect("save");
    let (run, created) = ledger
        .begin(
            &def,
            "550e8400-e29b-41d4-a716-446655440000",
            Some(1700),
            1700,
        )
        .expect("begin");
    assert!(created);

    let val = serde_json::to_value(&run).unwrap();
    assert_eq!(val["requestId"], "550e8400-e29b-41d4-a716-446655440000");
    assert_eq!(val["startedAt"], 1700);
    assert_eq!(val["dueAt"], 1700);
    assert_eq!(val["task"]["workspaceId"], 1);
    assert_eq!(val["task"]["draft"]["timeoutMinutes"], 30);
    assert_eq!(val["task"]["draft"]["waitTimeoutMinutes"], 1440);
    let mut legacy = val["task"]["draft"].clone();
    legacy.as_object_mut().unwrap().remove("waitTimeoutMinutes");
    assert_eq!(serde_json::from_value::<Draft>(legacy).unwrap().wait_timeout_minutes, 1440);
    assert_eq!(val["task"]["draft"]["requiredFile"], "reports/weekly.md");
    assert_eq!(
        run.session_rel_path(),
        format!("sessions/task-{}.jsonl", run.id)
    );
    assert_eq!(
        run.session_path(Path::new("/data")),
        Path::new("/data")
            .join("sessions")
            .join(format!("task-{}.jsonl", run.id))
    );
}

#[test]
fn open_empty_does_not_create_files_and_save_persists_explicitly() {
    let profile = TempProfile::new("empty_open");
    let ws = abs_workspace("alpha");
    let mut ledger = Ledger::open(&profile.config, &profile.data).unwrap();
    assert!(ledger.definitions().is_empty());
    assert!(ledger.runs().is_empty());
    assert!(!profile.config_file().exists());
    assert!(!profile.journal_file().exists());
    assert!(ledger.verify().is_ok());

    let def = ledger
        .save(7, &ws, None, None, sample_draft())
        .expect("save");
    assert_eq!(def.revision, 1);
    assert!(!def.paused);
    assert!(profile.config_file().exists());
    assert!(!profile.journal_file().exists());

    let reopened = Ledger::open(&profile.config, &profile.data).unwrap();
    assert_eq!(reopened.definitions(), &[def]);
    assert!(reopened.runs().is_empty());
}

#[test]
fn save_pause_delete_enforce_workspace_and_revision_isolation() {
    let profile = TempProfile::new("crud");
    let ws_a = abs_workspace("a");
    let ws_b = abs_workspace("b");
    let mut ledger = Ledger::open(&profile.config, &profile.data).unwrap();

    // Creating with an explicit revision must fail.
    assert!(
        ledger
            .save(1, &ws_a, None, Some(1), sample_draft())
            .is_err()
    );
    let created = ledger
        .save(1, &ws_a, None, None, sample_draft())
        .expect("create");

    // Updating without revision, with stale revision, or from another workspace fails.
    assert!(
        ledger
            .save(1, &ws_a, Some(&created.id), None, sample_draft())
            .is_err()
    );
    assert!(
        ledger
            .save(1, &ws_a, Some(&created.id), Some(2), sample_draft())
            .is_err()
    );
    assert!(
        ledger
            .save(2, &ws_a, Some(&created.id), Some(1), sample_draft())
            .is_err()
    );
    assert!(
        ledger
            .save(1, &ws_b, Some(&created.id), Some(1), sample_draft())
            .is_err()
    );

    let mut updated_draft = sample_draft();
    updated_draft.name = "Updated report".to_string();
    let updated = ledger
        .save(1, &ws_a, Some(&created.id), Some(1), updated_draft)
        .expect("update");
    assert_eq!(updated.revision, 2);
    assert_eq!(updated.draft.name, "Updated report");

    // Pause checks workspace and revision.
    assert!(ledger.pause(2, &updated.id, 2, true).is_err());
    assert!(ledger.pause(1, &updated.id, 1, true).is_err());
    ledger.pause(1, &updated.id, 2, true).expect("pause");
    assert!(ledger.definitions()[0].paused);
    assert_eq!(ledger.definitions()[0].revision, 3);
    // Idempotent no-op when already paused at current revision.
    ledger.pause(1, &updated.id, 3, true).expect("noop pause");
    assert_eq!(ledger.definitions()[0].revision, 3);

    // Resume, run once, then delete and confirm run history survives.
    ledger.pause(1, &updated.id, 3, false).expect("resume");
    let active = ledger.definitions()[0].clone();
    assert_eq!(active.revision, 4);
    let (run, created_flag) = ledger
        .begin(&active, "req-keep-history", None, 100)
        .unwrap();
    assert!(created_flag);

    assert!(ledger.delete(2, &active.id, 4).is_err());
    assert!(ledger.delete(1, &active.id, 3).is_err());
    ledger.delete(1, &active.id, 4).expect("delete");
    assert!(ledger.definitions().is_empty());
    assert_eq!(ledger.runs().len(), 1);
    assert_eq!(ledger.runs()[0].id, run.id);
    assert!(
        ledger
            .begin(&active, "req-after-delete", None, 101)
            .is_err()
    );
}

#[test]
fn validation_rejects_unsafe_paths_blank_fields_bad_timeouts_and_acp_providers() {
    let profile = TempProfile::new("validation");
    let ws = abs_workspace("valid");
    let mut ledger = Ledger::open(&profile.config, &profile.data).unwrap();

    // Unsafe workspace paths & invalid workspace IDs.
    assert!(ledger.save(0, &ws, None, None, sample_draft()).is_err());
    assert!(
        ledger
            .save(1, "relative/path", None, None, sample_draft())
            .is_err()
    );
    assert!(
        ledger
            .save(1, &format!("{ws}/../escape"), None, None, sample_draft())
            .is_err()
    );
    assert!(ledger.save(1, "   ", None, None, sample_draft()).is_err());

    // Blank fields.
    let mut bad = sample_draft();
    bad.name = "   ".to_string();
    assert!(ledger.save(1, &ws, None, None, bad).is_err());

    let mut bad = sample_draft();
    bad.instructions = "\n  \t ".to_string();
    assert!(ledger.save(1, &ws, None, None, bad).is_err());

    let mut bad = sample_draft();
    bad.model = "".to_string();
    assert!(ledger.save(1, &ws, None, None, bad).is_err());

    let mut bad = sample_draft();
    bad.effort = Some("  ".to_string());
    assert!(ledger.save(1, &ws, None, None, bad).is_err());

    // Missing or ACP providers.
    for provider in ["", "  ", "acp", "acp:antigravity", "ACP:claude", "foo/bar"] {
        let mut bad = sample_draft();
        bad.provider = provider.to_string();
        assert!(
            ledger.save(1, &ws, None, None, bad).is_err(),
            "provider `{provider}` should be rejected"
        );
    }

    // Invalid timeouts.
    for timeout in [0, MAX_TIMEOUT_MINUTES + 1, u32::MAX] {
        let mut bad = sample_draft();
        bad.timeout_minutes = timeout;
        assert!(
            ledger.save(1, &ws, None, None, bad).is_err(),
            "timeout {timeout} should be rejected"
        );
    }

    // Unsafe required_file paths.
    for req_file in [
        "",
        "   ",
        "/etc/passwd",
        "../secret.txt",
        "a/../../b",
        r"..\secret.txt",
        "C:\\Windows\\win.ini",
        ".",
        "a//b",
    ] {
        let mut bad = sample_draft();
        bad.required_file = Some(req_file.to_string());
        assert!(
            ledger.save(1, &ws, None, None, bad).is_err(),
            "requiredFile `{req_file}` should be rejected"
        );
    }

    assert!(ledger.definitions().is_empty());
    assert!(!profile.config_file().exists());
}

#[test]
fn begin_deduplicates_and_enforces_single_live_run_and_approved_revision() {
    let profile = TempProfile::new("begin_dedup");
    let ws = abs_workspace("run");
    let mut ledger = Ledger::open(&profile.config, &profile.data).unwrap();
    let def1 = ledger.save(1, &ws, None, None, sample_draft()).unwrap();
    let def2 = ledger.save(1, &ws, None, None, sample_draft()).unwrap();

    // Unsafe request IDs rejected; UUIDs and safe ordinary tokens accepted.
    for bad_req in ["", "  ", "../bad", "a/b", "req with space", "bad\nid"] {
        assert!(
            ledger.begin(&def1, bad_req, None, 1000).is_err(),
            "requestId `{bad_req}` should be rejected"
        );
    }

    let uuid = "550e8400-e29b-41d4-a716-446655440000";
    let (run1, created) = ledger.begin(&def1, uuid, Some(1000), 1000).unwrap();
    assert!(created);
    assert_eq!(run1.status, Status::Queued);

    // Same requestId deduplicates even while live.
    let (dup_req, created) = ledger.begin(&def1, uuid, Some(1000), 1001).unwrap();
    assert!(!created);
    assert_eq!(dup_req, run1);

    // Same due_at with a different requestId also deduplicates.
    let (dup_due, created) = ledger
        .begin(&def1, "sched:2026-01-01.retry", Some(1000), 1002)
        .unwrap();
    assert!(!created);
    assert_eq!(dup_due, run1);

    // Reusing the same requestId on another task is rejected.
    assert!(ledger.begin(&def2, uuid, Some(1000), 1003).is_err());

    // A second distinct request while run1 is live is rejected.
    assert!(ledger.begin(&def1, "manual-2", None, 1004).is_err());

    // Tampered draft on caller's Definition is rejected even with matching revision.
    let mut tampered: Definition = def2.clone();
    tampered.draft.instructions = "Do something unapproved".to_string();
    assert!(
        ledger
            .begin(&tampered, "manual-tampered", None, 1005)
            .is_err()
    );

    // Complete run1, then edit def1 and verify stale revision is rejected.
    ledger
        .transition(&run1.id, Status::Running, None, 1010)
        .unwrap();
    ledger
        .transition(
            &run1.id,
            Status::WaitingForUser,
            Some("Need input".into()),
            1020,
        )
        .unwrap();
    ledger
        .transition(&run1.id, Status::Running, None, 1030)
        .unwrap();
    ledger
        .transition(&run1.id, Status::Completed, Some("Done".into()), 1040)
        .unwrap();

    let mut d2 = sample_draft();
    d2.instructions = "Revised instructions".to_string();
    let def1_v2 = ledger
        .save(1, &ws, Some(&def1.id), Some(1), d2)
        .expect("edit");
    assert!(ledger.begin(&def1, "stale-rev-req", None, 1050).is_err());

    let (run2, created) = ledger.begin(&def1_v2, "fresh-rev-req", None, 1060).unwrap();
    assert!(created);
    assert_ne!(run2.id, run1.id);
    assert_eq!(run2.task.revision, 2);

    // Paused task rejects new runs.
    ledger
        .transition(&run2.id, Status::Cancelled, Some("stop".into()), 1065)
        .unwrap();
    ledger.pause(1, &def1_v2.id, 2, true).unwrap();
    let paused_def = ledger.definitions()[0].clone();
    assert!(
        ledger
            .begin(&paused_def, "while-paused", None, 1070)
            .is_err()
    );
}

#[test]
fn transition_validation_and_bind_rebind_after_rebuild() {
    let profile = TempProfile::new("lifecycle_bind");
    let ws = abs_workspace("bind");
    let mut ledger = Ledger::open(&profile.config, &profile.data).unwrap();
    let def = ledger.save(1, &ws, None, None, sample_draft()).unwrap();

    let (run1, _) = ledger.begin(&def, "req-1", None, 500).unwrap();
    // Invalid transitions from Queued.
    assert!(
        ledger
            .transition(&run1.id, Status::Completed, None, 501)
            .is_err()
    );
    assert!(
        ledger
            .transition(&run1.id, Status::WaitingForUser, None, 501)
            .is_err()
    );
    assert!(
        ledger
            .transition(&run1.id, Status::Running, None, 499)
            .is_err()
    );

    // Bind rejects invalid session IDs and unknown runs.
    assert!(ledger.bind(&run1.id, 0).is_err());
    assert!(ledger.bind("nonexistent", 10).is_err());
    ledger.bind(&run1.id, 10).unwrap();
    assert_eq!(ledger.runs()[0].session_id, Some(10));

    ledger
        .transition(&run1.id, Status::Running, None, 510)
        .unwrap();
    assert!(
        ledger
            .transition(&run1.id, Status::Queued, None, 511)
            .is_err()
    );
    ledger
        .transition(&run1.id, Status::Completed, None, 520)
        .unwrap();
    assert_eq!(ledger.runs()[0].ended_at, Some(520));

    // Terminal run is immutable to transitions.
    assert!(
        ledger
            .transition(&run1.id, Status::Failed, Some("late".into()), 530)
            .is_err()
    );
    assert!(
        ledger
            .transition(&run1.id, Status::Running, None, 530)
            .is_err()
    );

    // Rebinding after SQLite index rebuild works even on finalized runs.
    let (run2, _) = ledger.begin(&def, "req-2", None, 600).unwrap();
    ledger.bind(&run2.id, 20).unwrap();
    ledger
        .transition(&run2.id, Status::Failed, Some("boom".into()), 605)
        .unwrap();

    // Simulated rebuild swaps session IDs in reverse order.
    ledger.bind(&run2.id, 10).unwrap();
    ledger.bind(&run1.id, 20).unwrap();

    let reopened = Ledger::open(&profile.config, &profile.data).unwrap();
    assert_eq!(reopened.runs()[0].session_id, Some(20));
    assert_eq!(reopened.runs()[1].session_id, Some(10));
}

#[test]
fn crash_recovery_marks_nonterminal_runs_interrupted_without_replay() {
    let profile = TempProfile::new("crash_recovery");
    let ws = abs_workspace("crash");
    let mut ledger = Ledger::open(&profile.config, &profile.data).unwrap();
    let d1 = ledger.save(1, &ws, None, None, sample_draft()).unwrap();
    let d2 = ledger.save(1, &ws, None, None, sample_draft()).unwrap();
    let d3 = ledger.save(1, &ws, None, None, sample_draft()).unwrap();

    let (r_queued, _) = ledger.begin(&d1, "req-q", None, 100).unwrap();
    let (r_running, _) = ledger.begin(&d2, "req-r", None, 100).unwrap();
    ledger
        .transition(&r_running.id, Status::Running, None, 105)
        .unwrap();
    let (r_done, _) = ledger.begin(&d3, "req-d", None, 100).unwrap();
    ledger
        .transition(&r_done.id, Status::Running, None, 101)
        .unwrap();
    ledger
        .transition(&r_done.id, Status::Completed, None, 102)
        .unwrap();

    let config_before = fs::read(profile.config_file()).unwrap();
    drop(ledger);

    // Reopen simulates crash recovery.
    let mut recovered = Ledger::open(&profile.config, &profile.data).unwrap();
    assert_eq!(fs::read(profile.config_file()).unwrap(), config_before);
    assert_eq!(recovered.runs().len(), 3);

    let q = recovered
        .runs()
        .iter()
        .find(|r| r.id == r_queued.id)
        .unwrap();
    assert_eq!(q.status, Status::Interrupted);
    assert!(q.ended_at.is_some());
    assert!(q.reason.is_some());

    let r = recovered
        .runs()
        .iter()
        .find(|r| r.id == r_running.id)
        .unwrap();
    assert_eq!(r.status, Status::Interrupted);
    assert!(r.ended_at.is_some());

    let d = recovered.runs().iter().find(|r| r.id == r_done.id).unwrap();
    assert_eq!(d.status, Status::Completed);
    assert_eq!(d.ended_at, Some(102));

    // After recovery, a fresh run for d1 can now be started.
    let (r_new, created) = recovered.begin(&d1, "req-after-crash", None, 200).unwrap();
    assert!(created);
    assert_ne!(r_new.id, r_queued.id);
}

#[test]
fn verify_and_mutations_fail_closed_on_external_changes_and_corruption() {
    let profile = TempProfile::new("tamper");
    let ws = abs_workspace("tamper");
    let mut ledger = Ledger::open(&profile.config, &profile.data).unwrap();
    let def = ledger.save(1, &ws, None, None, sample_draft()).unwrap();
    let (run, _) = ledger.begin(&def, "req-1", None, 100).unwrap();
    assert!(ledger.verify().is_ok());

    // External modification to tasks.json causes verify and mutations to fail closed.
    let original_cfg = fs::read(profile.config_file()).unwrap();
    let mut tampered_cfg = String::from_utf8(original_cfg.clone()).unwrap();
    tampered_cfg.push('\n');
    fs::write(profile.config_file(), &tampered_cfg).unwrap();

    assert!(ledger.verify().is_err());
    assert!(ledger.pause(1, &def.id, 1, true).is_err());
    assert!(ledger.begin(&def, "req-2", None, 101).is_err());
    assert!(
        ledger
            .transition(&run.id, Status::Running, None, 101)
            .is_err()
    );
    // Cleanup of an existing claim must still be durable while admission is disabled.
    ledger
        .transition(&run.id, Status::Interrupted, None, 102)
        .unwrap();
    assert_eq!(ledger.runs()[0].status, Status::Interrupted);
    assert!(!ledger.definitions()[0].paused);

    // Restore config and corrupt the journal externally.
    fs::write(profile.config_file(), &original_cfg).unwrap();
    assert!(ledger.verify().is_ok());
    fs::write(profile.journal_file(), "not valid json\n").unwrap();
    assert!(ledger.verify().is_err());
    assert!(ledger.bind(&run.id, 99).is_err());
    assert!(Ledger::open(&profile.config, &profile.data).is_err());

    // Corrupt config fails open closed.
    fs::remove_file(profile.journal_file()).unwrap();
    fs::write(profile.config_file(), r#"{"version":99,"definitions":[]}"#).unwrap();
    assert!(Ledger::open(&profile.config, &profile.data).is_err());
    fs::write(profile.config_file(), "{broken json").unwrap();
    assert!(Ledger::open(&profile.config, &profile.data).is_err());
}

#[cfg(unix)]
#[test]
fn memory_rolls_back_when_disk_commit_fails() {
    use std::os::unix::fs::PermissionsExt;

    let profile = TempProfile::new("rollback");
    let ws = abs_workspace("rollback");
    let mut ledger = Ledger::open(&profile.config, &profile.data).unwrap();

    fs::set_permissions(&profile.config, fs::Permissions::from_mode(0o555)).unwrap();
    let writable_anyway = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(profile.config.join(".probe"))
        .is_ok();
    if writable_anyway {
        let _ = fs::remove_file(profile.config.join(".probe"));
        fs::set_permissions(&profile.config, fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }

    assert!(ledger.save(1, &ws, None, None, sample_draft()).is_err());
    assert!(ledger.definitions().is_empty());
    assert!(ledger.verify().is_ok());

    fs::set_permissions(&profile.config, fs::Permissions::from_mode(0o755)).unwrap();
    let saved = ledger.save(1, &ws, None, None, sample_draft()).unwrap();
    assert_eq!(ledger.definitions().len(), 1);
    assert_eq!(ledger.definitions()[0].id, saved.id);
}

#[test]
fn separate_profiles_remain_isolated() {
    let profile_a = TempProfile::new("iso_a");
    let profile_b = TempProfile::new("iso_b");
    let ws = abs_workspace("shared_ws");

    let mut ledger_a = Ledger::open(&profile_a.config, &profile_a.data).unwrap();
    let mut ledger_b = Ledger::open(&profile_b.config, &profile_b.data).unwrap();

    let def_a = ledger_a.save(1, &ws, None, None, sample_draft()).unwrap();
    let _ = ledger_a.begin(&def_a, "req-profile-a", None, 100).unwrap();

    assert!(ledger_b.verify().is_ok());
    assert!(ledger_b.definitions().is_empty());
    assert!(ledger_b.runs().is_empty());
    assert!(ledger_b.begin(&def_a, "req-profile-a", None, 101).is_err());
}
