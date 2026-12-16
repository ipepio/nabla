use super::*;
use crate::cli::{PiAuthStatus, PiCliResult};
use crate::image_input::PromptImage;
use crate::mcp::McpScope;
use crate::mcp_server::{RegistrationGate, RegistrationOutcome};
use crate::process::ProcessManager;
use crate::rpc::{AgentEvent, RuntimeStatus};
use crate::settings::{PermissionMode, Settings};
use crate::store::{SessionModelPair, SessionNew, SessionRow, Store};
use crate::{cli, image_input, mcp, settings};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Scratch directory in the system temp dir (never the worktree): one fresh
/// Store plus a `home` folder to seed, removed in teardown.
pub(super) struct TempSeedDir(std::path::PathBuf);

impl TempSeedDir {
    pub(super) fn new(tag: &str) -> Self {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "nabla_seed_{}_{}_{tag}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(path.join("home")).expect("create temp dirs");
        TempSeedDir(path)
    }

    pub(super) fn home(&self) -> std::path::PathBuf {
        self.0.join("home")
    }

    fn store(&self) -> Store {
        Store::open(&self.0.join("nabla.db")).expect("open store")
    }
}

#[test]
fn doc_read_skips_unchanged_content_and_detects_external_updates() {
    let dir = TempSeedDir::new("doc_read");
    let file = dir.0.join("note.md");
    let path = file.display().to_string();
    std::fs::write(&file, "first").unwrap();
    let first = doc_read(path.clone(), None).unwrap().unwrap();
    assert_eq!(first.content, "first");
    assert!(first.revision.is_some());
    assert!(
        doc_read(path.clone(), first.revision.clone())
            .unwrap()
            .is_none()
    );
    std::fs::write(&file, "second").unwrap();
    let second = doc_read(path.clone(), first.revision).unwrap().unwrap();
    assert_eq!(second.content, "second");
    std::fs::remove_file(&file).unwrap();
    assert!(doc_read(path.clone(), second.revision.clone()).is_err());
    std::fs::write(&file, "third!").unwrap();
    // An unconditional check also covers filesystems with coarse timestamps.
    assert_eq!(doc_read(path, None).unwrap().unwrap().content, "third!");
}

#[cfg(unix)]
#[test]
fn doc_read_detects_atomic_replacement_with_same_length_and_mtime() {
    let dir = TempSeedDir::new("doc_replace");
    let file = dir.0.join("note.md");
    let path = file.display().to_string();
    std::fs::write(&file, "old").unwrap();
    let first = doc_read(path.clone(), None).unwrap().unwrap();
    let replacement = dir.0.join("external.md");
    std::fs::write(&replacement, "new").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&replacement)
        .unwrap()
        .set_modified(file.metadata().unwrap().modified().unwrap())
        .unwrap();
    std::fs::rename(replacement, file).unwrap();
    assert_eq!(
        doc_read(path, first.revision).unwrap().unwrap().content,
        "new"
    );
}

#[test]
fn cleanup_temp_docs_removes_expired_files_and_keeps_fresh_ones() {
    let dir = TempSeedDir::new("tmp_docs_cleanup");
    let docs = temp_docs_dir(&dir.0);
    std::fs::create_dir_all(&docs).expect("create tmp docs dir");
    let stale = docs.join("draft-old.md");
    std::fs::write(&stale, "# Old").expect("write stale");
    // Zero TTL removes everything immediately; large TTL keeps fresh files.
    assert_eq!(
        cleanup_temp_docs(&dir.0, std::time::Duration::from_secs(3600)),
        0
    );
    assert!(stale.exists());
    assert_eq!(cleanup_temp_docs(&dir.0, std::time::Duration::ZERO), 1);
    assert!(!stale.exists());
}

#[test]
fn subagent_cancel_path_sanitizes_session_stem() {
    let base = PathBuf::from("/tmp/nabla-data");
    let path = subagent_cancel_path(&base, "/foo/bar/abc-123_def.jsonl").expect("valid stem");
    assert_eq!(
        path,
        PathBuf::from("/tmp/nabla-data/subagents/cancel/abc-123_def.cancel")
    );
    assert!(subagent_cancel_path(&base, "   ").is_err());
}

impl Drop for TempSeedDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn seed_default_workspace_creates_home_when_the_store_is_empty() {
    let fixture = TempSeedDir::new("empty");
    let store = fixture.store();
    assert!(store.list_workspaces().expect("list").is_empty());

