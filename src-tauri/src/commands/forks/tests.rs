use super::*;
use crate::commands::tests::TempSeedDir;
use crate::store::SessionNew;

struct Fixture {
    dir: TempSeedDir,
    store: Store,
    origin: SessionRow,
}
impl Fixture {
    fn new() -> Self {
        let dir = TempSeedDir::new("clean-fork");
        let store = Store::open(&dir.home().join("index.db")).unwrap();
        let ws = store
            .add_workspace(dir.home().to_str().unwrap(), None)
            .unwrap();
        let sessions = dir.home().join(SESSIONS_DIR);
        fs::create_dir(&sessions).unwrap();
        let path = sessions.join("1-100.jsonl");
        fs::write(&path, "{\"type\":\"session\",\"version\":3,\"id\":\"source\"}\n{\"type\":\"message\",\"id\":\"1\",\"parentId\":null,\"message\":{\"role\":\"user\",\"content\":\"PRIVATE SOURCE\"}}\n").unwrap();
        let origin = store
            .upsert_session(&SessionNew {
                workspace_id: ws.id,
                pi_session_path: path.to_string_lossy().into_owned(),
                title: Some("Original".into()),
                model: None,
                started_at: now_iso(),
                updated_at: now_iso(),
            })
            .unwrap();
        store
            .set_session_model(origin.id, "original", "old")
            .unwrap();
        Self { dir, store, origin }
    }
    fn request(&self) -> ForkDraft {
        ForkDraft {
            workspace_id: self.origin.workspace_id,
            source_id: self.origin.id,
            title: "Independent".into(),
            summary: "Human-edited goal and tests".into(),
            provider: "acp:demo".into(),
            model_id: "new".into(),
            revision: revision(&self.dir.home(), &self.origin).unwrap(),
        }
    }
}

#[test]
fn fork_is_independent_preserves_the_original_and_survives_parent_deletion() {
    let f = Fixture::new();
    let before = fs::read(&f.origin.pi_session_path).unwrap();
    let req = f.request();
    let child = create(&f.store, &f.dir.home(), &req).unwrap();
    assert_ne!(child.id, f.origin.id);
    assert_eq!(child.parent_session_id, None);
    assert_eq!(child.title.as_deref(), Some("Independent"));
    assert_eq!(
        f.store.session_model(child.id).unwrap().unwrap().provider,
        "acp:demo"
    );
    assert_eq!(
        f.store
            .session_model(f.origin.id)
            .unwrap()
            .unwrap()
            .provider,
        "original"
    );
    assert_eq!(fs::read(&f.origin.pi_session_path).unwrap(), before);
    assert_eq!(
        f.store.list_sessions(f.origin.workspace_id).unwrap().len(),
        2
    );
    let path = Path::new(&child.pi_session_path);
    let raw = fs::read_to_string(path).unwrap();
    assert!(!raw.contains("PRIVATE SOURCE"));
    assert_eq!(raw.matches("Human-edited goal").count(), 1);
    assert_eq!(
        transcript::latest_model_signal(path),
        Some(("acp:demo".into(), "new".into()))
    );
    let info = origin_info(&f.store, &f.dir.home(), &child).unwrap();
    assert_eq!(info.source.unwrap().id, f.origin.id);
    assert_eq!(info.summary, req.summary);
    let turns = transcript::read_session_messages(path);
    let handoff = transcript::format_handoff_context(&turns, 16, 24_000).unwrap();
    assert!(handoff.contains("Human-edited goal"));
    assert!(!handoff.contains("PRIVATE SOURCE"));
    transcript::TranscriptWriter::new()
        .append_user(path, &f.dir.home(), "First real prompt", &[])
        .unwrap();
    let entries = fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        entries.last().unwrap()["parentId"],
        entries[entries.len() - 2]["id"]
    );
    f.store.delete_session(f.origin.id).unwrap();
    assert!(f.store.session_by_id(child.id).unwrap().is_some());
    assert!(
        origin_info(&f.store, &f.dir.home(), &child)
            .unwrap()
            .source
            .is_none()
    );
}

#[test]
fn rejects_wrong_workspace_stale_revision_and_unusable_summary_without_creating_rows() {
    let f = Fixture::new();
    let mut bad = f.request();
    bad.workspace_id += 1;
    assert!(create(&f.store, &f.dir.home(), &bad).is_err());
    let mut bad = f.request();
    bad.summary = "  ".into();
    assert!(create(&f.store, &f.dir.home(), &bad).is_err());
    let mut bad = f.request();
    bad.summary = "x".repeat(12001);
    assert!(create(&f.store, &f.dir.home(), &bad).is_err());
    let stale = f.request();
    fs::write(&f.origin.pi_session_path, "new turn\n").unwrap();
    assert!(create(&f.store, &f.dir.home(), &stale).is_err());
    assert_eq!(
        f.store.list_sessions(f.origin.workspace_id).unwrap().len(),
        1
    );
    assert_eq!(
        fs::read_dir(f.dir.home().join(SESSIONS_DIR))
            .unwrap()
            .count(),
        1
    );
}

