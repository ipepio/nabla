//! Reverse JSONL pages: read from a verified message boundary, never from a
//! webview-supplied path. Appends leave earlier pages addressable.
use super::{AppState, TranscriptMessage, display_err, session_row_by_id, transcript_message};
use crate::file_revision::{anchor, identity};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

#[derive(Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryCursor {
    identity: String,
    offset: u64,
    anchor: String,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPage {
    messages: Vec<TranscriptMessage>,
    before: Option<HistoryCursor>,
}

impl HistoryPage {
    /// A positive projection, before serialization: images, usage and tool results stay local.
    pub(super) fn remote(self) -> serde_json::Value {
        let messages: Vec<_> = self
            .messages
            .into_iter()
            .filter(|m| matches!(m.role.as_str(), "user" | "assistant"))
            .map(|m| serde_json::json!({"role":m.role,"text":m.text,"at":m.at}))
            .collect();
        serde_json::json!({"messages":messages,"before":self.before})
    }
}

fn page(
    file: &mut File,
    id: i64,
    before: Option<&HistoryCursor>,
    limit: usize,
) -> io::Result<HistoryPage> {
    let meta = file.metadata()?;
    let identity = identity(&meta, id);
    let mut pos = meta.len();
    if let Some(cursor) = before {
        if cursor.identity != identity
            || cursor.offset > pos
            || cursor.offset == 0
            || cursor.anchor != anchor(file, cursor.offset)?
        {
            return Err(io::Error::other("Transcript changed; reopen the session."));
        }
        pos = cursor.offset;
    }
    let mut block = [0; 65536];
    let mut line = Vec::new();
    let mut messages = Vec::new();
    let mut boundary = 0;
    let mut more = false;
    'blocks: while pos > 0 {
        let count = pos.min(block.len() as u64) as usize;
        pos -= count as u64;
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut block[..count])?;
        for i in (0..count).rev() {
            let start = pos + i as u64;
            if block[i] != b'\n' {
                line.push(block[i]);
                if start > 0 {
                    continue;
                }
            }
            line.reverse();
            let message = serde_json::from_slice(&line)
                .ok()
                .as_ref()
                .and_then(transcript_message);
            line.clear();
            if let Some(message) = message {
                // Look ahead one normalized record, so a header or tool noise
                // never produces an empty last page.
                if messages.len() == limit {
                    more = true;
                    break 'blocks;
                }
                boundary = start + u64::from(block[i] == b'\n');
                messages.push(message);
            }
        }
    }
    messages.reverse();
    let before = if more {
        Some(HistoryCursor {
            identity,
            offset: boundary,
            anchor: anchor(file, boundary)?,
        })
    } else {
        None
    };
    Ok(HistoryPage { messages, before })
}

#[tauri::command]
pub async fn session_history_page(
    state: tauri::State<'_, AppState>,
    session_id: String,
    before: Option<HistoryCursor>,
    preview: bool,
) -> Result<HistoryPage, String> {
    let store = state.store.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let row = session_row_by_id(&store, &session_id)?;
        let mut file = match File::open(&row.pi_session_path) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound && before.is_none() => {
                return Ok(HistoryPage {
                    messages: vec![],
                    before: None,
                });
            }
            Err(err) => return Err(display_err(err)),
        };
        let limit = if preview && before.is_none() {
            super::TRANSCRIPT_MESSAGE_LIMIT
        } else {
            96
        };
        page(&mut file, row.id, before.as_ref(), limit).map_err(display_err)
    })
    .await
    .map_err(display_err)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn remote_pages_leave_raw_tool_data_on_the_workstation() {
        let path =
            std::env::temp_dir().join(format!("nabla-remote-history-{}", std::process::id()));
        std::fs::write(
            &path,
            concat!(
                r#"{"role":"user","content":"first"}"#,
                "\n",
                r#"{"role":"toolResult","content":"local only"}"#,
                "\n",
                r#"{"role":"assistant","content":"last"}"#,
                "\n"
            ),
        )
        .unwrap();
        let mut file = File::open(&path).unwrap();
        let result = page(&mut file, 1, None, 96).unwrap().remote();
        assert_eq!(result["messages"].as_array().unwrap().len(), 2);
        assert!(!result.to_string().contains("local only"));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn history_pages_cross_blocks_skip_noise_and_survive_appends() {
        let path = std::env::temp_dir().join(format!("nabla-pages-{}", std::process::id()));
        let mut f = File::create(&path).unwrap();
        for text in ["old", "same", "same", &"é".repeat(80000), "end"] {
            writeln!(
                f,
                "garbage\r\n{}",
                serde_json::json!({"role":"user","content":text})
            )
            .unwrap();
        }
        let mut file = File::open(&path).unwrap();
        let first = page(&mut file, 1, None, 2).unwrap();
        assert_eq!(first.messages[0].text.len(), 160000);
        assert_eq!(first.messages[1].text, "end");
        write!(f, "{{\"role\":\"user\",\"content\":\"later\"}}").unwrap();
        let second = page(&mut file, 1, first.before.as_ref(), 2).unwrap();
        assert_eq!(second.messages.len(), 2);
        assert!(second.messages.iter().all(|m| m.text == "same"));
        let last = page(&mut file, 1, second.before.as_ref(), 2).unwrap();
        assert_eq!(last.messages[0].text, "old");
        assert!(last.before.is_none());
        assert!(page(&mut file, 2, first.before.as_ref(), 2).is_err());
        f.set_len(0).unwrap();
        assert!(page(&mut file, 1, first.before.as_ref(), 2).is_err());
        let _ = std::fs::remove_file(path);
    }
}