    let seeded = seed_default_workspace(&store, &fixture.home()).expect("seed");

    assert!(seeded, "an empty store must be seeded");
    let all = store.list_workspaces().expect("list");
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].path, fixture.home().to_string_lossy());
    assert_eq!(all[0].name, "home", "the name derives from the path");
}

#[test]
fn seed_default_workspace_leaves_a_populated_store_untouched() {
    let fixture = TempSeedDir::new("populated");
    let store = fixture.store();
    store
        .add_workspace("/tmp/existing-project", None)
        .expect("add");

    let seeded = seed_default_workspace(&store, &fixture.home()).expect("seed");

    assert!(!seeded, "a populated store must not be seeded");
    let all = store.list_workspaces().expect("list");
    assert_eq!(all.len(), 1, "no extra row may be added");
    assert_eq!(all[0].path, "/tmp/existing-project");
}

#[test]
fn seed_default_workspace_is_idempotent_across_launches() {
    let fixture = TempSeedDir::new("idempotent");
    let store = fixture.store();

    assert!(seed_default_workspace(&store, &fixture.home()).expect("first seed"));
    assert!(!seed_default_workspace(&store, &fixture.home()).expect("second seed"));

    let all = store.list_workspaces().expect("list");
    assert_eq!(all.len(), 1, "the UNIQUE path constraint still holds");
    assert_eq!(all[0].path, fixture.home().to_string_lossy());
}

// ── persisted provider status (S5 of `providers-pane-refinements.md`) ──────

fn auth_status(provider: &str, state: cli::AuthState, credential: bool) -> PiAuthStatus {
    PiAuthStatus {
        provider: provider.to_string(),
        state,
        credential,
    }
}

// S5: every probe answer is stored under the contract's state spelling, with
// the credential as a bool, so the next launch paints from the database
// instead of booting the CLI first.
#[test]
fn persist_provider_statuses_records_every_probe_result() {
    let fixture = TempSeedDir::new("persist_status");
    let store = fixture.store();
    let statuses = vec![
        auth_status("openai-codex", cli::AuthState::Ready, true),
        auth_status("anthropic", cli::AuthState::NotReady, false),
        auth_status("google", cli::AuthState::Invalid, false),
        auth_status("openai", cli::AuthState::Unknown, false),
    ];

    persist_provider_statuses(&store, &statuses);

    let rows = cached_provider_statuses_for(&store).expect("read the cache");
    let providers: Vec<&str> = rows.iter().map(|row| row.provider.as_str()).collect();
    assert_eq!(
        providers,
        vec!["anthropic", "google", "openai", "openai-codex"],
        "one row per probed provider, ordered by provider id"
    );
    let row = |provider: &str| {
        rows.iter()
            .find(|row| row.provider == provider)
            .expect("a row for every probed provider")
    };
    assert_eq!(row("openai-codex").state, "ready");
    assert!(row("openai-codex").credential);
    assert_eq!(row("anthropic").state, "not_ready");
    assert!(!row("anthropic").credential);
    assert_eq!(row("google").state, "invalid");
    assert_eq!(row("openai").state, "unknown");
    for row in &rows {
        assert!(
            row.checked_at.contains('T') && row.checked_at.ends_with('Z'),
            "checked_at is the store's ISO-8601 shape, got {:?}",
            row.checked_at
        );
    }
}

// S5: persistence is a side effect of the probe, so a write that fails must
// never turn a good probe answer into an error the pane has to handle.
#[test]
fn persist_provider_statuses_ignores_a_failed_write() {
    let fixture = TempSeedDir::new("persist_status_failure");
    let store = fixture.store();
    // Break the cache table behind the store's back: the only possible
    // outcome of the write is an error, which is exactly the best-effort path.
    {
        let conn = rusqlite::Connection::open(fixture.0.join("nabla.db")).expect("raw conn");
        conn.execute_batch("DROP TABLE provider_status;")
            .expect("drop the cache table");
    }

    persist_provider_statuses(
        &store,
        &[auth_status("openai", cli::AuthState::Ready, true)],
    );

    // No panic: the answer still reaches the UI, the cache just misses. The
    // read is the caller that asks for the cache and hears about it.
    assert!(
        cached_provider_statuses_for(&store).is_err(),
        "a broken cache is reported to the read, never to the probe"
    );
}

