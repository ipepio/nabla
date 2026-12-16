use super::*;

// ── subagent sessions (H3 of `subagent-helpers.md`) ─────────────────────

/// A store with one workspace and one indexed session, plus the data dir the
/// extension would publish its manifests into: everything the linkage needs and
/// nothing else.
struct SubagentFixture {
    dir: TempSeedDir,
    store: Store,
    workspace_id: i64,
    parent: SessionRow,
}

impl SubagentFixture {
    fn new(tag: &str) -> Self {
        let dir = TempSeedDir::new(tag);
        let store = dir.store();
        let workspace = store
            .add_workspace("/tmp/proj-subagents", None)
            .expect("ws");
        let parent = store
            .upsert_session(&SessionNew {
                workspace_id: workspace.id,
                pi_session_path: "/sessions/parent-chat.jsonl".into(),
                title: Some("the chat".into()),
                model: Some("gpt-6.1-sol".into()),
                started_at: "2026-07-01T09:00:00Z".into(),
                updated_at: "2026-07-01T09:30:00Z".into(),
            })
            .expect("parent session");
        SubagentFixture {
            dir,
            store,
            workspace_id: workspace.id,
            parent,
        }
    }

    fn data_dir(&self) -> std::path::PathBuf {
        self.dir.0.join("data")
    }

    /// A second chat of the same workspace: batching is about many parents, so
    /// the fixture has to be able to hold more than one.
    fn add_parent(&self, path: &str) -> SessionRow {
        self.store
            .upsert_session(&SessionNew {
                workspace_id: self.workspace_id,
                pi_session_path: path.into(),
                title: Some("another chat".into()),
                model: Some("gpt-6.1-sol".into()),
                started_at: "2026-07-01T09:05:00Z".into(),
                updated_at: "2026-07-01T09:35:00Z".into(),
            })
            .expect("second parent session")
    }

    /// The manifest the extension writes, under a name that does NOT encode
    /// the parent: the link is the `parentSessionPath` field, never the file
    /// name, so a rename cannot silently unparent a child.
    fn write_manifest(&self, file: &str, body: &str) {
        let dir = self.data_dir().join("subagents");
        std::fs::create_dir_all(&dir).expect("manifest dir");
        std::fs::write(dir.join(file), body).expect("manifest");
    }
}

// H3.1/H3.2: the manifest is the whole host contract, so parsing it is the one
// place a newer or older extension could break the sidebar. A line that names
// no session file, a body that is not an array and a field this build does not
// know must all be readable without failing anything.
#[test]
fn manifest_entries_reads_the_host_contract() {
    let entries = manifest_entries(
        r#"[
          {
            "name": "review",
            "agent": "reviewer",
            "sessionPath": "/data/sessions/subagents/a.jsonl",
            "status": "running",
            "startedAt": "2026-07-01T10:00:00.000Z",
            "endedAt": null,
            "parentSessionPath": "/sessions/parent-chat.jsonl",
            "somethingNewer": 42
          },
          { "agent": "reviewer" }
        ]"#,
    );
    assert_eq!(entries.len(), 2, "both lines parse: {entries:?}");
    assert_eq!(entries[0].name, "review");
    assert_eq!(entries[0].agent, "reviewer");
    assert_eq!(entries[0].session_path, "/data/sessions/subagents/a.jsonl");
    assert_eq!(entries[0].status, "running");
    assert_eq!(entries[0].ended_at, None);
    assert_eq!(
        entries[0].parent_session_path.as_deref(),
        Some("/sessions/parent-chat.jsonl")
    );
    // A half-written line keeps the fields it has: the sync skips it for
    // having no path, it does not fail the listing.
    assert_eq!(entries[1].session_path, "");

    assert!(manifest_entries("").is_empty());
    assert!(manifest_entries("{}").is_empty(), "an object is not a list");
    assert!(manifest_entries("not json").is_empty());
}

