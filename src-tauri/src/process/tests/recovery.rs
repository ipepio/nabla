use super::*;

// ── the resume note for an interrupted session ───────────────────────────
//
// A hard app kill (or a stop whose grace expires mid-call) leaves a
// `toolCall` in the session file with no `toolResult`. Reopened, the model
// reads that as work still in flight and invents its progress: it hallucinated
// a subagent "finishing the last checks", nudged it with four `bash` calls and
// finally asked the human to open a browser. The note below is the only place
// that can say the truth at spawn time; nothing is written to the file.

/// One pi session file line: the entry envelope plus the message it carries,
/// in the shape pi persists (upstream `docs/session-format.md`).
fn message_line(message: serde_json::Value) -> String {
    json!({
        "type": "message",
        "id": "e1",
        "parentId": null,
        "timestamp": "2026-01-01T00:00:00.000Z",
        "message": message,
    })
    .to_string()
}

/// An assistant message that asked for `name` under `id`: pi's own content
/// block shape (`type: "toolCall"`, `id`, `name`).
fn tool_call_line(id: &str, name: &str) -> String {
    message_line(json!({
        "role": "assistant",
        "content": [{"type": "toolCall", "id": id, "name": name, "arguments": {}}],
        "stopReason": "toolUse",
    }))
}

/// The message pi persists when a call comes back.
fn tool_result_line(id: &str, name: &str) -> String {
    message_line(json!({
        "role": "toolResult",
        "toolCallId": id,
        "toolName": name,
        "content": [{"type": "text", "text": "ok"}],
        "isError": false,
    }))
}

fn write_session(scratch: &Scratch, name: &str, lines: &[String]) -> PathBuf {
    let path = scratch.path(name);
    let body: String = lines.iter().map(|line| format!("{line}\n")).collect();
    std::fs::write(&path, body).expect("write session file");
    path
}

/// The prompt one spawn would hand pi for `session_file`.
fn prompt_for(session_file: &Path, data_dir: Option<&Path>) -> String {
    let args = spawn_args(
        session_file,
        SessionModel {
            provider: TEST_PROVIDER,
            model: TEST_MODEL,
            thinking: None,
        },
        SpawnLayout {
            data_dir,
            ..SpawnLayout::default()
        },
    );
    args.last()
        .cloned()
        .expect("the prompt is the last argument")
}

// The incident this note exists for: `run_agent` was in flight when the app
// died, so its result is gone and the child is gone with it.
#[test]
fn a_dangling_run_agent_call_adds_a_resume_note_to_the_prompt() {
    let scratch = Scratch::new("resume_note_run_agent");
    let path = write_session(
        &scratch,
        "s.jsonl",
        &[tool_call_line("call-1", "run_agent")],
    );
    let prompt = prompt_for(&path, Some(&scratch.dir));
    // Appended, never a replacement: the identity stays whole.
    assert!(
        prompt.starts_with(&compose_system_prompt(false)),
        "the note only appends to the identity: {prompt}"
    );
    let flat = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    // The four facts the model needs to stop inventing progress.
    assert!(flat.contains("reopened"), "it was reopened: {flat}");
    assert!(flat.contains("`run_agent`"), "the tool is named: {flat}");
    assert!(
        flat.contains("never returned"),
        "the result was lost: {flat}"
    );
    assert!(
        flat.contains("no tool and no subagent is alive now"),
        "nothing is still running: {flat}"
    );
    assert!(
        flat.contains("ask the human before redoing it"),
        "a rerun needs the human: {flat}"
    );
    // A `run_agent` that never returned also points at the children's files,
    // which is the only record of what a child actually did.
    let transcripts = scratch.dir.join("sessions").join("subagents");
    assert!(
        flat.contains(&transcripts.display().to_string()),
        "the subagent transcripts directory is named: {flat}"
    );
    // The note only ever appends, on one blank line, and it is not wrapped by
    // continuation artefacts: what the model reads is a clean paragraph.
    let note = prompt
        .strip_prefix(&compose_system_prompt(false))
        .expect("the note follows the identity");
    assert!(
        note.starts_with("\n\n## "),
        "one blank line, then a heading: {note:?}"
    );
    assert!(
        !note.contains("  "),
        "no double space from wrapping: {note:?}"
    );
}

