//! Stateless tail of a pi-owned JSONL file. The caller retains the cursor, never
//! a path or a file handle. Opening a different child starts with no cursor.
use super::session_index::session_row_by_id;
use super::transcript::{
    LatestMessages, TRANSCRIPT_MESSAGE_LIMIT, TranscriptMessage, transcript_message,
};
use super::{AppState, display_err};
use crate::file_revision::{anchor, file_revision, identity};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use tauri::State;

#[derive(Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptCursor {
    identity: String,
    revision: Option<String>,
    // The file may end in half a JSON record. Do not consume those bytes yet.
    offset: u64,
    observed_len: u64,
    anchor: String,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptDelta {
    reset: bool,
    cursor: Option<TranscriptCursor>,
    messages: Vec<TranscriptMessage>,
    limit: usize,
}

/// Follow only an indexed child's own file. The cursor is a position hint, never
/// a path or a request to start a runtime for the child.
#[tauri::command]
pub async fn subagent_transcript_delta(
    state: State<'_, AppState>,
    session_id: String,
    cursor: Option<TranscriptCursor>,
) -> Result<TranscriptDelta, String> {
    let store = state.store.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let row = session_row_by_id(&store, &session_id)?;
        if row.parent_session_id.is_none() {
            return Err(format!("session {session_id} is not a subagent"));
        }
        read(Path::new(&row.pi_session_path), row.id, cursor)
            .map_err(|err| format!("cannot read subagent transcript: {err}"))
    })
    .await
    .map_err(display_err)?
}

fn read(
    path: &Path,
    session_id: i64,
    previous: Option<TranscriptCursor>,
) -> io::Result<TranscriptDelta> {
    let mut delta = TranscriptDelta {
        reset: true,
        cursor: None,
        messages: Vec::new(),
        limit: TRANSCRIPT_MESSAGE_LIMIT,
    };
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(delta),
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    let observed_len = meta.len();
    let identity = identity(&meta, session_id);
    let revision = file_revision(&meta);
    let mut offset = 0;
    if let Some(old) = previous
        && old.identity == identity
        && old.offset <= old.observed_len
        && old.observed_len <= observed_len
    {
        if observed_len == old.observed_len && revision.is_some() && revision == old.revision {
            delta.reset = false;
            delta.cursor = Some(old);
            return Ok(delta);
        }
        if observed_len > old.observed_len && anchor(&mut file, old.observed_len)? == old.anchor {
            offset = old.offset;
            delta.reset = false;
        }
    }

    // Freeze the read at this EOF; bytes written while parsing belong to the next tick.
    file.seek(SeekFrom::Start(offset))?;
    let mut reader = BufReader::new((&mut file).take(observed_len - offset));
    let mut messages = LatestMessages::new(TRANSCRIPT_MESSAGE_LIMIT);
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = reader.read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        #[cfg(test)]
        PARSED_BYTES.with(|bytes| bytes.set(bytes.get() + n));
        let value = serde_json::from_slice::<serde_json::Value>(&line);
        if !line.ends_with(b"\n") && value.is_err() {
            break; // Includes an incomplete UTF-8 character. Retry from this line.
        }
        offset += n as u64;
        if let Some(message) = value.ok().as_ref().and_then(transcript_message) {
            messages.push(message);
        }
    }
    delta.cursor = Some(TranscriptCursor {
        identity,
        revision,
        offset,
        observed_len,
        anchor: anchor(&mut file, observed_len)?,
    });
    delta.messages = messages.into_vec();
    Ok(delta)
}

#[cfg(test)]
thread_local! { static PARSED_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, OpenOptions};
    use std::io::Write;

    fn append(path: &Path, bytes: &[u8]) {
        OpenOptions::new()
            .append(true)
            .open(path)
            .unwrap()
            .write_all(bytes)
            .unwrap();
    }

    #[test]
    fn idle_reads_parse_nothing_and_growth_only_parses_new_records() {
        let dir = super::super::tests::TempSeedDir::new("tail_idle");
        let path = dir.home().join("child.jsonl");
        let line = "{\"role\":\"user\",\"content\":\"hello\"}\n";
        fs::write(&path, line.repeat(500)).unwrap();
        let initial = read(&path, 1, None).unwrap();
        assert!(initial.reset);
        assert_eq!(initial.messages.len(), TRANSCRIPT_MESSAGE_LIMIT);
        PARSED_BYTES.with(|b| b.set(0));
        let idle = read(&path, 1, initial.cursor).unwrap();
        assert!(!idle.reset && idle.messages.is_empty());
        assert_eq!(PARSED_BYTES.with(|b| b.get()), 0);
        append(&path, line.as_bytes());
        let next = read(&path, 1, idle.cursor).unwrap();
        assert!(!next.reset);
        assert_eq!(next.messages.len(), 1);
        assert_eq!(PARSED_BYTES.with(|b| b.get()), line.len());
    }

    #[test]
    fn fragmented_utf8_garbage_and_unterminated_final_message() {
        let dir = super::super::tests::TempSeedDir::new("tail_partial");
        let path = dir.home().join("child.jsonl");
        fs::write(&path, b"garbage\n{\"role\":\"user\",\"content\":\"\xc3").unwrap();
        let partial = read(&path, 2, None).unwrap();
        assert!(partial.messages.is_empty());
        assert_eq!(partial.cursor.as_ref().unwrap().offset, 8);
        append(&path, b"\xa9\"}");
        let full = read(&path, 2, partial.cursor).unwrap();
        assert_eq!(full.messages[0].text, "é");
        append(&path, b"\n{\"type\":\"message_delta\"}\n");
        let next = read(&path, 2, full.cursor).unwrap();
        assert!(!next.reset && next.messages.is_empty());
    }

    #[test]
    fn missing_truncated_rewritten_and_replaced_files_reset_the_view() {
        let dir = super::super::tests::TempSeedDir::new("tail_reset");
        let path = dir.home().join("child.jsonl");
        assert!(read(&path, 3, None).unwrap().reset);
        let line = "{\"role\":\"assistant\",\"content\":\"x\"}\n";
        fs::write(&path, line.repeat(2)).unwrap();
        let first = read(&path, 3, None).unwrap();
        fs::write(&path, line).unwrap();
        let short = read(&path, 3, first.cursor).unwrap();
        assert!(short.reset);
        fs::write(&path, line.replace('x', "longer")).unwrap();
        let changed = read(&path, 3, short.cursor).unwrap();
        assert!(changed.reset);
        assert_eq!(changed.messages[0].text, "longer");
        let replacement = dir.home().join("other.jsonl");
        fs::write(&replacement, line.repeat(4)).unwrap();
        fs::rename(replacement, &path).unwrap();
        let replaced = read(&path, 3, changed.cursor).unwrap();
        assert!(replaced.reset);
        assert_eq!(replaced.messages.len(), 4);
        assert!(read(&path, 4, replaced.cursor).unwrap().reset);
    }
}