#[test]
fn session_file_stem_is_workspace_scoped_and_unique_per_start() {
    assert_eq!(session_file_stem(7, 1_700_000_000_123), "7-1700000000123");
    assert_eq!(session_file_stem(7, 1_700_000_000_124), "7-1700000000124");
    assert_ne!(
        session_file_stem(7, 1_700_000_000_123),
        session_file_stem(8, 1_700_000_000_123)
    );
}

#[test]
fn startup_failure_message_names_the_outcome_and_the_captured_stderr() {
    let timeout = startup_failure_message(crate::process::StartupOutcome::Timeout, "");
    assert!(timeout.contains("timeout"), "got: {timeout}");
    let crashed = startup_failure_message(crate::process::StartupOutcome::Crashed, "boom");
    assert!(crashed.contains("crash"), "got: {crashed}");
    assert!(crashed.contains("boom"), "got: {crashed}");
    let silent = startup_failure_message(crate::process::StartupOutcome::Aborted, "");
    assert!(!silent.is_empty());
}

// S4 of `pi-cli-bridge.md`: the account probe is exactly the documented
// invoke, and its subcommand is one the bridge's allowlist admits.
#[test]
fn auth_check_args_match_the_documented_invocation() {
    assert_eq!(
        crate::cli::auth_check_args("nan"),
        vec![
            "auth".to_string(),
            "check".to_string(),
            "--provider".to_string(),
            "nan".to_string(),
            "--json".to_string(),
        ]
    );
    assert!(
        crate::cli::ALLOWED_SUBCOMMANDS.contains(&"auth"),
        "the probe can only reach pi through the allowlist"
    );
}

// S7: the selector lists exactly the models of pi's NaN provider, in the
// order the provider declares them. The ids are the ones pi is spawned with.
#[test]
fn list_models_returns_the_eleven_nan_provider_models_in_order() {
    let models = list_models().expect("list models");
    let pairs: Vec<(&str, &str)> = models
        .iter()
        .map(|model| (model.id.as_str(), model.name.as_str()))
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("mimo-v2.6-flash", "MiMo V2.6 Flash (NaN)"),
            ("glm5.3-flash", "GLM 5.3 Flash (NaN)"),
            ("gemma4", "Gemma4 (NaN)"),
            ("qwen3.6", "qwen3.6 (NaN)"),
            ("qwen3.8-flash", "Qwen 3.8 Flash (NaN)"),
            ("deepseek-v4-flash", "deepseek (NaN)"),
            ("hy4", "Hy4 (NaN)"),
            ("deepseek-v4-pro", "DeepSeek V4 Pro (NaN)"),
            ("glm5.3", "GLM 5.3 (NaN)"),
            ("qwen3.8-max", "Qwen 3.8 Max (NaN)"),
            ("kimi-k3.1-pro", "Kimi K3.1 Pro (NaN)"),
        ]
    );
}

// S7 contract shape: `{ id, name }`, exactly two string fields.
#[test]
fn model_info_serializes_as_id_and_name() {
    let json = serde_json::to_value(ModelInfo {
        id: "glm5.3".to_string(),
        name: "GLM 5.3 (NaN)".to_string(),
    })
    .expect("serialize");
    assert_eq!(json["id"], serde_json::json!("glm5.3"));
    assert_eq!(json["name"], serde_json::json!("GLM 5.3 (NaN)"));
    let round_tripped: ModelInfo = serde_json::from_value(json).expect("deserialize");
    assert_eq!(round_tripped.id, "glm5.3");
    assert_eq!(round_tripped.name, "GLM 5.3 (NaN)");
}

// S8: the mutating workspace commands answer with the row they changed, so
// the UI never has to guess what the update produced.
#[test]
fn workspace_by_id_returns_the_changed_row_and_names_unknown_ids() {
    let fixture = TempSeedDir::new("workspace_by_id");
    let store = fixture.store();
    let workspace = store
        .add_workspace("/tmp/proj-a", None)
        .expect("add workspace");

    store.set_workspace_pinned(workspace.id, true).expect("pin");
    let pinned = workspace_by_id(&store, workspace.id).expect("pinned row");
    assert!(pinned.pinned, "the answer carries the new pin state");

    store.touch_workspace(workspace.id).expect("touch");
    let touched = workspace_by_id(&store, workspace.id).expect("touched row");
    assert!(
        touched.last_used_at.is_some(),
        "the answer carries the new last use, got {:?}",
        touched.last_used_at
    );

    let unknown = workspace_by_id(&store, 9999);
    assert_eq!(unknown, Err("unknown workspace: 9999".to_string()));
}