#[test]
fn deleted_subagent_is_dismissed_and_never_resurrected_from_manifest() {
    let fixture = SubagentFixture::new("subagent_dismiss");
    let manifest_body = r#"[
      {
        "name": "worker-1",
        "agent": "worker",
        "sessionPath": "/data/sessions/subagents/child-gone.jsonl",
        "status": "done",
        "startedAt": "2026-07-01T10:00:00.000Z",
        "endedAt": "2026-07-01T10:01:00.000Z",
        "parentSessionPath": "/sessions/parent-chat.jsonl"
      }
    ]"#;
    fixture.write_manifest("parent-chat.json", manifest_body);

    let before = subagent_sessions_for(
        &fixture.store,
        &fixture.data_dir(),
        fixture.workspace_id,
        fixture.parent.id,
    )
    .expect("list before delete");
    assert_eq!(before.len(), 1);

    let runtime = ProcessManager::new(Arc::new(|_, _| {}));
    let deleted = delete_session_core(
        &fixture.store,
        &runtime,
        &fixture.data_dir(),
        before[0].session_id,
    )
    .expect("delete child session");
    assert!(deleted);

    // Even if a live parent process rewrites its manifest from memory with
    // the old entry, the dismissed tombstone prevents resurrection.
    fixture.write_manifest("parent-chat.json", manifest_body);

    let after = subagent_sessions_for(
        &fixture.store,
        &fixture.data_dir(),
        fixture.workspace_id,
        fixture.parent.id,
    )
    .expect("list after delete");
    assert!(
        after.is_empty(),
        "deleted subagent must stay gone after manifest rewrite: {after:?}"
    );
}

// H3.2/H3.6: a child the manifest attributes to a chat is indexed under that
// chat, in its workspace, and the answer carries the run's identity.
#[test]
fn subagent_sessions_links_a_child_to_the_manifest_parent() {
    let fixture = SubagentFixture::new("subagent_link");
    fixture.write_manifest(
        "parent-chat.json",
        r#"[
          {
            "name": "review",
            "agent": "reviewer",
            "sessionPath": "/data/sessions/subagents/child-a.jsonl",
            "status": "running",
            "startedAt": "2026-07-01T10:00:00Z",
            "endedAt": null,
            "parentSessionPath": "/sessions/parent-chat.jsonl"
          }
        ]"#,
    );

    let children = subagent_sessions_for(
        &fixture.store,
        &fixture.data_dir(),
        fixture.workspace_id,
        fixture.parent.id,
    )
    .expect("list children");

    assert_eq!(children.len(), 1, "got {children:?}");
    assert_eq!(children[0].name, "review");
    assert_eq!(children[0].agent, "reviewer");
    assert_eq!(
        children[0].session_path,
        "/data/sessions/subagents/child-a.jsonl"
    );
    assert_eq!(children[0].status, "running");
    // The row really is a child row of the index, not just a payload.
    let row = fixture
        .store
        .session_by_id(children[0].session_id)
        .expect("by id")
        .expect("the row");
    assert_eq!(row.parent_session_id, Some(fixture.parent.id));
    assert_eq!(row.workspace_id, fixture.workspace_id);
    assert_eq!(row.title.as_deref(), Some("reviewer"));
}

// H3.3: the status is live — read from the manifest on every call — while the
// row behind it is not rewritten, so refreshing a sidebar costs no writes.
#[test]
fn subagent_sessions_reports_live_status_without_adding_a_row_twice() {
    let fixture = SubagentFixture::new("subagent_status");
    let running = r#"[
          {
            "name": "review",
            "agent": "reviewer",
            "sessionPath": "/data/sessions/subagents/child-a.jsonl",
            "status": "running",
            "startedAt": "2026-07-01T10:00:00Z",
            "endedAt": null,
            "parentSessionPath": "/sessions/parent-chat.jsonl"
          },
          {
            "name": "tests",
            "agent": "tester",
            "sessionPath": "/data/sessions/subagents/child-b.jsonl",
            "status": "done",
            "startedAt": "2026-07-01T10:01:00Z",
            "endedAt": "2026-07-01T10:04:00Z",
            "parentSessionPath": "/sessions/parent-chat.jsonl"
          }
        ]"#;
    fixture.write_manifest("parent-chat.json", running);

    let first = subagent_sessions_for(
        &fixture.store,
        &fixture.data_dir(),
        fixture.workspace_id,
        fixture.parent.id,
    )
    .expect("first listing");
    assert_eq!(first.len(), 2);
    assert_eq!(first[0].status, "running");
    assert_eq!(first[0].ended_at, None);
    assert_eq!(first[1].status, "done");
    assert_eq!(first[1].ended_at.as_deref(), Some("2026-07-01T10:04:00Z"));
    let ids: Vec<i64> = first.iter().map(|child| child.session_id).collect();

    // The same manifest again: same rows, no duplicates, no drift.
    let again = subagent_sessions_for(
        &fixture.store,
        &fixture.data_dir(),
        fixture.workspace_id,
        fixture.parent.id,
    )
    .expect("second listing");
    assert_eq!(
        again
            .iter()
            .map(|child| child.session_id)
            .collect::<Vec<_>>(),
        ids,
        "re-reading a manifest must not add rows"
    );

    // The child finishes: the very next call says so, with no write of ours.
    fixture.write_manifest(
        "parent-chat.json",
        &running.replace("\"running\"", "\"done\""),
    );
    let finished = subagent_sessions_for(
        &fixture.store,
        &fixture.data_dir(),
        fixture.workspace_id,
        fixture.parent.id,
    )
    .expect("third listing");
    assert_eq!(finished[0].session_id, ids[0]);
    assert_eq!(finished[0].status, "done");
    assert_eq!(
        fixture
            .store
            .child_sessions(fixture.parent.id)
            .expect("children")
            .len(),
        2,
        "two children, still"
    );
}

