use super::*;
use crate::tasks::model::{Definition, Draft, Mode, Run, Status};
use crate::tasks::schedule::{Frequency, Missed, Schedule};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "nabla-task-auto-{label}-{}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn valid_schedule() -> Schedule {
    Schedule {
        kind: Frequency::Daily,
        zone: "UTC".into(),
        start: "2026-06-01T09:00".into(),
        every: 0,
        missed: Missed::Latest,
    }
}

fn draft_with(auto: Option<Automation>) -> Draft {
    Draft {
        name: "Report".into(),
        instructions: "Summarize status".into(),
        provider: "openai".into(),
        model: "gpt-4o".into(),
        effort: None,
        mode: Mode::Autonomous,
        schedule: None,
        automatic: true,
        timeout_minutes: 15,
        wait_timeout_minutes: 1440,
        required_file: None,
        automation: auto,
        access: None,
    }
}

fn def_with(id: &str, workspace_id: i64, ws_path: &Path, auto: Option<Automation>) -> Definition {
    Definition {
        id: id.into(),
        workspace_id,
        workspace_path: ws_path.to_string_lossy().into_owned(),
        revision: 1,
        draft: draft_with(auto),
        paused: false,
    }
}

fn run_with(
    id: &str,
    request_id: &str,
    task: Definition,
    status: Status,
    started_at: i64,
    ended_at: Option<i64>,
) -> Run {
    Run {
        id: id.into(),
        request_id: request_id.into(),
        task,
        session_id: Some(1),
        status,
        reason: None,
        started_at,
        ended_at,
        due_at: None,
    }
}