// S2 of `settings-dialog.md`: the dialog shows the preferences path, so it
// must be absolute and name the same file the settings commands use.
#[test]
fn config_file_path_is_absolute_and_names_the_settings_file() {
    let fixture = TempSeedDir::new("config_path");
    let config_dir = fixture.0.join("config");

    let resolved = config_file_path_for(&config_dir).expect("absolute config dir");

    assert!(Path::new(&resolved).is_absolute(), "got: {resolved}");
    assert!(
        resolved.ends_with("settings.json"),
        "the path must name the settings file, got: {resolved}"
    );
    // One resolver: the path shown is the path the commands read and write.
    assert_eq!(resolved, settings_file(&config_dir).to_string_lossy());
    // A relative config dir would display a path the app cannot open.
    assert!(config_file_path_for(Path::new("relative/config")).is_err());
}

// S2: opening the file must never hand the opener a missing path, and it
// must never rewrite preferences the human already has.
#[test]
fn ensure_config_file_writes_defaults_once_and_keeps_an_existing_file() {
    let fixture = TempSeedDir::new("ensure_config");
    let path = fixture.0.join("config").join("settings.json");
    assert!(!path.exists(), "the fixture starts without a settings file");

    ensure_config_file(&path).expect("create the settings file");
    assert!(path.is_file(), "the file must exist for the opener");
    assert_eq!(settings::load(&path).expect("load"), Settings::default());

    // An existing file wins: the defaults are written once, never over it.
    let custom = Settings {
        theme: "light".to_string(),
        ..Settings::default()
    };
    settings::save(&path, &custom).expect("save custom settings");
    ensure_config_file(&path).expect("keep the existing file");
    assert_eq!(settings::load(&path).expect("load"), custom);
}

// ── permission modes (S1/S2 of `permission-modes.md`) ───────────────────

/// The mode the loaded gate would read on its next tool call.
fn projected_mode(data_dir: &Path) -> String {
    let raw = std::fs::read_to_string(settings::permissions_projection_path(data_dir))
        .expect("read the projection");
    serde_json::from_str::<serde_json::Value>(&raw).expect("projection json")["mode"]
        .as_str()
        .expect("mode is a string")
        .to_string()
}

// S2/L4: setting the mode persists it in `settings.json` AND rewrites the
// projection the loaded gate reads on every tool call. The second half is
// what makes a change reach a live session instead of the next spawn.
#[test]
fn set_permission_mode_persists_and_projects() {
    let fixture = SessionFixture::new("permission_mode");
    let config_dir = fixture.config_dir();
    let data_dir = fixture.path("data");
    assert_eq!(
        permission_mode_for(&config_dir).expect("read"),
        "write",
        "S6: write is the default before anything is written"
    );

    assert_eq!(
        set_permission_mode_for(&config_dir, &data_dir, "read").expect("set read"),
        "read",
        "the command answers what the file now holds"
    );
    assert_eq!(permission_mode_for(&config_dir).expect("read"), "read");
    assert_eq!(
        settings::load(&settings_file(&config_dir))
            .expect("load")
            .permission_mode,
        "read"
    );
    assert_eq!(projected_mode(&data_dir), "read");

    // The switch of a LIVE session: the very next call reads the new file.
    assert_eq!(
        set_permission_mode_for(&config_dir, &data_dir, "yolo").expect("set yolo"),
        "yolo"
    );
    assert_eq!(projected_mode(&data_dir), "yolo");
}

// S1/S2: a word that is not one of the three is rejected before anything is
// written — guessing here would pick a permission level for the human — and
// a rejected change leaves both files exactly as they were.
#[test]
fn set_permission_mode_rejects_an_unknown_word_and_writes_nothing() {
    let fixture = SessionFixture::new("permission_mode_bad");
    let config_dir = fixture.config_dir();
    let data_dir = fixture.path("data");
    set_permission_mode_for(&config_dir, &data_dir, "read").expect("set read");
    let settings_before = std::fs::read_to_string(settings_file(&config_dir)).expect("settings");

    for bad in ["", "lectura", "yolo!", "read mode"] {
        let err = set_permission_mode_for(&config_dir, &data_dir, bad).expect_err("reject");
        assert!(
            err.contains("unknown permission mode"),
            "{bad:?} must be rejected with a reason: {err}"
        );
    }

    assert_eq!(
        std::fs::read_to_string(settings_file(&config_dir)).expect("settings"),
        settings_before,
        "a rejected mode rewrites nothing"
    );
    assert_eq!(projected_mode(&data_dir), "read");
}

