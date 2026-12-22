//! Offline Linux integration tests for the Tasks host and runner over a scripted Pi stub.

#[path = "acceptance_tests.rs"]
mod acceptance;
#[path = "permission_tests.rs"]
mod permissions;

use super::host::Host;
use super::model::{Definition, Draft, Mode, Run, Status};
use crate::commands::settings_file;
use crate::process::{ProcessManager, Timeouts};
use crate::rpc::{AgentEvent, UiAnswer};
use crate::settings::{self, Settings};
use crate::store::{Store, Workspace};
use serde_json::Value;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const FAKE_PI: &str = r#"#!/bin/sh
set -eu
session=""; provider=""; model=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --session) session="$2"; shift 2 ;;
    --provider) provider="$2"; shift 2 ;;
    --model) model="$2"; shift 2 ;;
    *) shift ;;
  esac
done
printf 'spawn\n' >> '@SPAWNS@'
emit_done() {
  mkdir -p "$(dirname "$session")"
  printf '{"type":"message","message":{"role":"assistant","content":[{"type":"text","text":"%s"}]}}\n' "$1" >> "$session"
  printf '{"type":"turn_end","message":{"role":"assistant","content":[{"type":"text","text":"%s"}],"stopReason":"stop"},"toolResults":[]}\n' "$1"
  printf '%s\n%s\n' '{"type":"agent_end","messages":[]}' '{"type":"agent_settled"}'
}
while IFS= read -r line; do
  case "$line" in
    *'"type":"get_commands"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*[{,]"id":"\([^"]*\)".*/\1/p')
      commands='[]'
      if [ -n "${NABLA_TASK_ACCESS:-}" ] && [ ! -e no-gate ]; then
        commands='[{"name":"nabla-task-gate","source":"extension"}]'
      fi
      printf '{"type":"response","id":"%s","command":"get_commands","success":true,"data":{"commands":%s}}\n' "$id" "$commands" ;;
    *'"type":"get_state"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*[{,]"id":"\([^"]*\)".*/\1/p')
      printf '{"type":"response","id":"%s","command":"get_state","success":true,"data":{"model":{"provider":"%s","id":"%s"}}}\n' "$id" "$provider" "$model" ;;
    *'"type":"prompt"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*[{,]"id":"\([^"]*\)".*/\1/p')
      printf 'prompt\n' >> '@PROMPTS@'
      mkdir -p "$(dirname "$session")"
      printf '%s\n' '{"type":"message","message":{"role":"user","content":[{"type":"text","text":"task prompt"}]}}' >> "$session"
      printf '{"type":"response","id":"%s","command":"prompt","success":true,"data":null}\n' "$id"
      printf '%s\n%s\n' '{"type":"agent_start"}' '{"type":"turn_start"}'
      case "$line" in
        *ASK_PERMISSION*) printf '%s\n' '{"type":"extension_ui_request","id":"permit","method":"confirm","title":"Nabla Task — bash","message":"npm test"}' ;;
        *DENY_PERMISSION*) printf '%s\n%s\n' '{"type":"tool_execution_end","toolCallId":"denied","toolName":"bash","isError":true,"result":{"content":[{"type":"text","text":"NABLA_TASK_BLOCKED: approval required"}]}}' '{"type":"agent_settled"}' ;;
        *ASK_QUESTION*) printf '%s\n' '{"type":"extension_ui_request","id":"q-1","method":"select","title":"Choose source","options":["A","B"]}' ;;
        *) emit_done "Task completed cleanly" ;;
      esac ;;
    *'"type":"extension_ui_response"'*)
      printf '%s\n' "$line" >> '@ANSWERS@'
      emit_done "Resolved after answer" ;;
  esac
done
"#;

struct Harness {
    host: Arc<Host>,
    runtime: ProcessManager,
    store: Store,
    ws: Workspace,
    chat_events: Arc<Mutex<Vec<(String, AgentEvent)>>>,
    root: PathBuf,
}

impl Harness {
    fn new(tag: &str) -> Self {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).expect("entropy");
        let suffix: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let root = std::env::temp_dir().join(format!(
            "nabla_task_rt_{}_{tag}_{suffix}",
            std::process::id()
        ));
        let (config, data, workspace) = (
            root.join("config"),
            root.join("data"),
            root.join("workspace"),
        );
        for dir in [&config, &data, &workspace] {
            fs::create_dir_all(dir).expect("create test dir");
        }
        let script = root.join("fake-pi.sh");
        let body = FAKE_PI
            .replace("@SPAWNS@", &root.join("spawns.log").display().to_string())
            .replace("@PROMPTS@", &root.join("prompts.log").display().to_string())
            .replace("@ANSWERS@", &root.join("answers.log").display().to_string());
        fs::write(&script, body).expect("write fake pi");
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("chmod fake pi");

        let cfg = Settings {
            pi_binary: script.to_string_lossy().into_owned(),
            ..Settings::default()
        };
        settings::save(&settings_file(&config), &cfg).expect("save settings");
        crate::commands::sync_permission_projection(&config, &data)
            .expect("publish permission mode");

