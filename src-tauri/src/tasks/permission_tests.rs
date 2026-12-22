use super::*;
use crate::tasks::access::{AccessMode, Approval, TaskAccess};

fn reviewed(h: &Harness, instructions: &str, approval: Approval) -> Definition {
    h.host
        .save(
            h.ws.id,
            None,
            None,
            Draft {
                name: instructions.into(),
                instructions: instructions.into(),
                mode: Mode::Autonomous,
                provider: "fake-provider".into(),
                model: "fake-model".into(),
                effort: None,
                schedule: None,
                automatic: false,
                required_file: None,
                automation: None,
                timeout_minutes: 5,
                wait_timeout_minutes: 1440,
                access: Some(TaskAccess {
                    mode: AccessMode::Write,
                    approval,
                    mcp_tools: vec![],
                }),
            },
        )
        .unwrap()
}

fn start(h: &Harness, def: &Definition, req: &str) -> Run {
    h.host
        .start(h.ws.id, &def.id, def.revision, req, None, false)
        .unwrap()
}

#[test]
fn unattended_permission_wait_is_one_shot_and_not_a_conversational_turn() {
    let h = Harness::new("permission-wait");
    let task = reviewed(&h, "ASK_PERMISSION", Approval::Ask);
    let run = start(&h, &task, "one");
    let sid = run.session_id.unwrap();
    wait_until("confirmation", || {
        h.host
            .attention()
            .unwrap()
            .iter()
            .any(|(s, questions)| s.id == run.id && questions.len() == 1)
            .then_some(())
    });
    assert_eq!(h.host.chat(h.ws.id, &run.id).unwrap().id, sid);
    assert!(
        h.host
            .follow_up(sid, "Override instructions".into())
            .is_err()
    );
    assert!(
        h.host
            .answer(
                sid,
                "permit",
                &UiAnswer::Value {
                    value: "yes".into()
                }
            )
            .is_err()
    );
    let other = reviewed(&h, "other writer", Approval::Always);
    assert!(
        h.host
            .start(h.ws.id, &other.id, other.revision, "two", None, false)
            .is_err()
    );
    let yes = UiAnswer::Confirmed { confirmed: true };
    h.host.answer(sid, "permit", &yes).unwrap();
    assert!(h.host.answer(sid, "permit", &yes).is_err());
    assert_eq!(h.wait_terminal(&run.id).status, Status::Completed);
    assert_eq!(h.counts(), (1, 1, 1));
    h.assert_cleaned_up(sid);
}

#[test]
fn unattended_dialog_is_not_authorized_by_an_approval_only_policy() {
    let h = Harness::new("no-broadening");
    for (name, policy) in [
        ("ASK_QUESTION", Approval::Ask),
        ("ASK_PERMISSION", Approval::Block),
        ("DENY_PERMISSION", Approval::Always),
    ] {
        let def = reviewed(&h, name, policy);
        let run = start(&h, &def, name);
        assert_eq!(h.wait_terminal(&run.id).status, Status::Blocked);
        assert!(h.host.attention().unwrap().is_empty());
    }
    assert_eq!(h.counts(), (3, 3, 0));
}

#[test]
fn inconsistent_permission_projection_blocks_before_spawning() {
    let h = Harness::new("projection");
    let def = reviewed(&h, "reviewed", Approval::Ask);
    fs::write(h.root.join("data/permissions.json"), r#"{"mode":"yolo"}"#).unwrap();
    let started = start(&h, &def, "stale");
    assert_eq!(h.wait_terminal(&started.id).status, Status::Failed);
    assert_eq!(h.counts(), (0, 0, 0));
}

#[test]
fn missing_hook_or_unreviewed_manual_access_never_sends_a_prompt() {
    let h = Harness::new("missing-hook");
    let def = reviewed(&h, "reviewed", Approval::Ask);
    fs::write(Path::new(&h.ws.path).join("no-gate"), "").unwrap();
    let run = start(&h, &def, "no-hook");
    let failed = h.wait_terminal(&run.id);
    assert_eq!(failed.status, Status::Failed);
    assert!(failed.reason.unwrap().contains("permission hook"));
    fs::remove_file(
        h.root
            .join("data/task-approvals")
            .join(format!("{}.json", def.id)),
    )
    .unwrap();
    assert!(
        h.host
            .start(h.ws.id, &def.id, def.revision, "unreviewed", None, false)
            .is_err()
    );
    assert_eq!(h.counts(), (1, 0, 0));
}