// L4: the projection is refreshed from the file at boot, and a settings file
// that does not parse leaves the fail-safe `write` behind instead of an older,
// possibly permissive projection.
#[test]
fn sync_permission_projection_falls_back_to_write_when_settings_are_broken() {
    let fixture = SessionFixture::new("permission_sync");
    let config_dir = fixture.config_dir();
    let data_dir = fixture.path("data");
    std::fs::create_dir_all(&config_dir).expect("create config dir");
    // A previous run left yolo behind; the file is now unreadable.
    settings::write_permission_projection(&data_dir, PermissionMode::Yolo, "dark")
        .expect("seed projection");
    std::fs::write(settings_file(&config_dir), "{ not json").expect("write broken settings");

    assert!(
        sync_permission_projection(&config_dir, &data_dir).is_err(),
        "a broken settings file is reported, not hidden"
    );
    assert_eq!(
        projected_mode(&data_dir),
        "write",
        "a broken file must never leave the agent uncaged"
    );
}

// L4: booting from a real file projects the mode it holds, so the first tool
// call of the first session already obeys the human's choice.
#[test]
fn sync_permission_projection_reads_the_stored_mode() {
    let fixture = SessionFixture::new("permission_sync_ok");
    let config_dir = fixture.config_dir();
    let data_dir = fixture.path("data");
    settings::save(
        &settings_file(&config_dir),
        &Settings {
            permission_mode: "read".to_string(),
            ..Settings::default()
        },
    )
    .expect("save settings");

    assert_eq!(
        sync_permission_projection(&config_dir, &data_dir).expect("project"),
        PermissionMode::Read
    );
    assert_eq!(projected_mode(&data_dir), "read");
}

// ── providers (S1-S4 of `providers-pane.md`) ────────────────────────────

// S3: the commands resolve pi's own file from the home directory Tauri hands
// the state, so reading and writing never diverge.
#[test]
fn models_file_is_pis_own_models_json_under_the_home_dir() {
    let home = Path::new("/home/tester");
    assert_eq!(
        models_file(home),
        PathBuf::from("/home/tester/.pi/agent/models.json")
    );
}

// ── session lifecycle (S1, S3, S5) ──────────────────────────────────────

/// A scripted stand-in for pi: records its argv once, answers the readiness
/// probe, then reads stdin until it is closed. No real pi, no network.
// The fake child of the lifecycle tests. It records its argv, its attempt
// count and every line of its stdin, and answers the requests the composer
// features send (`get_available_thinking_levels`, `get_commands`,
// `set_thinking_level`, `set_model`) with pi's own documented payloads, plus a
// generic success for anything else. `sh` on purpose: no dependency, and the tests
// assert on real bytes rather than on a mock.
const FAKE_SESSION_PI: &str = r#"#!/bin/sh
printf '%s\n' "$@" >> '@ARGS@'
printf 'attempt\n' >> '@ATTEMPTS@'
printf '%s\n' '{"type":"response","id":"__startup_probe__","command":"get_state","success":true,"data":{}}'
while IFS= read -r line; do
  printf '%s\n' "$line" >> '@LINES@'
  id=`printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p'`
  case "$line" in
    *'"type":"get_available_thinking_levels"'*)
      printf '%s\n' "{\"type\":\"response\",\"id\":\"$id\",\"command\":\"get_available_thinking_levels\",\"success\":true,\"data\":{\"levels\":[\"off\",\"minimal\",\"low\",\"medium\",\"high\"]}}" ;;
    *'"type":"get_commands"'*)
      printf '%s\n' "{\"type\":\"response\",\"id\":\"$id\",\"command\":\"get_commands\",\"success\":true,\"data\":{\"commands\":[{\"name\":\"fix-tests\",\"description\":\"Fix failing tests\",\"source\":\"prompt\",\"sourceInfo\":{\"path\":\"/w/fix-tests.md\"}},{\"name\":\"skill:commit\",\"source\":\"skill\"}]}}" ;;
    *'"type":"set_thinking_level"'*)
      printf '%s\n' "{\"type\":\"response\",\"id\":\"$id\",\"command\":\"set_thinking_level\",\"success\":true}" ;;
    *'"type":"set_model"'*)
      printf '%s\n' "{\"type\":\"response\",\"id\":\"$id\",\"command\":\"set_model\",\"success\":true,\"data\":{\"provider\":\"anthropic\",\"id\":\"claude-sonnet-4-5\",\"name\":\"Claude Sonnet 4.5\",\"api\":\"anthropic-messages\",\"contextWindow\":200000}}" ;;
    *)
      printf '%s\n' "{\"type\":\"response\",\"id\":\"$id\",\"success\":true,\"data\":{}}" ;;
  esac
