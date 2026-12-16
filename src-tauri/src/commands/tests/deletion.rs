use super::*;

// ── per-session actions (pause / delete) ────────────────────────────────

// Deleting a session archives its transcript under the app's own folder: the
// file belongs to pi, so a delete stays recoverable instead of shredding it.
// Same-named transcripts never overwrite each other.
#[test]
fn archive_session_file_moves_the_transcript_into_the_trash() {
    let fixture = SessionFixture::new("archive_move");
    let data_dir = fixture.dir.clone();
    let transcript = fixture.path("s1.jsonl");
    std::fs::write(&transcript, "{\"type\":\"message\"}\n").expect("write transcript");

    let archived = archive_session_file(&data_dir, &transcript)
        .expect("archive")
        .expect("an existing file inside the app data dir is archived");

    assert!(
        !transcript.exists(),
        "the transcript leaves its indexed path"
    );
    assert_eq!(
        archived,
        data_dir.join("sessions").join(".trash").join("s1.jsonl"),
        "the archive lives in <app data dir>/sessions/.trash"
    );
    assert_eq!(
        std::fs::read_to_string(&archived).expect("read archived transcript"),
        "{\"type\":\"message\"}\n",
        "archiving preserves the content"
    );

    // A second transcript with the same file name gets its own unique name.
    let colliding = fixture.path("workspace").join("s1.jsonl");
    std::fs::write(&colliding, "second\n").expect("write second transcript");
    let second = archive_session_file(&data_dir, &colliding)
        .expect("archive")
        .expect("the colliding transcript is archived too");
    assert_ne!(second, archived, "a collision must never overwrite");
    assert_eq!(
        std::fs::read_to_string(&second).expect("read second archived transcript"),
        "second\n"
    );
}

// Negative guard: a delete never destroys a path the app did not create, and
// a transcript pi never wrote is not an error.
#[test]
fn archive_session_file_leaves_foreign_and_missing_files_in_place() {
    let fixture = SessionFixture::new("archive_foreign");
    let outside = TempSeedDir::new("archive_outside");
    let foreign = outside.home().join("elsewhere.jsonl");
    std::fs::write(&foreign, "someone else's file\n").expect("write foreign file");

    assert_eq!(
        archive_session_file(&fixture.dir, &foreign).expect("archive"),
        None,
        "a file outside the app data dir is not ours to move"
    );
    assert!(foreign.exists(), "the foreign file stays where it was");

    let missing = fixture.path("never-written.jsonl");
    assert_eq!(
        archive_session_file(&fixture.dir, &missing).expect("archive"),
        None,
        "a missing transcript is nothing to archive"
    );
    assert!(
        !fixture.dir.join("sessions").exists(),
        "no archive folder is created for nothing"
    );
}

// The delete command: stop the process (if any), archive the transcript, then
// drop the index row. An id that is not indexed is an error, never a silent
// success.
#[test]
fn delete_session_core_archives_the_transcript_and_removes_the_row() {
    let fixture = SessionFixture::new("delete_session");
    let runtime = lifecycle_runtime();
    let row = fixture.add_session("s1.jsonl", true, "hola\n");

    let removed = delete_session_core(&fixture.store, &runtime, &fixture.dir, row.id)
        .expect("delete a session");
    assert!(removed, "the deleted session reports the removed row");
    assert_eq!(
        fixture.store.session_by_id(row.id).expect("lookup"),
        None,
        "the index row is gone"
    );
    assert!(
        fixture
            .store
            .list_sessions(fixture.workspace_id)
            .expect("list")
            .is_empty()
    );
    assert!(!fixture.path("s1.jsonl").exists(), "the file left its path");
    assert!(
        fixture
            .dir
            .join("sessions")
            .join(".trash")
            .join("s1.jsonl")
            .exists(),
        "the transcript is archived, not destroyed"
    );

    // A session pi never wrote still deletes: only the row existed.
    let bare = fixture.add_session("never-written.jsonl", false, "");
    assert!(
        delete_session_core(&fixture.store, &runtime, &fixture.dir, bare.id)
            .expect("delete a session without a transcript")
    );

    let err = delete_session_core(&fixture.store, &runtime, &fixture.dir, row.id)
        .expect_err("an unindexed id cannot be deleted");
    assert_eq!(err, format!("unknown session: {}", row.id));
}
