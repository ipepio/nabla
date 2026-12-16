//! Shared fixtures for the real process manager with a scripted Pi child.

use super::*;
use crate::rpc::{AgentEvent, StopReason};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Mutex as StdMutex;
use std::thread;
use std::time::Instant;

use super::extensions::{
    ASK_EXTENSION_SOURCE, COMPACTION_EXTENSION_SOURCE, PERMISSIONS_EXTENSION_SOURCE,
    SUBAGENT_MODULES, SUBAGENTS_EXTENSION_SOURCE,
};
use super::launch::{SpawnLayout, build_command, spawn_args};
use super::platform::kill_tree_args;
use super::prompt::{DELEGATING_OPEN, NABLA_SYSTEM_PROMPT};
use super::signals::set_status;
use crate::rpc::UiAnswer;
use serde_json::{Map, Value};
use std::path::Path;

mod delegation;
mod extensions;
mod launch;
mod recovery;
mod startup;
mod stop;
mod transport;
mod turns;

/// Scratch directory outside the worktree, removed on drop.
struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let mut dir = std::env::temp_dir();
        dir.push(format!(
            "nabla_pi_{}_{}_{tag}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        Scratch { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Events collected from the manager's sink.
#[derive(Default)]
struct Collected {
    events: StdMutex<Vec<(String, AgentEvent)>>,
}

impl Collected {
    fn sink(self: &Arc<Self>) -> EventSink {
        let collected = Arc::clone(self);
        Arc::new(move |key: &str, event: &AgentEvent| {
            collected
                .events
                .lock()
                .unwrap()
                .push((key.to_string(), event.clone()))
        })
    }

    fn snapshot(&self) -> Vec<(String, AgentEvent)> {
        self.events.lock().unwrap().clone()
    }

    /// Waits until `check` accepts the collected events, so the test never
    /// races the reader thread. Panics with what it saw on timeout.
    fn wait_for(
        &self,
        what: &str,
        check: impl Fn(&[(String, AgentEvent)]) -> bool,
    ) -> Vec<(String, AgentEvent)> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let events = self.snapshot();
            if check(&events) {
                return events;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}: {events:#?}"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn message_updates(events: &[(String, AgentEvent)]) -> Vec<(Option<String>, Option<String>)> {
    events
        .iter()
        .filter_map(|(_, event)| match event {
            AgentEvent::MessageUpdate {
                session_id,
                assistant_message_event,
                ..
            } => Some((session_id.clone(), assistant_message_event.delta.clone())),
            _ => None,
        })
        .collect()
}

fn statuses(events: &[(String, AgentEvent)]) -> Vec<RuntimeStatus> {
    events
        .iter()
        .filter_map(|(_, event)| match event {
            AgentEvent::ProcessStatus { status, .. } => Some(*status),
            _ => None,
        })
        .collect()
}

/// Provider/model used by lifecycle tests that do not care about S7: the
/// spawn signature requires them, and any real pair works for a fake engine.
const TEST_PROVIDER: &str = "nan";
const TEST_MODEL: &str = "deepseek-v4-flash";

fn test_timeouts() -> Timeouts {
    Timeouts {
        // Leave headroom for spawn overhead on top of the 300 ms fake startup.
        ready: Duration::from_secs(1),
        probe_interval: Duration::from_millis(50),
        stop_grace: Duration::from_millis(800),
        kill_grace: Duration::from_millis(400),
        response: Duration::from_secs(5),
        abort_grace: Duration::from_millis(600),
    }
}

/// The happy-path fake engine: answers the readiness probe, then for every
/// `prompt` frame emits two text deltas and a correlated response. No real pi,
/// no network (S8). It first records its own argv, one argument per line, so
/// a test can prove which flags reached the child.
const FAKE_PI: &str = r#"#!/bin/sh
printf '%s\n' "$@" >> '@ARGS@'
printf 'attempt\n' >> '@ATTEMPTS@'
printf '%s\n' '{"type":"response","id":"__startup_probe__","command":"get_state","success":true,"data":{}}'
while IFS= read -r line; do
  case "$line" in
    *'"type":"prompt"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '%s\n' '{"type":"agent_start"}'
      printf '%s\n' '{"type":"message_update","message":{"role":"assistant"},"assistantMessageEvent":{"type":"text_delta","delta":"Hel","contentIndex":0}}'
      printf '%s\n' '{"type":"message_update","message":{"role":"assistant"},"assistantMessageEvent":{"type":"text_delta","delta":"lo","contentIndex":0}}'
      printf '{"type":"response","id":"%s","command":"prompt","success":true,"data":null}\n' "$id"
      ;;
  esac
done
printf 'exited\n' >> '@MARKER@'
"#;

/// Crash-before-ready: records the attempt and exits non-zero at once.
const FAKE_PI_CRASH: &str = r#"#!/bin/sh
printf 'attempt\n' >> '@ATTEMPTS@'
exit 3
"#;

/// Silent child: never answers the probe, so startup can only time out.
const FAKE_PI_SILENT: &str = r#"#!/bin/sh
printf 'attempt\n' >> '@ATTEMPTS@'
sleep 30
"#;

/// Slow-ready child: answers the probe after a short delay, leaving a wide
/// window for a concurrent spawn or stop to race the pending reservation.
const FAKE_PI_SLOW_READY: &str = r#"#!/bin/sh
printf 'attempt\n' >> '@ATTEMPTS@'
sleep 0.3
printf '%s\n' '{"type":"response","id":"__startup_probe__","command":"get_state","success":true,"data":{}}'
while IFS= read -r line; do :; done
printf 'exited\n' >> '@MARKER@'
"#;

/// Starting child: reads stdin but never answers the probe, so it stays
/// pending until a stop cancels the startup.
const FAKE_PI_SLOW_START: &str = r#"#!/bin/sh
printf 'attempt\n' >> '@ATTEMPTS@'
while IFS= read -r line; do :; done
printf 'exited\n' >> '@MARKER@'
"#;

/// Crashes once, then stays pending on the retry so a concurrent spawn can
/// prove the key stays reserved across the retry.
const FAKE_PI_CRASH_THEN_SLOW_READY: &str = r#"#!/bin/sh
count=0
if [ -f '@ATTEMPTS@' ]; then count=$(wc -l < '@ATTEMPTS@' | tr -d ' '); fi
printf 'attempt\n' >> '@ATTEMPTS@'
if [ "$count" -eq 0 ]; then exit 3; fi
sleep 0.3
printf '%s\n' '{"type":"response","id":"__startup_probe__","command":"get_state","success":true,"data":{}}'
while IFS= read -r line; do :; done
printf 'exited\n' >> '@MARKER@'
"#;

/// Crashes once, then waits without answering the retry probe so a stop can
/// cancel the startup during the retry.
const FAKE_PI_CRASH_THEN_WAIT: &str = r#"#!/bin/sh
count=0
if [ -f '@ATTEMPTS@' ]; then count=$(wc -l < '@ATTEMPTS@' | tr -d ' '); fi
printf 'attempt\n' >> '@ATTEMPTS@'
if [ "$count" -eq 0 ]; then exit 3; fi
while IFS= read -r line; do :; done
printf 'exited\n' >> '@MARKER@'
"#;

/// A child that asks the human one question and records every answer line it
/// receives on stdin, so the response path is asserted on the bytes the child
/// actually read, not on the builder.
const FAKE_PI_UI: &str = r#"#!/bin/sh
printf '%s\n' "$@" >> '@ARGS@'
printf 'attempt\n' >> '@ATTEMPTS@'
printf '%s\n' '{"type":"response","id":"__startup_probe__","command":"get_state","success":true,"data":{}}'
printf '%s\n' '{"type":"extension_ui_request","id":"ui-1","method":"select","title":"Which one?","options":["A","B"]}'
while IFS= read -r line; do
  case "$line" in
    *'"type":"extension_ui_response"'*) printf '%s\n' "$line" >> '@ANSWERS@' ;;
  esac
done
printf 'exited\n' >> '@MARKER@'
"#;

/// A child that honours `abort` the way pi documents it: it closes the turn
/// with `stopReason:"aborted"`, ends the run, settles, answers the request —
/// and keeps reading stdin, which is the whole point of S2 (the session
/// survives the stop).
const FAKE_PI_ABORT: &str = r#"#!/bin/sh
printf '%s\n' "$@" >> '@ARGS@'
printf 'attempt\n' >> '@ATTEMPTS@'
printf '%s\n' '{"type":"response","id":"__startup_probe__","command":"get_state","success":true,"data":{}}'
while IFS= read -r line; do
  case "$line" in
    *'"type":"prompt"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '%s\n' '{"type":"agent_start"}'
      printf '%s\n' '{"type":"turn_start"}'
      printf '%s\n' '{"type":"message_update","message":{"role":"assistant"},"assistantMessageEvent":{"type":"text_delta","delta":"working","contentIndex":0}}'
      printf '{"type":"response","id":"%s","command":"prompt","success":true,"data":null}\n' "$id"
      ;;
    *'"type":"abort"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
      printf '%s\n' "$line" >> '@ABORTED@'
      printf '%s\n' '{"type":"turn_end","message":{"role":"assistant","stopReason":"aborted"},"toolResults":[]}'
      printf '%s\n' '{"type":"agent_end","messages":[],"willRetry":false}'
      printf '%s\n' '{"type":"agent_settled","aborted":true}'
      printf '{"type":"response","id":"%s","command":"abort","success":true}\n' "$id"
      ;;
  esac
done
printf 'exited\n' >> '@MARKER@'
"#;

/// A child that ignores `abort` completely: it records that the request
/// arrived and emits nothing else, so only the bounded wait and the kill can
/// end the stop.
const FAKE_PI_ABORT_DEAF: &str = r#"#!/bin/sh
printf 'attempt\n' >> '@ATTEMPTS@'
printf '%s\n' '{"type":"response","id":"__startup_probe__","command":"get_state","success":true,"data":{}}'
while IFS= read -r line; do
  case "$line" in
    *'"type":"abort"'*) printf '%s\n' "$line" >> '@ABORTED@' ;;
  esac
done
printf 'exited\n' >> '@MARKER@'
"#;

#[cfg(unix)]
fn write_script(
    scratch: &Scratch,
    name: &str,
    attempts: &Path,
    marker: &Path,
    body: &str,
) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = scratch.path(name);
    // Every fake script can log its argv here: the file sits next to the
    // script, outside the worktree, and only exists when the script writes it.
    let args_log = path.with_extension("args");
    // And every script that answers a question logs the lines it read here.
    let answers_log = path.with_extension("answers");
    // Every script that receives `abort` logs the request line here.
    let aborted_log = path.with_extension("aborted");
    let script = body
        .replace("@ATTEMPTS@", &attempts.display().to_string())
        .replace("@MARKER@", &marker.display().to_string())
        .replace("@ARGS@", &args_log.display().to_string())
        .replace("@ANSWERS@", &answers_log.display().to_string())
        .replace("@ABORTED@", &aborted_log.display().to_string());
    std::fs::write(&path, script).expect("write fake pi");
    let mut perms = std::fs::metadata(&path)
        .expect("stat fake pi")
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).expect("chmod fake pi");
    path
}