// S2 of `drawer-responsiveness-oauth.md`: one listing is one scan of the
// extension's directory. The indexed rows and the live status come from the
// same snapshot, so the sidebar refreshing many chats cannot pay for the same
// disk walk twice per query.
#[test]
fn subagent_sessions_scans_the_manifests_once_per_query() {
    let fixture = SubagentFixture::new("subagent_single_scan");
    fixture.write_manifest(
        "parent-chat.json",
        r#"[
          {
            "name": "review",
            "agent": "reviewer",
            "sessionPath": "/data/sessions/subagents/child-a.jsonl",
            "status": "running",
            "startedAt": "2026-07-01T10:00:00Z",
            "endedAt": null,
            "parentSessionPath": "/sessions/parent-chat.jsonl"
          }
        ]"#,
    );
    let before = manifest_scan_count();

    let children = subagent_sessions_for(
        &fixture.store,
        &fixture.data_dir(),
        fixture.workspace_id,
        fixture.parent.id,
    )
    .expect("list children");

    // The row and its live status really were read from that one snapshot.
    assert_eq!(children.len(), 1, "got {children:?}");
    assert_eq!(children[0].agent, "reviewer");
    assert_eq!(children[0].status, "running");
    assert_eq!(
        manifest_scan_count() - before,
        1,
        "one query must walk the manifest directory once"
    );
}

// H4 (batching): the sidebar lists a whole workspace at once, so one batch is
// one scan of the extension's directory however many chats it names — versus
// one scan per chat before. The grouping is pinned at the same time: each
// parent gets only its own children, with their live status.
#[test]
fn subagent_sessions_batch_scans_the_manifests_once_for_many_parents() {
    let fixture = SubagentFixture::new("subagent_batch_scan");
    let second = fixture.add_parent("/sessions/parent-two.jsonl");
    fixture.write_manifest(
        "parent-chat.json",
        r#"[
          {
            "name": "review",
            "agent": "reviewer",
            "sessionPath": "/data/sessions/subagents/child-a.jsonl",
            "status": "running",
            "startedAt": "2026-07-01T10:00:00Z",
            "endedAt": null,
            "parentSessionPath": "/sessions/parent-chat.jsonl"
          }
        ]"#,
    );
    fixture.write_manifest(
        "parent-two.json",
        r#"[
          {
            "name": "tests",
            "agent": "tester",
            "sessionPath": "/data/sessions/subagents/child-b.jsonl",
            "status": "done",
            "startedAt": "2026-07-01T10:01:00Z",
            "endedAt": "2026-07-01T10:04:00Z",
            "parentSessionPath": "/sessions/parent-two.jsonl"
          }
        ]"#,
    );

    // What individual reads cost: one scan each, per chat.
    let before = manifest_scan_count();
    for parent in [fixture.parent.id, second.id] {
        subagent_sessions_for(
            &fixture.store,
            &fixture.data_dir(),
            fixture.workspace_id,
            parent,
        )
        .expect("individual listing");
    }
    assert_eq!(
        manifest_scan_count() - before,
        2,
        "one individual query scans once per chat"
    );

    let before = manifest_scan_count();
    let groups = subagent_sessions_batch_for(
        &fixture.store,
        &fixture.data_dir(),
        fixture.workspace_id,
        &[fixture.parent.id, second.id],
    );
    assert_eq!(
        manifest_scan_count() - before,
        1,
        "one batch scans once, however many chats it answers"
    );

    assert_eq!(groups.len(), 2, "got {groups:?}");
    assert_eq!(groups[0].parent_session_id, fixture.parent.id);
    assert!(groups[0].error.is_none(), "got {groups:?}");
    assert_eq!(groups[0].children.len(), 1);
    assert_eq!(groups[0].children[0].agent, "reviewer");
    assert_eq!(groups[0].children[0].status, "running");
    assert_eq!(
        groups[0].children[0].session_path,
        "/data/sessions/subagents/child-a.jsonl"
    );
    assert_eq!(groups[1].parent_session_id, second.id);
    assert!(groups[1].error.is_none(), "got {groups:?}");
    assert_eq!(groups[1].children.len(), 1);
    assert_eq!(groups[1].children[0].agent, "tester");
    assert_eq!(groups[1].children[0].status, "done");
    assert_eq!(
        groups[1].children[0].ended_at.as_deref(),
        Some("2026-07-01T10:04:00Z")
    );
}