done
"#;

/// A minimal ACP agent that accepts the handshake and every
/// `session/set_model`, recording the wire model it was asked for. It is
/// what proves that reuse applies the session's persisted pair.
const FAKE_ACP_PI: &str = r#"#!/bin/sh
while IFS= read -r line; do
  id=`printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p'`
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
    *'"method":"session/new"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"s1"}}\n' "$id" ;;
    *'"method":"session/set_model"'*)
      model=`printf '%s' "$line" | sed -n 's/.*"modelId":"\([^"]*\)".*/\1/p'`
      printf '%s\n' "$model" >> '@MODELS@'
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
    *) printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
  esac
done
"#;

/// A fake pi that answers the startup readiness probe and then reports its
/// own model on `get_state`, which is what the image-capability preflight
/// reads. `@INPUT@` is the model's `input` array as pi would send it, so one
/// script covers a vision model and a text-only one. Every other request is
/// accepted, and the model's prompt is recorded on stdin like any other.
const FAKE_IMAGE_PI: &str = r#"#!/bin/sh
printf '%s\n' "$@" >> '@ARGS@'
printf 'attempt\n' >> '@ATTEMPTS@'
printf '%s\n' '{"type":"response","id":"__startup_probe__","command":"get_state","success":true,"data":{}}'
while IFS= read -r line; do
  printf '%s\n' "$line" >> '@LINES@'
  id=`printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p'`
  case "$line" in
    *'"type":"get_state"'*)
      printf '%s\n' "{\"type\":\"response\",\"id\":\"$id\",\"command\":\"get_state\",\"success\":true,\"data\":{\"model\":{\"provider\":\"nan\",\"id\":\"vision\",\"name\":\"Vision\",\"input\":@INPUT@}}}" ;;
    *)
      printf '%s\n' "{\"type\":\"response\",\"id\":\"$id\",\"command\":\"prompt\",\"success\":true,\"data\":{\"disposition\":\"started\"}}" ;;
  esac
done
"#;

/// A fake pi for the on-demand command probe: it records that it started and
/// its argv, creates the session file it was told to write (what pi itself
/// does), answers the startup probe, and answers `get_commands` after
/// `@DELAY@` whole seconds. Creating the scratch file is what makes the
/// "nothing survives the probe" assertions mean something.
const FAKE_PROBE_PI: &str = r#"#!/bin/sh
printf '%s\n' "$@" >> '@ARGS@'
printf 'attempt\n' >> '@ATTEMPTS@'
session=""
prev=""
for arg in "$@"; do
  if [ "$prev" = "--session" ]; then session="$arg"; fi
  prev="$arg"
done
if [ -n "$session" ]; then : > "$session"; fi
printf '%s\n' '{"type":"response","id":"__startup_probe__","command":"get_state","success":true,"data":{}}'
while IFS= read -r line; do
  printf '%s\n' "$line" >> '@LINES@'
  id=`printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p'`
  case "$line" in
    *'"type":"get_commands"'*)
      sleep @DELAY@
      printf '%s\n' "{\"type\":\"response\",\"id\":\"$id\",\"command\":\"get_commands\",\"success\":true,\"data\":{\"commands\":[{\"name\":\"fix-tests\",\"description\":\"Fix failing tests\",\"source\":\"prompt\",\"sourceInfo\":{\"path\":\"/w/fix-tests.md\"}},{\"name\":\"skill:commit\",\"source\":\"skill\"}]}}" ;;
    *)
      printf '%s\n' "{\"type\":\"response\",\"id\":\"$id\",\"success\":true,\"data\":{}}" ;;
  esac
done
"#;

/// A fake pi that dies before it is ever ready: the child a probe has to
/// survive without an error.
const FAKE_DEAD_PI: &str = r#"#!/bin/sh
printf 'attempt\n' >> '@ATTEMPTS@'
exit 1
"#;

/// Scratch fixture of the lifecycle tests, entirely in the system temp dir
/// and removed on drop: the SQLite store, a config dir for settings.json,
/// a workspace directory to spawn pi in, and the session files themselves.
struct SessionFixture {
    dir: std::path::PathBuf,
    store: Store,
    workspace_id: i64,
}