#[test]
fn pi_edits_and_branch_switches_cannot_resurrect_the_original_note_for_acp() {
    use std::io::Write;
    let f = Fixture::new();
    let child = create(&f.store, &f.dir.home(), &f.request()).unwrap();
    let path = Path::new(&child.pi_session_path);
    let first = fs::read_to_string(path).unwrap();
    let seed: serde_json::Value = serde_json::from_str(first.lines().last().unwrap()).unwrap();
    let id = &seed["id"];
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    let append = |f: &mut fs::File, entry: serde_json::Value| writeln!(f, "{entry}").unwrap();
    append(
        &mut file,
        serde_json::json!({"type":"context_edit","id":"edit","parentId":id,"targetId":id,"replacement":{"content":"Corrected notes"}}),
    );
    let turns = transcript::read_session_messages(path);
    assert_eq!(turns.len(), 1);
    assert!(turns[0].text.contains("Corrected notes"));
    assert!(!turns[0].text.contains("Human-edited goal"));
    append(
        &mut file,
        serde_json::json!({"type":"context_edit","id":"omit","parentId":"edit","targetId":id,"replacement":null}),
    );
    assert!(transcript::read_session_messages(path).is_empty());
    append(
        &mut file,
        serde_json::json!({"type":"custom","id":"other","parentId":"edit"}),
    );
    assert!(
        transcript::read_session_messages(path)[0]
            .text
            .contains("Corrected notes")
    );
    append(
        &mut file,
        serde_json::json!({"type":"compaction","id":"cut","parentId":"other","firstKeptEntryId":"other","summary":"later"}),
    );
    assert!(transcript::read_session_messages(path).is_empty());
}

#[test]
fn stop_before_or_during_a_request_never_targets_a_newer_job() {
    use std::sync::atomic::Ordering;
    let jobs = Jobs::default();
    jobs.cancel("early");
    assert!(jobs.begin("early").is_err());
    let first = jobs.begin("first").unwrap();
    assert!(jobs.begin("second").is_err());
    jobs.cancel("first");
    assert!(first.load(Ordering::Acquire));
    let second = jobs.begin("second").unwrap();
    jobs.finish("first");
    jobs.cancel("first");
    assert!(!second.load(Ordering::Acquire));
    assert!(jobs.begin("third").is_err());
    jobs.finish("second");
    assert!(jobs.begin("third").is_ok());
}

#[test]
fn failed_metadata_transaction_rolls_back_both_the_row_and_the_seed_file() {
    let f = Fixture::new();
    let conn = rusqlite::Connection::open(f.dir.home().join("index.db")).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER reject_fork BEFORE INSERT ON session_models
         BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;",
    )
    .unwrap();
    assert!(create(&f.store, &f.dir.home(), &f.request()).is_err());
    assert_eq!(
        f.store.list_sessions(f.origin.workspace_id).unwrap(),
        vec![f.origin]
    );
    assert_eq!(
        fs::read_dir(f.dir.home().join(SESSIONS_DIR))
            .unwrap()
            .count(),
        1
    );
}

#[cfg(unix)]
#[test]
fn replaced_session_symlink_is_not_a_valid_source() {
    let f = Fixture::new();
    let request = f.request();
    let moved = f.dir.home().join("elsewhere.jsonl");
    fs::rename(&f.origin.pi_session_path, &moved).unwrap();
    std::os::unix::fs::symlink(moved, &f.origin.pi_session_path).unwrap();
    assert!(revision(&f.dir.home(), &f.origin).is_err());
    assert!(create(&f.store, &f.dir.home(), &request).is_err());
}

#[test]
fn tasks_and_children_cannot_be_fork_sources() {
    let f = Fixture::new();
    let mut row = f.origin.clone();
    row.parent_session_id = Some(4);
    assert!(revision(&f.dir.home(), &row).is_err());
    row.parent_session_id = None;
    row.pi_session_path = f
        .dir
        .home()
        .join(SESSIONS_DIR)
        .join("task-abcdef.jsonl")
        .to_string_lossy()
        .into_owned();
    fs::write(&row.pi_session_path, "test").unwrap();
    assert!(revision(&f.dir.home(), &row).is_err());
}
