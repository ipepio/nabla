//! Immutable identity and read-only recovery hints for reopened sessions.

use serde_json::Value;
use std::path::{Path, PathBuf};

/// The Nabla identity, embedded at build time from the versioned markdown file
/// so it never depends on a runtime path or a packaged resource.
pub(super) const NABLA_SYSTEM_PROMPT: &str =
    include_str!("../../../resources/nabla-system-prompt.md");

/// S7 of `agent-profiles.md`: the delegating routing table is part of the same
/// versioned file, between these two markers, so it can never drift from the
/// identity that introduces it.
pub(super) const DELEGATING_OPEN: &str = "<!-- nabla:delegating:start -->";
const DELEGATING_CLOSE: &str = "<!-- nabla:delegating:end -->";

/// The system prompt of one spawn.
///
/// S7: the routing table only travels when the human opened the gate. S8: with
/// the gate closed the answer is the identity exactly as the file holds it before
/// the marker — the same bytes every session received before delegation existed.
///
/// This is also the base a reopened session's resume note appends to (see
/// `compose_spawn_prompt` below): a note, never a replacement for these bytes.
pub(crate) fn compose_system_prompt(delegating: bool) -> String {
    let Some((identity, rest)) = NABLA_SYSTEM_PROMPT.split_once(DELEGATING_OPEN) else {
        // A hand edit that dropped the marker: the identity is used whole instead
        // of inventing a split nobody wrote.
        return NABLA_SYSTEM_PROMPT.to_string();
    };
    if !delegating {
        return identity.to_string();
    }
    let section = rest
        .split_once(DELEGATING_CLOSE)
        .map_or(rest, |(section, _)| section);
    // One blank line between the identity and the section, whichever way the
    // markers are spaced in the file.
    format!("{identity}\n{}", section.trim_start())
}

/// Where the subagent extension writes each child's own pi session file
/// (`resources/nabla-subagents.ts`): what the resume note points at when the call
/// that never returned was `run_agent`.
fn subagent_transcripts_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("sessions").join("subagents")
}

/// Marker the resume note opens with: unique enough that a test (or a human
/// reading the prompt) can tell the note from the identity.
const RESUME_NOTE_TITLE: &str = "## This session was reopened after the app closed unexpectedly";

/// Name reported for a `toolCall` block that carries none.
const UNKNOWN_TOOL_NAME: &str = "unknown tool";

/// One line of a pi session file, reduced to what a dangling call leaves behind.
///
/// Deliberately tolerant, because pi owns the format: only the role of an
/// assistant message, the ids of its `toolCall` blocks and the `toolCallId` of a
/// result are depended on. A line that is not JSON, or JSON of another shape, is
/// skipped without a word.
fn scan_session_line(line: &str, pending: &mut Vec<(String, String)>) {
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return;
    };
    // pi wraps a stored message as `{"type":"message","message":{..}}`; a bare
    // message object is accepted too, so an older or degraded file still reads.
    let message = value
        .get("message")
        .filter(|message| message.is_object())
        .unwrap_or(&value);
    let Some(object) = message.as_object() else {
        return;
    };
    // A result answers its call wherever the result sits in the tree.
    for field in ["toolCallId", "tool_call_id"] {
        if let Some(id) = object.get(field).and_then(Value::as_str) {
            pending.retain(|(call, _)| call.as_str() != id);
        }
    }
    let role = object
        .get("role")
        .or_else(|| value.get("role"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    // Only an assistant message STARTS a call; a result that happens to mention
    // one is history that already answered.
    if !role.eq_ignore_ascii_case("assistant") {
        return;
    }
    let Some(parts) = object.get("content").and_then(Value::as_array) else {
        return;
    };
    for part in parts {
        let Some(block) = part.as_object() else {
            continue;
        };
        let kind = block
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !matches!(kind, "toolCall" | "tool_call" | "tool_use") {
            continue;
        }
        let Some(id) = ["id", "toolCallId", "tool_call_id"]
            .iter()
            .find_map(|field| block.get(*field).and_then(Value::as_str))
        else {
            continue;
        };
        let name = ["name", "toolName", "tool_name"]
            .iter()
            .find_map(|field| block.get(*field).and_then(Value::as_str))
            .unwrap_or(UNKNOWN_TOOL_NAME);
        if !pending.iter().any(|(call, _)| call.as_str() == id) {
            pending.push((id.to_string(), name.to_string()));
        }
    }
}

/// Every tool call of `session_file` that never received a result, as
/// `(toolName, count)`: deduplicated, in the order the calls appear.
///
/// The file is streamed line by line — session files reach ~12 MB, so nothing
/// here slurps it. Ids are collected as calls appear and dropped when their result
/// shows up, which is what makes a call answered LATER not dangling; a call from
/// any earlier turn that never came back counts too, because old poison is still
/// poison. A missing file is a NEW session and answers nothing.
fn pending_tool_calls(session_file: &Path) -> Vec<(String, usize)> {
    use std::io::BufRead;
    let Ok(file) = std::fs::File::open(session_file) else {
        return Vec::new();
    };
    let mut reader = std::io::BufReader::new(file);
    let mut pending: Vec<(String, String)> = Vec::new();
    let mut line: Vec<u8> = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => break,
            // Lossy on purpose: a byte a hard kill tore into the file must not
            // take the rest of the history with it.
            Ok(_) => scan_session_line(&String::from_utf8_lossy(&line), &mut pending),
            // An unreadable file still lets the session open: report what was
            // found instead of failing the spawn.
            Err(_) => break,
        }
    }
    let mut tools: Vec<(String, usize)> = Vec::new();
    for (_, name) in pending {
        match tools.iter_mut().find(|(seen, _)| *seen == name) {
            Some((_, count)) => *count += 1,
            None => tools.push((name, 1)),
        }
    }
    tools
}