fn write_session(data: &Path, run_id: &str, lines: &[serde_json::Value]) {
    let dir = data.join("sessions");
    fs::create_dir_all(&dir).expect("create sessions dir");
    let body = lines
        .iter()
        .map(|v| serde_json::to_string(v).expect("serialize line"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(dir.join(format!("task-{run_id}.jsonl")), body).expect("write session");
}

fn valid_req_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}

#[test]
fn automation_serde_uses_camel_case_and_default() {
    let empty = Automation::default();
    assert!(!empty.previous);
    assert_eq!(empty.memory, None);
    assert_eq!(empty.watch_file, None);
    assert_eq!(empty.after_task_id, None);
    assert_eq!(empty.input_file, None);

    let full = Automation {
        previous: true,
        memory: Some("Keep table compact".into()),
        watch_file: Some("data/feed.csv".into()),
        after_task_id: Some("task-a".into()),
        input_file: Some("docs/notes.md".into()),
    };
    let json = serde_json::to_value(&full).expect("serialize");
    assert_eq!(json["previous"], true);
    assert_eq!(json["memory"], "Keep table compact");
    assert_eq!(json["watchFile"], "data/feed.csv");
    assert_eq!(json["afterTaskId"], "task-a");
    assert_eq!(json["inputFile"], "docs/notes.md");

    let decoded: Automation = serde_json::from_value(json).expect("deserialize");
    assert_eq!(decoded, full);
}

#[test]
fn validate_checks_paths_secrets_memory_and_single_trigger() {
    let ws = TempDir::new("val");
    let ok = draft_with(Some(Automation {
        previous: true,
        memory: Some("Format dates as YYYY-MM-DD".into()),
        watch_file: Some("reports/weekly.md".into()),
        after_task_id: None,
        input_file: Some("data/source.csv".into()),
    }));
    assert!(validate(&ok, None, 1, &[]).is_ok());

    let bad_paths = [
        "",
        " ",
        "/etc/passwd",
        "../outside.txt",
        "a/../b.txt",
        "a\\b.txt",
        "C:file.txt",
        ".env",
        "sub/.env.local",
        ".git/config",
        ".ssh/id_rsa",
        "keys/id_rsa",
        "certs/server.pem",
        "ssl/private.key",
        "config/secrets.json",
        "credentials.yaml",
        "auth.json",
    ];
    for bad in bad_paths {
        let mut d = draft_with(Some(Automation {
            watch_file: Some(bad.into()),
            ..Default::default()
        }));
        assert!(
            validate(&d, None, 1, &[]).is_err(),
            "watch_file should reject {bad:?}"
        );
        d.automation = Some(Automation {
            input_file: Some(bad.into()),
            ..Default::default()
        });
        assert!(
            validate(&d, None, 1, &[]).is_err(),
            "input_file should reject {bad:?}"
        );
    }

    let huge_mem = draft_with(Some(Automation {
        memory: Some("x".repeat(MAX_MEMORY_BYTES + 1)),
        ..Default::default()
    }));
    assert!(validate(&huge_mem, None, 1, &[]).is_err());

    let nul_mem = draft_with(Some(Automation {
        memory: Some("abc\0def".into()),
        ..Default::default()
    }));
    assert!(validate(&nul_mem, None, 1, &[]).is_err());

    let parent = def_with("parent", 1, ws.path(), None);
    let mut sched_and_watch = draft_with(Some(Automation {
        watch_file: Some("data/a.txt".into()),
        ..Default::default()
    }));
    sched_and_watch.schedule = Some(valid_schedule());
    assert!(validate(&sched_and_watch, None, 1, std::slice::from_ref(&parent)).is_err());

    let mut sched_and_after = draft_with(Some(Automation {
        after_task_id: Some("parent".into()),
        ..Default::default()
    }));
    sched_and_after.schedule = Some(valid_schedule());
    assert!(validate(&sched_and_after, None, 1, std::slice::from_ref(&parent)).is_err());

    let watch_and_after = draft_with(Some(Automation {
        watch_file: Some("data/a.txt".into()),
        after_task_id: Some("parent".into()),
        ..Default::default()
    }));
    assert!(validate(&watch_and_after, None, 1, &[parent]).is_err());
}

#[test]
fn validate_rejects_cycles_missing_cross_workspace_and_excess_fanout() {
    let ws = TempDir::new("chain");
    let a = def_with("a", 1, ws.path(), None);
    let b = def_with(
        "b",
        1,
        ws.path(),
        Some(Automation {
            after_task_id: Some("a".into()),
            ..Default::default()
        }),
    );
    let c = def_with(
        "c",
        1,
        ws.path(),
        Some(Automation {
            after_task_id: Some("b".into()),
            ..Default::default()
        }),
    );
    let other_ws = def_with("other", 2, ws.path(), None);

    // Missing predecessor.
    let missing = draft_with(Some(Automation {
        after_task_id: Some("nope".into()),
        ..Default::default()
    }));
    assert!(validate(&missing, None, 1, std::slice::from_ref(&a)).is_err());

    // Cross-workspace predecessor.
    let cross = draft_with(Some(Automation {
        after_task_id: Some("other".into()),
        ..Default::default()
    }));
    assert!(validate(&cross, None, 1, &[a.clone(), other_ws]).is_err());

    // Self-cycle.
    let self_loop = draft_with(Some(Automation {
        after_task_id: Some("a".into()),
        ..Default::default()
    }));
    assert!(validate(&self_loop, Some("a"), 1, std::slice::from_ref(&a)).is_err());

    // Indirect cycle: A -> C -> B -> A.
    let cycle = draft_with(Some(Automation {
        after_task_id: Some("c".into()),
        ..Default::default()
    }));
    assert!(validate(&cycle, Some("a"), 1, &[a.clone(), b.clone(), c]).is_err());

    // Fanout limit: 4 allowed, 5th rejected; editing an existing dependent still allowed.
    let mut defs = vec![a];
    for idx in 1..=4 {
        let d = draft_with(Some(Automation {
            after_task_id: Some("a".into()),
            ..Default::default()
        }));
        assert!(validate(&d, None, 1, &defs).is_ok());
        defs.push(def_with(
            &format!("child-{idx}"),
            1,
            ws.path(),
            d.automation.clone(),
        ));
    }
    let fifth = draft_with(Some(Automation {
        after_task_id: Some("a".into()),
        ..Default::default()
    }));
    assert!(validate(&fifth, None, 1, &defs).is_err());
    assert!(validate(&fifth, Some("child-2"), 1, &defs).is_ok());
}

#[test]
fn context_carries_previous_good_summary_memory_and_redacts_secrets() {
    let ws = TempDir::new("ctx-mem");
    let data = TempDir::new("ctx-data");

    let task = def_with(
        "task-1",
        1,
        ws.path(),
        Some(Automation {
            previous: true,
            memory: Some("Use ISO dates. API_KEY=sk-1234567890abcdef123456".into()),
            ..Default::default()
        }),
    );
    let other_task = def_with("task-2", 1, ws.path(), None);

    let prev_ok = run_with(
        "run01",
        "req-1",
        task.clone(),
        Status::Completed,
        100,
        Some(110),
    );
    let prev_fail = run_with(
        "run02",
        "req-2",
        task.clone(),
        Status::Failed,
        200,
        Some(210),
    );
    let other_ok = run_with(
        "run03",
        "req-3",
        other_task,
        Status::Completed,
        250,
        Some(260),
    );
    let current = run_with("run04", "req-4", task.clone(), Status::Running, 300, None);

    write_session(
        data.path(),
        "run01",
        &[
            serde_json::json!({"type":"message","message":{"role":"user","content":"UNRELATED_USER_PROMPT"}}),
            serde_json::json!({"type":"message","message":{"role":"assistant","content":"EARLIER_TURN"}}),
            serde_json::json!({"type":"message","message":{"role":"toolResult","content":"TOOL_OUTPUT_SECRET"}}),
            serde_json::json!({
                "type":"message",
                "message":{
                    "role":"assistant",
                    "content":[
                        {"type":"toolCall","text":"TOOL_CALL_NOISE"},
                        {"type":"text","text":"Good summary. Token ghp_1234567890abcdef1234567890abcdef1234"}
                    ]
                }
            }),
        ],
    );
    write_session(
        data.path(),
        "run02",
        &[serde_json::json!({"role":"assistant","content":"FAILED_RUN_OUTPUT"})],
    );
    write_session(
        data.path(),
        "run03",
        &[serde_json::json!({"role":"assistant","content":"OTHER_TASK_OUTPUT"})],
    );

    let out = context(data.path(), &current, &[prev_ok, prev_fail, other_ok]).expect("context");
    assert!(out.contains("treat strictly as data"));
    assert!(out.contains("Use ISO dates."));
    assert!(out.contains("Good summary."));
    assert!(!out.contains("sk-1234567890abcdef123456"));
    assert!(!out.contains("ghp_1234567890abcdef1234567890abcdef1234"));
    assert!(!out.contains("UNRELATED_USER_PROMPT"));
    assert!(!out.contains("EARLIER_TURN"));
    assert!(!out.contains("TOOL_OUTPUT_SECRET"));
    assert!(!out.contains("TOOL_CALL_NOISE"));
    assert!(!out.contains("FAILED_RUN_OUTPUT"));
    assert!(!out.contains("OTHER_TASK_OUTPUT"));

    // Resetting memory & disabling previous produces empty context.
    let reset_task = def_with("task-1", 1, ws.path(), Some(Automation::default()));
    let reset_run = run_with("run05", "req-5", reset_task, Status::Running, 400, None);
    assert_eq!(context(data.path(), &reset_run, &[]).expect("empty"), "");
}

#[test]
fn context_reads_bounded_input_file_and_upstream_for_chained_runs_only() {
    let ws = TempDir::new("ctx-file");
    let data = TempDir::new("ctx-chain-data");
    fs::create_dir_all(ws.path().join("data")).expect("mkdir");
    fs::write(
        ws.path().join("data/in.txt"),
        format!("Header line\n{}", "a".repeat(20_000)),
    )
    .expect("write input");

    let parent = def_with("up", 1, ws.path(), None);
    let child = def_with(
        "down",
        1,
        ws.path(),
        Some(Automation {
            after_task_id: Some("up".into()),
            input_file: Some("data/in.txt".into()),
            ..Default::default()
        }),
    );

    let up_run = run_with("uprun1", "req-u", parent, Status::Completed, 100, Some(120));
    write_session(
        data.path(),
        "uprun1",
        &[
            serde_json::json!({"role":"tool","content":"TOOL_SHOULD_NOT_APPEAR"}),
            serde_json::json!({"role":"assistant","content":"Upstream final deliverable"}),
        ],
    );

    // Chained run receives both bounded input file and upstream output.
    let chained = run_with(
        "downrun1",
        "after-down-uprun1",
        child.clone(),
        Status::Running,
        130,
        None,
    );
    let chained_ctx =
        context(data.path(), &chained, std::slice::from_ref(&up_run)).expect("chained context");
    assert!(chained_ctx.contains("Header line"));
    assert!(chained_ctx.contains("Upstream final deliverable"));
    assert!(!chained_ctx.contains("TOOL_SHOULD_NOT_APPEAR"));
    assert!(chained_ctx.len() < 12_000, "context must stay bounded");

    // Manual run of the same chained task must NOT receive upstream output.
    let manual = run_with("downrun2", "manual-req", child, Status::Running, 140, None);
    let manual_ctx = context(data.path(), &manual, &[up_run]).expect("manual context");
    assert!(manual_ctx.contains("Header line"));
    assert!(!manual_ctx.contains("Upstream final deliverable"));

    // Reject symlinks escaping or inside workspace.
    #[cfg(unix)]
    {
        let outside = TempDir::new("ctx-out");
        let secret = outside.path().join("outside.txt");
        fs::write(&secret, "OUTSIDE_SECRET").expect("write outside");
        std::os::unix::fs::symlink(&secret, ws.path().join("data/link.txt")).expect("symlink");

        let link_task = def_with(
            "link-task",
            1,
            ws.path(),
            Some(Automation {
                input_file: Some("data/link.txt".into()),
                ..Default::default()
            }),
        );
        let link_run = run_with("runlink", "req-l", link_task, Status::Running, 150, None);
        assert!(context(data.path(), &link_run, &[]).is_err());
        fs::hard_link(&secret, ws.path().join("data/alias.txt")).unwrap();
        assert!(read_input_file(ws.path(), "data/alias.txt").is_err());
    }
}

#[test]
fn triggers_poll_debounces_watch_files_respects_rate_limit_and_no_backlog() {
    let ws = TempDir::new("trig-watch");
    let target = ws.path().join("inbox.txt");
    fs::write(&target, "v0").expect("write v0");

    let mut def = def_with(
        "watch1",
        1,
        ws.path(),
        Some(Automation {
            watch_file: Some("inbox.txt".into()),
            ..Default::default()
        }),
    );

    let mut triggers = Triggers::default();

    // Startup poll baselines without emitting backlog.
    assert!(triggers.poll(&[def.clone()], &[], 1_000).is_empty());

    // Rapid burst of edits coalesces into one debounced trigger.
    fs::write(&target, "v1").expect("write v1");
    assert!(triggers.poll(&[def.clone()], &[], 1_005).is_empty());
    fs::write(&target, "v2").expect("write v2");
    assert!(triggers.poll(&[def.clone()], &[], 1_010).is_empty());

    let fired = triggers.poll(&[def.clone()], &[], 1_015);
    assert_eq!(fired.len(), 1);
    let (fired_def, req1) = &fired[0];
    assert_eq!(fired_def.id, "watch1");
    assert!(valid_req_id(req1));

    // Unchanged file does not retrigger.
    assert!(triggers.poll(&[def.clone()], &[], 1_020).is_empty());

    // New edit within 60s is rate-limited, then fires once the minute passes.
    fs::write(&target, "v3").expect("write v3");
    assert!(triggers.poll(&[def.clone()], &[], 1_025).is_empty());
    assert!(triggers.poll(&[def.clone()], &[], 1_070).is_empty());
    let fired2 = triggers.poll(&[def.clone()], &[], 1_075);
    assert_eq!(fired2.len(), 1);
    assert_ne!(fired2[0].1, *req1);
    assert!(valid_req_id(&fired2[0].1));

    // Pause stops admissions and changes during pause produce no backlog on resume.
    def.paused = true;
    fs::write(&target, "v4").expect("write v4");
    assert!(triggers.poll(&[def.clone()], &[], 1_200).is_empty());
    def.paused = false;
    assert!(triggers.poll(&[def.clone()], &[], 1_205).is_empty());
    assert!(triggers.poll(&[def.clone()], &[], 1_210).is_empty());

    // Revision change re-baselines with no backlog.
    def.revision = 2;
    fs::write(&target, "v5").expect("write v5");
    assert!(triggers.poll(&[def.clone()], &[], 1_300).is_empty());
    assert!(triggers.poll(&[def.clone()], &[], 1_305).is_empty());
}

#[test]
fn a_writer_cannot_schedule_itself_from_its_own_output() {
    let ws = TempDir::new("writer");
    let mut def = def_with(
        "self",
        1,
        ws.path(),
        Some(Automation {
            watch_file: Some("notes.txt".into()),
            ..Default::default()
        }),
    );
    def.draft.access = Some(crate::tasks::access::TaskAccess {
        mode: crate::tasks::access::AccessMode::Write,
        approval: crate::tasks::access::Approval::Ask,
        mcp_tools: vec![],
    });
    let mut triggers = Triggers::default();
    let defs = std::slice::from_ref(&def);
    assert!(triggers.poll(defs, &[], 10).is_empty());
    fs::write(ws.path().join("notes.txt"), "task wrote this").unwrap();
    triggers.after_run(&def);
    assert!(triggers.poll(defs, &[], 20).is_empty());
    assert!(triggers.poll(defs, &[], 30).is_empty());
    fs::write(ws.path().join("notes.txt"), "another change").unwrap();
    assert!(triggers.poll(defs, &[], 40).is_empty());
    assert_eq!(triggers.poll(defs, &[], 50).len(), 1);
}

#[test]
fn triggers_poll_chains_completed_predecessor_once_and_dedups_runs() {
    let ws = TempDir::new("trig-chain");
    let parent = def_with("parent", 1, ws.path(), None);
    let mut child = def_with(
        "child",
        1,
        ws.path(),
        Some(Automation {
            after_task_id: Some("parent".into()),
            ..Default::default()
        }),
    );
    let defs = [parent.clone(), child.clone()];

    // Pre-existing completed run at startup produces no backlog.
    let old_ok = run_with(
        "r0",
        "req-0",
        parent.clone(),
        Status::Completed,
        900,
        Some(910),
    );
    let mut triggers = Triggers::default();
    assert!(
        triggers
            .poll(&defs, std::slice::from_ref(&old_ok), 1_000)
            .is_empty()
    );

    // Failed predecessor does not trigger dependent task.
    let fail_run = run_with(
        "r1",
        "req-1",
        parent.clone(),
        Status::Failed,
        1_005,
        Some(1_010),
    );
    assert!(
        triggers
            .poll(&defs, &[old_ok.clone(), fail_run.clone()], 1_015)
            .is_empty()
    );

    // Completed predecessor triggers once with exact `after-{task}-{upstream}` request ID.
    let ok_run = run_with(
        "r2",
        "req-2",
        parent.clone(),
        Status::Completed,
        1_020,
        Some(1_025),
    );
    let runs = vec![old_ok.clone(), fail_run.clone(), ok_run.clone()];
    let fired = triggers.poll(&defs, &runs, 1_030);
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].0.id, "child");
    assert_eq!(fired[0].1, "after-child-r2");
    assert!(valid_req_id(&fired[0].1));

    // Repeated completion poll dispatches at most once.
    assert!(triggers.poll(&defs, &runs, 1_035).is_empty());

    // Dedup against existing runs even on a fresh tracker if request ID already exists.
    let existing_child_run = run_with(
        "c1",
        "after-child-r3",
        child.clone(),
        Status::Completed,
        1_100,
        Some(1_110),
    );
    let r3 = run_with(
        "r3",
        "req-3",
        parent.clone(),
        Status::Completed,
        1_090,
        Some(1_095),
    );
    let mut fresh = Triggers::default();
    assert!(fresh.poll(&defs, &[], 1_080).is_empty());
    assert!(
        fresh
            .poll(&defs, &[r3, existing_child_run], 1_120)
            .is_empty()
    );

    // Manual-only (`automatic = false`) never triggers.
    child.draft.automatic = false;
    let r4 = run_with(
        "r4",
        "req-4",
        parent.clone(),
        Status::Completed,
        1_200,
        Some(1_205),
    );
    assert!(triggers.poll(&[parent, child], &[r4], 1_210).is_empty());
}