        let store = Store::open(&data.join("nabla.db")).expect("open store");
        let ws = store
            .add_workspace(&workspace.to_string_lossy(), Some("tasks-ws"))
            .expect("add workspace");
        let chat_events = Arc::new(Mutex::new(Vec::new()));
        let sink_events = Arc::clone(&chat_events);
        let sink = Arc::new(move |key: &str, event: &AgentEvent| {
            sink_events
                .lock()
                .unwrap()
                .push((key.to_string(), event.clone()));
        });
        let runtime =
            ProcessManager::with_timeouts(sink, fast_timeouts()).with_data_dir(data.clone());
        let host = Host::open(
            config,
            data,
            store.clone(),
            runtime.clone(),
            Arc::new(|_| {}),
        )
        .expect("open host");
        Self {
            host,
            runtime,
            store,
            ws,
            chat_events,
            root,
        }
    }

    fn start_task(
        &self,
        name: &str,
        instructions: &str,
        mode: Mode,
        req: &str,
    ) -> (Definition, Run, i64) {
        let draft = Draft {
            name: name.into(),
            instructions: instructions.into(),
            provider: "test-provider".into(),
            model: "test-model".into(),
            effort: None,
            mode,
            schedule: None,
            automatic: false,
            timeout_minutes: 10,
            wait_timeout_minutes: 1440,
            required_file: None,
            automation: None,
            access: None,
        };
        let def = self
            .host
            .save(self.ws.id, None, None, draft)
            .expect("save task");
        let run = self
            .host
            .start(self.ws.id, &def.id, def.revision, req, None, false)
            .expect("start task");
        let sid = run.session_id.expect("session bound");
        (def, run, sid)
    }

    fn wait_terminal(&self, run_id: &str) -> Run {
        wait_until("terminal run", || {
            let run = self.host.run(self.ws.id, run_id).expect("read run");
            run.status.terminal().then_some(run)
        })
    }

    fn settled_count(&self, key: &str) -> usize {
        self.chat_events
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, ev)| {
                k == key && matches!(ev, AgentEvent::Other { kind } if kind == "agent_settled")
            })
            .count()
    }

    fn counts(&self) -> (usize, usize, usize) {
        let n = |f: &str| fs::read_to_string(self.root.join(f)).map_or(0, |s| s.lines().count());
        (n("spawns.log"), n("prompts.log"), n("answers.log"))
    }

    fn assert_cleaned_up(&self, session_id: i64) {
        assert!(
            self.runtime.live_ids().is_empty(),
            "expected empty runtime registry"
        );
        assert!(
            self.runtime.status(&session_id.to_string()).is_none(),
            "expected stopped session"
        );
        assert!(
            self.host.lock().expect("lock host").live.is_empty(),
            "expected empty live map"
        );
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.host.shutdown();
        self.runtime.stop_all();
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn fast_timeouts() -> Timeouts {
    Timeouts {
        ready: Duration::from_secs(3),
        probe_interval: Duration::from_millis(50),
        stop_grace: Duration::from_millis(400),
        kill_grace: Duration::from_millis(250),
        response: Duration::from_secs(3),
        abort_grace: Duration::from_millis(400),
    }
}

fn wait_until<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(val) = check() {
            return val;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(15));
    }
}

#[test]
fn remote_board_omits_definition_contents_and_scopes_history_to_its_workspace() {
    let h = Harness::new("remote-board");
    let (definition, started, _) = h.start_task("Report", "PRIVATE_INSTRUCTIONS", Mode::Autonomous, "first");
    h.wait_terminal(&started.id);
    let second=h.host.start(h.ws.id,&definition.id,definition.revision,"second",None,false).unwrap();
    h.wait_terminal(&second.id);
    let view=serde_json::to_value(h.host.remote_board(h.ws.id,None).unwrap()).unwrap();
    assert_eq!(view["definitions"][0]["name"],"Report");
    assert_eq!(view["runs"][0]["id"],second.id);
    assert_eq!(view["runs"][0]["status"],"completed");
    assert!(!view.to_string().contains("PRIVATE_INSTRUCTIONS"));
    assert!(!view.to_string().contains(&h.ws.path));
    assert!(view["runs"][0].get("sessionId").is_none());
    let older=serde_json::to_value(h.host.remote_board(h.ws.id,Some(&second.id)).unwrap()).unwrap();
    assert_eq!(older["runs"][0]["id"],started.id);
    assert!(h.host.remote_board(h.ws.id,Some("unknown")).is_err());
    let ws=h.store.add_workspace(&h.root.to_string_lossy(),Some("other")).unwrap();
    assert!(h.host.remote_board(ws.id,Some(&started.id)).is_err());
    assert!(h.host.run(ws.id,&started.id).is_err());
    assert!(h.host.chat(h.ws.id,&started.id).is_err());
    assert_eq!(h.counts(),(2,2,0));
}