/// The honest note one spawn appends when its session file carries a call the
/// app's death left unanswered, or `None` when every call came back.
///
/// The four facts are the whole point: the session was reopened after an
/// unexpected close, these calls never returned, nothing of that turn is running
/// now, and a rerun needs the human. Without them a model reads a pending call as
/// work in flight and invents its progress.
fn resume_note(pending: &[(String, usize)], data_dir: Option<&Path>) -> Option<String> {
    if pending.is_empty() {
        return None;
    }
    let mut note = String::from(RESUME_NOTE_TITLE);
    note.push_str(
        "\n\nNabla reopened this session after the app closed unexpectedly. An earlier turn of \
         this session started the tool calls below and they never returned: their results were \
         lost when the app stopped.\n\n",
    );
    for (name, count) in pending {
        let calls = if *count == 1 {
            "1 call".to_string()
        } else {
            format!("{count} calls")
        };
        note.push_str(&format!("- `{name}` ({calls})\n"));
    }
    note.push_str(
        "\nNothing from that turn is still running: no tool and no subagent is alive now, so \
         there is nothing to wait for, nothing to collect and no report to read. Do not assume \
         pending work, a queued job or a child that is finishing something. If the interrupted \
         work still matters, tell the human what you were doing and ask the human before \
         redoing it.\n",
    );
    // A lost `run_agent` lost the child's report, not the child's own session
    // file: point at it in case the human wants what it actually did.
    if pending.iter().any(|(name, _)| name == "run_agent")
        && let Some(dir) = data_dir
    {
        note.push_str(&format!(
            "\nWhat a child of that `run_agent` actually did is on disk under `{}`; open those \
             files with the human instead of guessing.\n",
            subagent_transcripts_dir(dir).display()
        ));
    }
    Some(note)
}

/// The system prompt of one spawn: the identity (plus the routing table when the
/// delegation gate is open) and, when the session was reopened with an unanswered
/// tool call, the resume note.
///
/// The note lives ONLY in this spawn's prompt. The session file belongs to pi and
/// is never written here: the next spawn rescans it and reaches the same answer.
pub(super) fn compose_spawn_prompt(
    delegating: bool,
    session_file: &Path,
    data_dir: Option<&Path>,
) -> String {
    let mut prompt = compose_system_prompt(delegating);
    if let Some(note) = resume_note(&pending_tool_calls(session_file), data_dir) {
        // One blank line between the identity and the note, the same spacing the
        // routing table already uses.
        prompt.push_str("\n\n");
        prompt.push_str(&note);
    }
    prompt
}