// S8-style regression: nothing was interrupted, so the spawn is today's —
// the same prompt bytes and the same argv.
#[test]
fn a_clean_session_file_produces_todays_prompt_byte_for_byte() {
    let scratch = Scratch::new("resume_note_clean");
    let identity = compose_system_prompt(false);
    let clean = write_session(
        &scratch,
        "clean.jsonl",
        &[
            tool_call_line("call-1", "read"),
            tool_result_line("call-1", "read"),
        ],
    );
    assert_eq!(prompt_for(&clean, Some(&scratch.dir)), identity);
    // A session pi has not written yet (a NEW session) is today's too.
    let fresh = scratch.path("fresh.jsonl");
    assert!(!fresh.exists());
    assert_eq!(prompt_for(&fresh, Some(&scratch.dir)), identity);
    // And the argv, not just the prompt: the note adds no flag.
    let model = SessionModel {
        provider: TEST_PROVIDER,
        model: TEST_MODEL,
        thinking: None,
    };
    let clean_args = spawn_args(&clean, model, SpawnLayout::default());
    let fresh_args = spawn_args(&fresh, model, SpawnLayout::default());
    assert_eq!(clean_args.last(), Some(&identity));
    assert_eq!(fresh_args.last(), Some(&identity));
    // Only the `--session` path differs, as it must (index 3 holds it).
    let without_session_path = |mut args: Vec<String>| {
        args.remove(3);
        args
    };
    assert_eq!(
        without_session_path(clean_args),
        without_session_path(fresh_args),
    );
}

// A result that appears later in the file answers its call: old history is
// only "poison" when no result ever followed.
#[test]
fn a_tool_call_answered_later_is_not_dangling() {
    let scratch = Scratch::new("resume_note_later");
    let path = write_session(
        &scratch,
        "later.jsonl",
        &[
            tool_call_line("call-1", "bash"),
            message_line(json!({"role": "user", "content": "keep going"})),
            tool_result_line("call-1", "bash"),
        ],
    );
    assert_eq!(
        prompt_for(&path, Some(&scratch.dir)),
        compose_system_prompt(false)
    );
}

// Several calls can be in flight when the app dies, and a call from any
// earlier turn that never came back counts too.
#[test]
fn every_dangling_tool_call_is_named_in_the_resume_note() {
    let scratch = Scratch::new("resume_note_many");
    let path = write_session(
        &scratch,
        "many.jsonl",
        &[
            tool_call_line("call-0", "read"),
            tool_result_line("call-0", "read"),
            tool_call_line("call-1", "run_agent"),
            tool_call_line("call-2", "bash"),
            tool_call_line("call-3", "bash"),
        ],
    );
    let prompt = prompt_for(&path, Some(&scratch.dir));
    let flat = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    for name in ["run_agent", "bash"] {
        assert!(
            flat.contains(&format!("`{name}`")),
            "`{name}` is named: {flat}"
        );
    }
    // Deduplicated with a count, and the answered `read` is not reported.
    assert!(
        flat.contains("`bash` (2 calls)"),
        "counted once per tool: {flat}"
    );
    assert!(
        flat.contains("`run_agent` (1 call)"),
        "singular when one: {flat}"
    );
    assert!(
        !flat.contains("`read`"),
        "an answered call is not reported: {flat}"
    );
}

// The real world: a hard kill can tear the last line, and a hand-edited file
// can hold anything. Neither may stop the session from opening.
#[test]
fn malformed_session_lines_are_skipped_not_fatal() {
    let scratch = Scratch::new("resume_note_malformed");
    let path = write_session(
        &scratch,
        "malformed.jsonl",
        &[
            "not json at all".to_string(),
            "{\"type\":\"message\",\"message\":{\"role\":\"assis".to_string(),
            String::new(),
            tool_call_line("call-1", "bash"),
            "[]".to_string(),
            "{\"type\":\"message\",\"message\":42}".to_string(),
        ],
    );
    let prompt = prompt_for(&path, Some(&scratch.dir));
    assert!(
        prompt.contains("`bash`"),
        "the readable call is reported: {prompt}"
    );
    // A file of nothing but garbage composes today's prompt, unchanged.
    let garbage = write_session(
        &scratch,
        "garbage.jsonl",
        &["}{".to_string(), "null".to_string()],
    );
    assert_eq!(prompt_for(&garbage, None), compose_system_prompt(false));
}