/// Arguments the fake engine recorded for `name`, waiting briefly because the
/// writer is the child process, not the test thread.
#[cfg(unix)]
fn recorded_args(scratch: &Scratch, name: &str) -> Vec<String> {
    recorded_lines(&scratch.path(name).with_extension("args"), "arguments")
}

/// Answer lines the fake engine read on stdin, in arrival order.
#[cfg(unix)]
fn recorded_answers(scratch: &Scratch, name: &str) -> Vec<String> {
    recorded_lines(&scratch.path(name).with_extension("answers"), "answers")
}

/// Abort request lines the fake engine received, in arrival order.
#[cfg(unix)]
fn recorded_aborts(scratch: &Scratch, name: &str) -> Vec<String> {
    recorded_lines(&scratch.path(name).with_extension("aborted"), "aborts")
}

/// Lines a fake engine wrote to its side log, waiting for the child to flush.
#[cfg(unix)]
fn recorded_lines(path: &Path, what: &str) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(raw) = std::fs::read_to_string(path)
            && !raw.trim().is_empty()
        {
            return raw.lines().map(|line| line.to_string()).collect();
        }
        assert!(
            Instant::now() < deadline,
            "fake pi never recorded its {what} at {}",
            path.display()
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(unix)]
fn attempts_count(path: &Path) -> usize {
    std::fs::read_to_string(path)
        .map(|s| s.lines().count())
        .unwrap_or(0)
}
