//! The dock, not registry iteration order, knows which PTY the person sees.
//! Each MCP call waits off the UI thread for its own answer, never for a
//! random shell to appear. Late replies cannot satisfy a different call.
use super::{lock, strip_ansi_codes};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

#[derive(Clone, Copy, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Intent {
    List,
    Open,
    Read,
    Write,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub request_id: String,
    pub intent: Intent,
    /// The terminal shell session id named by the tool call (or chosen by the UI).
    pub session_id: Option<String>,
    /// Nabla session whose drawer owns the terminal, when the caller was attributed.
    pub drawer_session_id: Option<String>,
    /// That session's workspace snapshot, so a background call can resolve its own
    /// dock without touching the visible one.
    pub workspace: Option<crate::store::Workspace>,
}

/// Who one terminal request belongs to: the calling session and its workspace.
#[derive(Clone)]
pub struct Caller {
    pub drawer_session_id: String,
    pub workspace: Option<crate::store::Workspace>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reply {
    pub session_id: Option<String>,
    pub workspace_sessions: Vec<String>,
}

#[derive(Default)]
pub struct Requests {
    pending: Mutex<HashMap<String, mpsc::Sender<Option<Reply>>>>,
}

impl Requests {
    pub fn resolve(
        &self,
        intent: Intent,
        session_id: Option<&str>,
        caller: Option<Caller>,
        emit: impl FnOnce(Request) -> bool,
        timeout: Duration,
    ) -> Result<Reply, String> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| "Could not identify terminal request")?;
        let nonce = u128::from_le_bytes(bytes);
        let request_id = format!("{nonce:032x}");
        let (tx, rx) = mpsc::channel();
        lock(&self.pending).insert(request_id.clone(), tx);
        let sent = emit(Request {
            request_id: request_id.clone(),
            intent,
            session_id: session_id.map(str::to_owned),
            drawer_session_id: caller.as_ref().map(|c| c.drawer_session_id.clone()),
            workspace: caller.and_then(|c| c.workspace),
        });
        let result = sent.then(|| rx.recv_timeout(timeout).ok()).flatten();
        lock(&self.pending).remove(&request_id);
        result
            .ok_or("Terminal drawer did not respond; no input sent.")?
            .ok_or_else(|| "No matching selected terminal. Check the workspace, selection and Terminal setting. No input sent; do not retry automatically.".to_owned())
    }

    pub fn answer(&self, id: &str, reply: Option<Reply>) -> bool {
        lock(&self.pending)
            .remove(id)
            .is_some_and(|sender| sender.send(reply).is_ok())
    }
}

impl super::ShellSessions {
    pub fn awaiting_auth(&self, id: &str) -> bool {
        self.handle(id)
            .is_some_and(|handle| awaiting_auth(&lock(&handle.output_buf)))
    }
}

/// Match the unfinished prompt line only. Read from the existing output ring
/// so a prompt split over PTY chunks is still recognized. Never inspect input.
pub(super) fn awaiting_auth(buf: &VecDeque<u8>) -> bool {
    if !matches!(buf.back(), Some(b':' | b' ' | b'\t' | b'm')) {
        return false;
    }
    let mut line: Vec<u8> = buf
        .iter()
        .rev()
        .take(512)
        .copied()
        .take_while(|b| *b != b'\n')
        .collect();
    line.reverse();
    let text = strip_ansi_codes(&String::from_utf8_lossy(&line));
    let tail = text.trim().to_lowercase();
    tail.ends_with(':')
        && (tail.starts_with("[sudo]")
            || tail.starts_with("[sudo-rs]")
            || tail == "password:"
            || tail == "contraseña:"
            || tail.starts_with("password for ")
            || tail.starts_with("contraseña para "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_only_and_no_waiter_survives_timeout_or_cancellation() {
        let requests = Requests::default();
        let reply = requests
            .resolve(
                Intent::Write,
                None,
                None,
                |request| {
                    assert!(!requests.answer("unrelated", None));
                    assert!(requests.answer(
                        &request.request_id,
                        Some(Reply {
                            session_id: Some("second".into()),
                            workspace_sessions: vec!["second".into()],
                        })
                    ));
                    assert!(!requests.answer(&request.request_id, None));
                    true
                },
                Duration::ZERO,
            )
            .unwrap();
        assert_eq!(reply.session_id.as_deref(), Some("second"));
        for sent in [true, false] {
            assert!(
                requests
                    .resolve(Intent::Open, None, None, |_| sent, Duration::ZERO)
                    .is_err()
            );
            assert!(lock(&requests.pending).is_empty());
        }
        assert!(
            requests
                .resolve(
                    Intent::Read,
                    None,
                    None,
                    |req| requests.answer(&req.request_id, None),
                    Duration::ZERO
                )
                .is_err()
        );
    }

    #[test]
    fn notices_only_current_prompts_not_old_scrollback_or_echoed_commands() {
        let mut ring = VecDeque::from("$ sudo example\r\n[sudo] contra".as_bytes().to_vec());
        assert!(!awaiting_auth(&ring));
        ring.extend("seña para ana: ".as_bytes());
        assert!(awaiting_auth(&ring));
        ring.extend(b"\r\nDone\r\n$ ");
        assert!(!awaiting_auth(&ring));
        for prompt in ["Password: ", "\x1b[31m[sudo] password for user:\x1b[0m "] {
            assert!(awaiting_auth(&VecDeque::from(prompt.as_bytes().to_vec())));
        }
    }
}