#[test]
fn batch_retains_live_status_when_a_known_child_loses_its_parent_field() {
    let fixture = SubagentFixture::new("subagent_batch_legacy");
    let read = || {
        subagent_sessions_batch_for(
            &fixture.store,
            &fixture.data_dir(),
            fixture.workspace_id,
            &[fixture.parent.id],
        )
    };
    fixture.write_manifest("legacy.json", r#"[{"sessionPath":"/child.jsonl","parentSessionPath":"/sessions/parent-chat.jsonl","status":"running"}]"#);
    assert_eq!(read()[0].children[0].status, "running");
    fixture.write_manifest(
        "legacy.json",
        r#"[{"sessionPath":"/child.jsonl","status":"done"}]"#,
    );
    assert_eq!(read()[0].children[0].status, "done");
}

// The batch must not turn one stale id into a failed sidebar: every parent
// answers on its own, a repeated id is answered once, and a bad parent carries
// the same error the individual query would have raised.
#[test]
fn subagent_sessions_batch_answers_the_good_parents_and_errors_only_the_bad() {
    let fixture = SubagentFixture::new("subagent_batch_errors");
    fixture.write_manifest(
        "parent-chat.json",
        r#"[
          {
            "name": "review",
            "agent": "reviewer",
            "sessionPath": "/data/sessions/subagents/child-a.jsonl",
            "status": "running",
            "startedAt": "2026-07-01T10:00:00Z",
            "endedAt": null,
            "parentSessionPath": "/sessions/parent-chat.jsonl"
          }
        ]"#,
    );
    let elsewhere = fixture
        .store
        .add_workspace("/tmp/proj-subagents-elsewhere", None)
        .expect("another workspace");
    let stranger = fixture
        .store
        .upsert_session(&SessionNew {
            workspace_id: elsewhere.id,
            pi_session_path: "/sessions/elsewhere-parent.jsonl".into(),
            title: Some("elsewhere".into()),
            model: None,
            started_at: "2026-07-01T09:00:00Z".into(),
            updated_at: "2026-07-01T09:00:00Z".into(),
        })
        .expect("parent of another workspace");

    let groups = subagent_sessions_batch_for(
        &fixture.store,
        &fixture.data_dir(),
        fixture.workspace_id,
        &[fixture.parent.id, 424242, fixture.parent.id, stranger.id],
    );

    assert_eq!(
        groups.len(),
        3,
        "the repeated id is answered once: {groups:?}"
    );
    assert_eq!(groups[0].parent_session_id, fixture.parent.id);
    assert_eq!(groups[0].children.len(), 1, "got {groups:?}");
    assert!(groups[0].error.is_none());
    assert_eq!(groups[1].parent_session_id, 424242);
    assert!(groups[1].children.is_empty());
    assert!(
        groups[1]
            .error
            .as_deref()
            .unwrap_or("")
            .contains("unknown session"),
        "got {:?}",
        groups[1].error
    );
    assert_eq!(groups[2].parent_session_id, stranger.id);
    assert!(groups[2].children.is_empty());
    assert!(
        groups[2]
            .error
            .as_deref()
            .unwrap_or("")
            .contains("not indexed in workspace"),
        "got {:?}",
        groups[2].error
    );
}