impl SessionFixture {
    fn new(tag: &str) -> SessionFixture {
        let mut dir = std::env::temp_dir();
        dir.push(format!(
            "nabla_session_{}_{}_{tag}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let workspace = dir.join("workspace");
        std::fs::create_dir_all(&workspace).expect("create fixture dirs");
        let store = Store::open(&dir.join("nabla.db")).expect("open store");
        let workspace_id = store
            .add_workspace(&workspace.to_string_lossy(), None)
            .expect("add workspace")
            .id;
        SessionFixture {
            dir,
            store,
            workspace_id,
        }
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.dir.join(name)
    }

    fn config_dir(&self) -> std::path::PathBuf {
        self.dir.join("config")
    }

    /// Writes settings.json pointing pi at the given binary, so no test
    /// ever needs a real pi on PATH.
    fn write_settings(&self, pi_binary: &Path) {
        let settings = Settings {
            pi_binary: pi_binary.to_string_lossy().to_string(),
            ..Settings::default()
        };
        settings::save(&settings_file(&self.config_dir()), &settings).expect("save settings");
    }

    /// Indexes one session row pointing at `name` inside the fixture dir and,
    /// when asked, creates that file first: the row is the runtime key (S1).
    fn add_session(&self, name: &str, file_exists: bool, content: &str) -> SessionRow {
        let path = self.path(name);
        if file_exists {
            std::fs::write(&path, content).expect("write session file");
        }
        self.store
            .upsert_session(&SessionNew {
                workspace_id: self.workspace_id,
                pi_session_path: path.to_string_lossy().to_string(),
                title: None,
                model: None,
                started_at: "2026-11-14T10:00:00Z".to_string(),
                updated_at: "2026-11-14T10:00:00Z".to_string(),
            })
            .expect("index session")
    }

    #[cfg(unix)]
    fn write_fake_pi(&self, name: &str) -> std::path::PathBuf {
        let path = self.path(name);
        let body = FAKE_SESSION_PI
            .replace("@ARGS@", &path.with_extension("args").display().to_string())
            .replace("@ATTEMPTS@", &self.path("attempts").display().to_string())
            .replace(
                "@LINES@",
                &path.with_extension("lines").display().to_string(),
            );
        self.write_script(name, &body)
    }

    /// A fake pi that reports a model on `get_state`: `input` is the `input`
    /// array pi sends, so `["text","image"]` and `["text"]` are the two
    /// capability answers the preflight has to tell apart.
    #[cfg(unix)]
    fn write_image_pi(&self, name: &str, input: &str) -> std::path::PathBuf {
        let path = self.path(name);
        // The model's `input` array is inside a shell double-quoted string, so
        // its own quotes are escaped before insertion.
        let input = input.replace('"', "\\\"");
        let body = FAKE_IMAGE_PI
            .replace("@ARGS@", &path.with_extension("args").display().to_string())
            .replace("@ATTEMPTS@", &self.path("attempts").display().to_string())
            .replace(
                "@LINES@",
                &path.with_extension("lines").display().to_string(),
            )
            .replace("@INPUT@", &input);
        self.write_script(name, &body)
    }

    /// Writes one executable stand-in script. Every fake pi goes through here,
    /// so the permission that makes it runnable is set once.
    #[cfg(unix)]
    fn write_script(&self, name: &str, body: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = self.path(name);
        std::fs::write(&path, body).expect("write fake pi");
        let mut perms = std::fs::metadata(&path)
            .expect("stat fake pi")
            .permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).expect("chmod fake pi");
        path
    }

    /// A fake pi for the command probe: answers `get_commands` after
    /// `delay_secs` seconds, and creates the session file it was given.
    #[cfg(unix)]
    fn write_probe_pi(&self, name: &str, delay_secs: u64) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = self.path(name);
        let body = FAKE_PROBE_PI
            .replace("@ARGS@", &path.with_extension("args").display().to_string())
            .replace("@ATTEMPTS@", &self.path("attempts").display().to_string())
            .replace(
                "@LINES@",
                &path.with_extension("lines").display().to_string(),
            )
            .replace("@DELAY@", &delay_secs.to_string());
        std::fs::write(&path, body).expect("write probe pi");
        let mut perms = std::fs::metadata(&path)
            .expect("stat probe pi")
            .permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).expect("chmod probe pi");
        path
    }

    /// A fake pi that dies before readiness, for the degraded probe path.
    #[cfg(unix)]
    fn write_dead_pi(&self, name: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = self.path(name);
        let body = FAKE_DEAD_PI.replace("@ATTEMPTS@", &self.path("attempts").display().to_string());
        std::fs::write(&path, body).expect("write dead pi");
        let mut perms = std::fs::metadata(&path)
            .expect("stat dead pi")
            .permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).expect("chmod dead pi");
        path
    }

    /// Where a probe of this fixture's workspace leaves its scratch file.
    fn probe_scratch(&self) -> std::path::PathBuf {
        self.dir
            .join(SESSIONS_DIR)
            .join(probe_file_name(self.workspace_id))
    }
}

