//! A real PTY pair with inert line readers. No sudo, credentials or user shells.
#![cfg(unix)]
use super::super::host::TerminalAccess;
use super::super::terminal::*;
use crate::shell::{
    ShellSessions,
    target::{Intent, Reply},
};
use serde_json::{Value, json};
use std::sync::Arc;

struct Dock {
    shells: ShellSessions,
    selected: String,
    ids: Vec<String>,
    writable: bool,
}

impl TerminalAccess for Dock {
    fn shells(&self) -> Option<ShellSessions> {
        Some(self.shells.clone())
    }
    fn allow_terminal_write(&self) -> Result<(), String> {
        self.writable
            .then_some(())
            .ok_or_else(|| "read mode".into())
    }
    fn terminal_target(
        &self,
        _: Option<&str>,
        _: Intent,
        _: Option<&str>,
    ) -> Result<Reply, String> {
        assert!(
            self.writable,
            "read-only writes must fail before asking the dock to create a shell"
        );
        Ok(Reply {
            session_id: Some(self.selected.clone()),
            workspace_sessions: self.ids.clone(),
        })
    }
}

fn text(result: &Value) -> &str {
    result["result"]["content"][0]["text"].as_str().unwrap()
}

#[test]
fn terminal_writes_only_to_selected_pty_and_pauses_at_private_prompt() {
    let shells = ShellSessions::new();
    let spawn = || {
        shells.open_with("/bin/sh", &["-c".into(),
        "IFS= read -r line; printf 'received:%s\\n' \"$line\"; printf '[sudo] contraseña para sample: '; IFS= read -r line".into()],
        std::path::Path::new("/"), 80, 24, Arc::new(|_| {})).unwrap().session_id
    };
    let first = spawn();
    let second = spawn();
    let mut dock = Dock {
        shells: shells.clone(),
        selected: second.clone(),
        ids: vec![first.clone(), second.clone()],
        writable: true,
    };
    let id = json!(1);
    let open = open_terminal_result(&dock, None, &id, &json!({}));
    assert_eq!(
        serde_json::from_str::<Value>(text(&open)).unwrap()["sessionId"],
        second
    );
    let stale = terminal_write_result(
        &dock,
        None,
        &id,
        &json!({"sessionId":first, "text":"wrong", "pressEnter":true}),
    );
    assert_eq!(stale["result"]["isError"], true);
    for command in [
        "sudo -- example",
        "cd .; sudo -- /usr/bin/example",
        "/usr/bin/sudo -S test",
    ] {
        let denied = terminal_write_result(&dock, None, &id, &json!({"text":command,"pressEnter":true}));
        assert_eq!(denied["result"]["isError"], true);
        assert!(text(&denied).contains("Nothing sent"));
    }
    let result = terminal_write_result(&dock, None, &id, &json!({"text":"mock-sudo", "pressEnter":true}));
    assert_eq!(result["result"]["isError"], false);
    for _ in 0..100 {
        if shells.awaiting_auth(&second) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(shells.awaiting_auth(&second));
    assert!(shells.read_output(&first, 5, true).unwrap().is_empty());
    assert!(
        shells
            .read_output(&second, 5, true)
            .unwrap()
            .contains("received:mock-sudo")
    );
    let listed: Value = serde_json::from_str(text(&terminal_list_result(&dock, None, &id))).unwrap();
    assert_eq!(listed[0]["selected"], false);
    assert_eq!(listed[1]["selected"], true);
    assert_eq!(listed[1]["awaitingAuth"], true);
    let read = terminal_read_result(&dock, None, &id, &json!({"raw":true}));
    assert!(text(&read).contains("private input"));
    assert!(!text(&read).contains("sample"));
    let blocked = terminal_write_result(&dock, None, &id, &json!({"text":"retry", "pressEnter":true}));
    assert_eq!(blocked["result"]["isError"], true);
    dock.writable = false;
    assert_eq!(
        terminal_write_result(&dock, None, &id, &json!({"text":"x"}))["result"]["isError"],
        true
    );
    shells.close_all();
}