// Deletion tombstones apply to the batch exactly as to the individual read: a
// dismissed child stays gone even while a live parent rewrites its manifest
// from memory with the old entry.
#[test]
fn subagent_sessions_batch_keeps_a_dismissed_child_gone() {
    let fixture = SubagentFixture::new("subagent_batch_dismiss");
    let manifest = r#"[
      {
        "name": "review",
        "agent": "reviewer",
        "sessionPath": "/data/sessions/subagents/child-a.jsonl",
        "status": "done",
        "startedAt": "2026-07-01T10:00:00Z",
        "endedAt": "2026-07-01T10:02:00Z",
        "parentSessionPath": "/sessions/parent-chat.jsonl"
      },
      {
        "name": "worker",
        "agent": "worker",
        "sessionPath": "/data/sessions/subagents/child-gone.jsonl",
        "status": "done",
        "startedAt": "2026-07-01T10:03:00Z",
        "endedAt": "2026-07-01T10:05:00Z",
        "parentSessionPath": "/sessions/parent-chat.jsonl"
      }
    ]"#;
    fixture.write_manifest("parent-chat.json", manifest);
    dismiss_subagent_path(
        &fixture.data_dir(),
        "/data/sessions/subagents/child-gone.jsonl",
    );
    // The parent process still holds the entry in memory and rewrites it.
    fixture.write_manifest("parent-chat.json", manifest);

    let groups = subagent_sessions_batch_for(
        &fixture.store,
        &fixture.data_dir(),
        fixture.workspace_id,
        &[fixture.parent.id],
    );

    assert_eq!(groups.len(), 1);
    assert!(groups[0].error.is_none(), "got {groups:?}");
    assert_eq!(groups[0].children.len(), 1, "got {groups:?}");
    assert_eq!(
        groups[0].children[0].session_path,
        "/data/sessions/subagents/child-a.jsonl"
    );
    assert!(
        fixture
            .store
            .list_sessions(fixture.workspace_id)
            .expect("list")
            .iter()
            .all(|row| row.pi_session_path != "/data/sessions/subagents/child-gone.jsonl"),
        "a dismissed child must never be indexed back"
    );
}

// H3.6 negative case: a manifest whose parent path matches no indexed session
// links nothing. Attaching the child to "the workspace's active chat" would
// be a guess, and a wrong guess shows a stranger's work under this turn.
#[test]
fn subagent_sessions_skips_a_manifest_with_no_indexed_parent() {
    let fixture = SubagentFixture::new("subagent_orphan");
    fixture.write_manifest(
        "orphan.json",
        r#"[
          {
            "name": "review",
            "agent": "reviewer",
            "sessionPath": "/data/sessions/subagents/orphan.jsonl",
            "status": "done",
            "startedAt": "2026-07-01T10:00:00Z",
            "endedAt": "2026-07-01T10:02:00Z",
            "parentSessionPath": "/sessions/not-indexed.jsonl"
          }
        ]"#,
    );

    let children = subagent_sessions_for(
        &fixture.store,
        &fixture.data_dir(),
        fixture.workspace_id,
        fixture.parent.id,
    )
    .expect("an orphan manifest is not an error");
    assert!(children.is_empty(), "got {children:?}");
    assert_eq!(
        fixture
            .store
            .list_sessions(fixture.workspace_id)
            .expect("list"),
        vec![fixture.parent.clone()],
        "nothing was indexed for a manifest the host cannot attribute"
    );

    // A parent that is not indexed at all is answered by name.
    let err = subagent_sessions_for(
        &fixture.store,
        &fixture.data_dir(),
        fixture.workspace_id,
        424242,
    )
    .expect_err("an unindexed parent");
    assert!(err.contains("unknown session"), "got {err:?}");
}

// H3.4: a child's file is a normal pi JSONL, so the existing reader serves the
// child view without a special case — no new endpoint, no copy of the content.
#[test]
fn a_child_transcript_reads_like_any_other_session() {
    let fixture = SubagentFixture::new("subagent_transcript");
    let session_dir = fixture.data_dir().join("sessions").join("subagents");
    std::fs::create_dir_all(&session_dir).expect("session dir");
    let child_path = session_dir.join("child-a.jsonl");
    std::fs::write(
        &child_path,
        "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"review the diff\"}}\n\
         {\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"content\":\"nothing to fix\"}}\n",
    )
    .expect("child transcript");
    let manifest = format!(
        r#"[
          {{
            "name": "review",
            "agent": "reviewer",
            "sessionPath": "{}",
            "status": "done",
            "startedAt": "2026-07-01T10:00:00Z",
            "endedAt": "2026-07-01T10:02:00Z",
            "parentSessionPath": "{}"
          }}
        ]"#,
        child_path.to_string_lossy(),
        fixture.parent.pi_session_path
    );
    fixture.write_manifest("parent-chat.json", &manifest);

    let children = subagent_sessions_for(
        &fixture.store,
        &fixture.data_dir(),
        fixture.workspace_id,
        fixture.parent.id,
    )
    .expect("list children");
    let transcript = session_transcript_for(&fixture.store, &children[0].session_id.to_string())
        .expect("the child transcript");

    assert_eq!(transcript.len(), 2, "got {transcript:?}");
    assert_eq!(transcript[0].role, "user");
    assert_eq!(transcript[0].text, "review the diff");
    assert_eq!(transcript[1].role, "assistant");
    assert_eq!(transcript[1].text, "nothing to fix");
}