impl Drop for SessionFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Runs one async core helper to completion. `open_session_core` is `async`
/// so a spawn cannot block the IPC thread; what the tests assert about it is
/// unchanged, so they only need a way to wait for it.
fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tauri::async_runtime::block_on(future)
}

/// Short timeouts so lifecycle tests never wait out real minutes.
fn lifecycle_timeouts() -> crate::process::Timeouts {
    crate::process::Timeouts {
        ready: Duration::from_secs(5),
        probe_interval: Duration::from_millis(50),
        stop_grace: Duration::from_millis(800),
        kill_grace: Duration::from_millis(400),
        response: Duration::from_secs(5),
        abort_grace: Duration::from_millis(600),
    }
}

/// A manager with a sink that throws events away: these tests assert on the
/// registry and the argv the child actually received.
fn lifecycle_runtime() -> ProcessManager {
    let sink: crate::process::EventSink = Arc::new(|_, _| {});
    ProcessManager::with_timeouts(sink, lifecycle_timeouts())
}

/// Every complete line the fake child received on stdin, bounded by a
/// deadline because it is written by the child's own process.
#[cfg(unix)]
fn recorded_stdin(fixture: &SessionFixture, name: &str) -> Vec<String> {
    let path = fixture.path(name).with_extension("lines");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(raw) = std::fs::read_to_string(&path) {
            let lines: Vec<String> = raw.lines().map(|line| line.to_string()).collect();
            // The startup probe is the first line; a real request is what the
            // caller is waiting for.
            if lines.iter().any(|line| !line.contains("__startup_probe__")) {
                return lines;
            }
        }
        assert!(
            Instant::now() < deadline,
            "fake pi never received a request at {}",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A gate that already reported success: the lifecycle tests are about the
/// spawn, not about waiting for the boot-time registration.
fn registered_gate() -> Arc<RegistrationGate> {
    let gate = Arc::new(RegistrationGate::new());
    gate.complete(RegistrationOutcome::Registered);
    gate
}

fn process_attempts(fixture: &SessionFixture) -> usize {
    std::fs::read_to_string(fixture.path("attempts"))
        .map(|raw| raw.lines().count())
        .unwrap_or(0)
}

/// Arguments the fake pi recorded, waiting briefly because the writer is the
/// child process, not the test thread.
#[cfg(unix)]
fn recorded_argv(fixture: &SessionFixture, script_name: &str) -> Vec<String> {
    let log = fixture.path(script_name).with_extension("args");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(raw) = std::fs::read_to_string(&log)
            && !raw.trim().is_empty()
        {
            return raw.lines().map(|line| line.to_string()).collect();
        }
        assert!(
            Instant::now() < deadline,
            "fake pi never recorded its arguments at {}",
            log.display()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

// ── creating a session without waiting for pi ──────────────────────────

/// Records the lifecycle transitions a spawn reports, so a test can assert
/// what the webview would have received through the event bridge.
fn recording_runtime() -> (ProcessManager, Arc<Mutex<Vec<RuntimeStatus>>>) {
    let seen: Arc<Mutex<Vec<RuntimeStatus>>> = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&seen);
    let sink: crate::process::EventSink = Arc::new(move |_, event| {
        if let AgentEvent::ProcessStatus { status, .. } = event {
            recorded.lock().expect("record status").push(*status);
        }
    });
    (
        ProcessManager::with_timeouts(sink, lifecycle_timeouts()),
        seen,
    )
}

mod composer;
mod deletion;
mod history;
mod mcp_config;
mod model_change;
mod model_selection;
mod opening;
mod probes;
mod prompts;
use prompts::image_paths;
mod subagents;
mod suggestions;