#[test]
fn autonomous_run_completes_writes_history_and_never_replays() {
    let h = Harness::new("auto_ok");
    let (def, started, sid) =
        h.start_task("Report", "Produce summary", Mode::Autonomous, "req-auto-1");

    let done = h.wait_terminal(&started.id);
    assert_eq!(done.status, Status::Completed);
    assert!(done.ended_at.is_some() && done.reason.is_none());
    h.assert_cleaned_up(sid);
    assert!(
        h.chat_events.lock().unwrap().is_empty(),
        "autonomous mode must not emit chat events"
    );
    assert!(
        h.host.chat(h.ws.id, &done.id).is_err(),
        "closed autonomous run must not open as chat"
    );

    let row = h
        .store
        .session_by_id(sid)
        .expect("query session")
        .expect("session row");
    let jsonl = done.session_path(&h.root.join("data"));
    assert_eq!(Path::new(&row.pi_session_path), jsonl);
    let entries: Vec<Value> = fs::read_to_string(&jsonl)
        .expect("read jsonl")
        .lines()
        .map(|l| serde_json::from_str(l).expect("valid jsonl"))
        .collect();
    assert_eq!(entries.len(), 2);
    assert_eq!(
        entries[1]["message"]["content"][0]["text"],
        "Task completed cleanly"
    );

    let dup = h
        .host
        .start(h.ws.id, &def.id, def.revision, "req-auto-1", None, false)
        .expect("dedup");
    assert_eq!(dup.id, done.id);

    let fresh_rt = ProcessManager::with_timeouts(Arc::new(|_, _| {}), fast_timeouts());
    let reopened = Host::open(
        h.root.join("config"),
        h.root.join("data"),
        h.store.clone(),
        fresh_rt.clone(),
        Arc::new(|_| {}),
    )
    .expect("reopen host");
    let saved = reopened.run(h.ws.id, &done.id).expect("preserved run");
    assert_eq!(saved.status, Status::Completed);
    assert_eq!(saved.session_id, Some(sid));
    assert!(fresh_rt.live_ids().is_empty());
    assert_eq!(h.counts(), (1, 1, 0), "no replay spawn or prompt");
}

#[test]
fn autonomous_question_blocks_without_waiting_and_cleans_up() {
    let h = Harness::new("auto_q");
    let (_, started, sid) = h.start_task(
        "Needs input",
        "ASK_QUESTION now",
        Mode::Autonomous,
        "req-auto-q",
    );

    let done = h.wait_terminal(&started.id);
    assert_eq!(done.status, Status::Blocked);
    assert_eq!(done.reason.as_deref(), Some("Human input required"));
    h.assert_cleaned_up(sid);
    assert!(h.chat_events.lock().unwrap().is_empty());
    assert_eq!(h.counts(), (1, 1, 0));
}

#[test]
fn assisted_question_answers_in_same_session_and_completes() {
    let h = Harness::new("assisted_q");
    let (_, started, sid) = h.start_task(
        "Assisted",
        "ASK_QUESTION please",
        Mode::Assisted,
        "req-assisted-1",
    );

    let waiting = wait_until("waiting for user", || {
        let run = h.host.run(h.ws.id, &started.id).expect("read run");
        (run.status == Status::WaitingForUser).then_some(run)
    });
    assert_eq!(
        h.host
            .chat(h.ws.id, &waiting.id)
            .expect("open waiting chat")
            .id,
        sid
    );

    h.host
        .answer(sid, "q-1", &UiAnswer::Value { value: "A".into() })
        .expect("answer question");
    let done = h.wait_terminal(&started.id);
    assert_eq!(done.status, Status::Completed);
    assert_eq!(done.session_id, Some(sid));
    h.assert_cleaned_up(sid);
    assert_eq!(
        h.counts(),
        (1, 1, 1),
        "answered inside the same child session"
    );
    assert!(
        fs::read_to_string(done.session_path(&h.root.join("data")))
            .expect("read jsonl")
            .contains("Resolved after answer")
    );
    assert!(
        h.host
            .answer(sid, "q-1", &UiAnswer::Value { value: "B".into() })
            .is_err(),
        "stale answer rejected"
    );
}

#[test]
fn interactive_run_stays_open_until_explicit_finish() {
    let h = Harness::new("interactive");
    let (_, started, sid) =
        h.start_task("Interactive", "Draft plan", Mode::Interactive, "req-int-1");
    let key = sid.to_string();

    wait_until("first settled turn", || {
        (h.settled_count(&key) >= 1).then_some(())
    });
    assert_eq!(
        h.host.run(h.ws.id, &started.id).expect("read run").status,
        Status::Running
    );
    assert!(
        h.runtime.status(&key).is_some(),
        "interactive child remains live after turn settles"
    );

    h.host
        .follow_up(sid, "Add final note".into())
        .expect("follow up");
    wait_until("second settled turn", || {
        (h.settled_count(&key) >= 2).then_some(())
    });
    h.host
        .end(h.ws.id, &started.id, false)
        .expect("explicit finish");

    let done = h.host.run(h.ws.id, &started.id).expect("read finished run");
    assert_eq!(done.status, Status::Completed);
    h.assert_cleaned_up(sid);
    assert_eq!(h.counts(), (1, 2, 0));
}
