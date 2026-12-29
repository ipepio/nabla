mod acp;
mod agents;
mod cli;
mod commands;
mod docx_export;
// The embedded browser: one child webview per view, added to the main window.
mod embed;
mod event_bridge;
// Universal composer file input & shared document/archive inspection helpers.
mod file_input;
mod file_revision;
// The composer's image input: format sniffing, base64 and the per-turn bounds
// (`odd/tasks/composer-image-input.md`).
mod image_input;
mod mcp;
// Persistent agent memory (`<data_dir>/memory.db`, Engram pattern).
mod memory;
// The composer's PDF input: local `pdftotext` extraction, page by page, bounded
// (`odd/tasks/composer-tools-pdf.md`).
mod pdf_input;
// The other end of MCP: a local server pi connects to in order to drive the
// embedded webview (`webview-control.md`).
mod mcp_server;
mod pi_runtime;
mod privilege;
mod process;
mod providers;
mod remote;
mod requests;
mod rpc;
mod settings;
mod shell;
#[cfg(desktop)]
mod single_instance;
mod skills;
mod store;
mod suggest_next_prompt;
mod tasks;
mod updater;
mod usage;
// Embedded local CPU voice models & downloader (TTS/STT).
mod voice;
// `web_search`: the agent's web search, backed by a SearXNG instance the human
// configures or, failing that, by any public one (`web-search.md`).
mod websearch;
mod workspace;
mod worktrees;
// `zoom`: the range of the UI's own zoom and the command that applies it to the
// main webview (the chords and the step live in `src/lib/zoom.ts`).
mod zoom;

use std::sync::Arc;

use tauri::{Emitter, Manager};

use commands::{AgentEventEnvelope, AppState};
use process::ProcessManager;
use rpc::AgentEvent;
use store::Store;

pub use mcp_server::STDIO_BRIDGE_FLAG as MCP_STDIO_BRIDGE_FLAG;
pub use mcp_server::run_stdio_bridge as run_mcp_stdio_bridge;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        // Native folder picker for the workspace add flow (S9).
        .plugin(tauri_plugin_dialog::init())
        // Native OS notifications with Nabla's own app icon.
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            // Directories are resolved once at startup: Tauri maps them to the
            // platform-specific locations, so no path is hardcoded here.
            let config_dir = app.path().app_config_dir()?;
            let data_dir = app.path().app_data_dir()?;
            // SQLite creates the file but not its parent directory.
            std::fs::create_dir_all(&data_dir)?;
            // S1/S2 of `agent-question-bridge.md`: the first-party question
            // extension is written from the source embedded in this binary, so
            // `-e` always points at a file that matches this build. Not fatal:
            // without it sessions run the same, only without the three ask tools.
            let ask_extension = match process::materialize_ask_extension(&data_dir) {
                Ok(path) => Some(path),
                Err(err) => {
                    eprintln!("could not materialize the question extension: {err}");
                    None
                }
            };
            // M2 of `permission-modes.md`: the permission gate is written the same
            // way, from the source embedded in this binary. Not fatal either, but
            // this is the one failure that must be loud: without the gate every
            // tool call of every session runs UNGATED (no blocking, no asking).
            let permissions_extension = match process::materialize_permissions_extension(&data_dir)
            {
                Ok(path) => Some(path),
                Err(err) => {
                    eprintln!(
                        "could not materialize the permission gate: {err} — every session's \
                         tools will run WITHOUT any permission check"
                    );
                    None
                }
            };
            // H2 of `subagent-helpers.md`: the delegation helpers are written the
            // same way. Not fatal: without them a session simply cannot delegate.
            // S3 of `agent-profiles.md`: writing them here does not load them —
            // every spawn asks `agents.json` whether the human opened the gate, so
            // the switch only has to be on when the NEXT session starts.
            let subagents_extension = match process::materialize_subagents_extension(&data_dir) {
                Ok(path) => Some(path),
                Err(err) => {
                    eprintln!("could not materialize the subagent helpers: {err}");
                    None
                }
            };
            // L4 of `permission-modes.md`: the gate reads the current mode from
            // `<data_dir>/permissions.json` on every tool call, so the projection
            // has to exist before the first child does. A failure is not fatal —
            // the gate falls back to `write` when it cannot read — but it is said.
            if let Err(err) = commands::sync_permission_projection(&config_dir, &data_dir) {
                eprintln!("could not write the permission projection: {err}");
            }
            commands::clear_stale_recall(&data_dir);
            if let Err(err) = commands::sync_compaction_projection(&config_dir, &data_dir) {
                eprintln!("could not write the compaction-model projection: {err}");
            }
            let store = Store::open(&data_dir.join("nabla.db"))?;
            // S9: the first launch seeds the user's home directory as the default
            // workspace. `app.path()` is Tauri's resolver; `std::env::home_dir`
            // is deprecated and platform-dependent.
            let home = app.path().home_dir()?;
            if let Ok(resource_dir) = app.path().resource_dir() {
                pi_runtime::init_resource_dir(resource_dir);
            }
            // Isolate pi's models, auth, settings and MCP config inside Nabla's
            // own data directory (`PI_CODING_AGENT_DIR`), never sharing `~/.pi/agent/`.
            let pi_agent_dir = pi_runtime::default_agent_dir(&data_dir);
            let _ = std::fs::create_dir_all(&pi_agent_dir);
            pi_runtime::init_agent_dir(pi_agent_dir.clone());
            commands::seed_default_workspace(&store, &home)?;
            // One supervisor for every pi child (S3). Its sink is the only
            // bridge from a pi process to the webview (S6): each event leaves
            // as `agent-event` with the camelCase `{ sessionId, event }`
            // envelope the TS contracts mirror (R4).
            app.manage(privilege::chat::Pending::default());
            app.manage(commands::forks::Jobs::default());
            requests::install(app.handle());
            let handle = app.handle().clone();
            let events = nabla_remote::Events::default();
            let remote_events = events.clone();
            let bridge = event_bridge::batched(Arc::new(move |session_id: &str, event: &AgentEvent| {
                    // The on-demand command probe is a child, not a session (its
                    // runtime key carries the reserved `probe:` prefix). Its
                    // lifecycle frames would reach the store as an unknown id and
                    // land in the drawer's live list, so they stop here.
                    if commands::is_probe_key(session_id) {
                        return;
                    }
                    requests::observe(&handle, session_id, event);
                    let envelope = AgentEventEnvelope { session_id, event };
                    let _ = handle.emit("agent-event", envelope);
                    if remote_events.has_listeners() && let Some(update) = event_bridge::remote_projection(event) {
                        remote_events.publish(session_id, update);
                    }
                }));
            let runtime = ProcessManager::new(bridge.clone());
            // Every child this app spawns is loaded with that extension (S2).
            let runtime = match ask_extension {
                Some(path) => runtime.with_ask_extension(path),
                None => runtime,
            };
            // ... and with the permission gate, plus the absolute data dir it
            // reads its projection from (M2, L4). The MODE is never forwarded:
            // an environment is fixed at spawn time, so it could not change
            // without restarting the session.
            let runtime = match permissions_extension {
                Some(path) => runtime.with_permissions_extension(path),
                None => runtime,
            };
            // H2 of `subagent-helpers.md`: and with the delegation helpers, so a
            // chat can start child sessions (their JSONL files land under the data
            // dir the host already owns).
            let runtime = match subagents_extension {
                Some(path) => runtime.with_subagents_extension(path),
                None => runtime,
            };
            let runtime = match process::materialize_tool_image_context_extension(&data_dir) {
                Ok(path) => runtime.with_tool_image_context_extension(path),
                Err(err) => {
                    eprintln!("could not materialize the tool image context extension: {err}");
                    runtime
                }
            };
            let runtime = match process::materialize_compaction_extension(&data_dir) {
                Ok(path) => runtime.with_compaction_extension(path),
                Err(err) => {
                    eprintln!("could not materialize the compaction extension: {err}");
                    runtime
                }
            };
            let runtime = runtime.with_data_dir(data_dir.clone());
            // S1/S3 of `pi-cli-bridge.md`: the interactive CLI sessions emit
            // their `{ cliSessionId, stream, line?, exitCode? }` payload on
            // `pi-cli`, the same one-way bridge the runtime uses.
            let cli_handle = app.handle().clone();
            let cli_sink: cli::CliSink = Arc::new(move |event: &cli::CliEvent| {
                let _ = cli_handle.emit("pi-cli", event.clone());
            });
            // The embedded browser's registry, shared by the commands and by the
            // MCP server: the agent drives exactly the views the human sees.
            let embeds = embed::EmbedSessions::with_profile_dir(data_dir.join("browser-profile"));
            let shells = shell::ShellSessions::new();
            let memory = Arc::new(
                memory::MemoryStore::open(&data_dir.join("memory.db"))
                    .expect("failed to open persistent agent memory store"),
            );
            // `webview-control.md` T1: the MCP server pi connects to in order to
            // drive those views. A failure to bind is not fatal — the app runs
            // without agent control of the browser, which is the honest
            // degradation for a local port a firewall may refuse.
            let active_session_path: Arc<std::sync::Mutex<Option<std::path::PathBuf>>> =
                Arc::new(std::sync::Mutex::new(None));
            let active_document_path: Arc<
                std::sync::Mutex<std::collections::HashMap<String, String>>,
            > = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
            let acp_catalog_handle = app.handle().clone();
            let acp = acp::AcpManager::new(
                bridge,
                config_dir.clone(),
                data_dir.clone(),
            )
            .with_catalog_listener(Arc::new(move || {
                let _ = acp_catalog_handle.emit(commands::ACP_CATALOG_UPDATED_EVENT, ());
            }));
            let mcp_endpoint = mcp_server::start(
                Arc::new(mcp_server::EmbedDriver::new(
                    app.handle().clone(),
                    embeds.clone(),
                    Arc::clone(&memory),
                    shells.clone(),
                    data_dir.clone(),
                    Arc::clone(&active_session_path),
                    Arc::clone(&active_document_path),
                )),
                // S1 of `web-search.md`: the `web_search` tool reads its switch and
                // its instance from `settings.json` on every call, so a change in
                // the dialog reaches the next tool call instead of the next launch.
                Arc::new(websearch::SettingsSearch::new(&config_dir)),
                mcp_server::new_token(),
            )
            .ok();
            // `webview-control.md` S4, defect L8: whether this run's endpoint
            // reached pi's `mcp.json`. A session start waits on this gate before
            // spawning pi, because pi reads that file exactly once — a spawn
            // inside the registration's `remove`→`add` window would inherit a
            // config with no `nabla-browser` tools for its whole life.
            let mcp_registration = Arc::new(mcp_server::RegistrationGate::new());
            // Prune stale scratch Markdown documents at boot and periodically
            // in the background (every 30 minutes of inactivity).
            let cleanup_data_dir = data_dir.clone();
            let _ = commands::cleanup_temp_docs(
                &cleanup_data_dir,
                std::time::Duration::from_secs(commands::TEMP_DOC_TTL_SECS),
            );
            let _ = std::thread::Builder::new()
                .name("nabla-tmp-cleanup".to_string())
                .spawn(move || {
                    loop {
                        std::thread::sleep(std::time::Duration::from_secs(30 * 60));
                        let _ = commands::cleanup_temp_docs(
                            &cleanup_data_dir,
                            std::time::Duration::from_secs(commands::TEMP_DOC_TTL_SECS),
                        );
                    }
                });
            remote::install(app.handle(), &data_dir, events);
            let task_events = app.handle().clone();
            let tasks = tasks::Host::open(
                config_dir.clone(),
                data_dir.clone(),
                store.clone(),
                runtime.clone(),
                Arc::new(move |run| {
                    if run.status == tasks::model::Status::Running
                        && run.task.draft.mode == tasks::model::Mode::Interactive
                    {
                        tasks::desktop::present_main(&task_events);
                    }
                    if run.status.terminal() && let Some(id) = run.session_id {
                        requests::settle(&task_events, id, None);
                    }
                    remote::notify_tasks(&task_events, run.task.workspace_id);
                    let _ = task_events.emit("task-event", run);
                }),
            );
            app.manage(AppState {
                store,
                config_dir,
                data_dir,
                pi_agent_dir,
                home_dir: home,
                runtime,
                acp,
                active_session_path,
                active_document_path,
                cli: cli::CliSessions::new(),
                cli_sink,
                // S2 of `tool-drawer-and-mcp.md` (F2): the workspace terminals
                // emit their `{ sessionId, stream, data?, exitCode? }` payload
                // on `shell-output`, a channel of their own so a terminal's
                // bytes never interleave with the agent's events.
                shells,
                shell_sink: {
                    let shell_handle = app.handle().clone();
                    Arc::new(move |event: &shell::ShellOutputEvent| {
                        let _ = shell_handle.emit("shell-output", event.clone());
                    })
                },
                // The embedded browser's registry: ids and the last url each
                // child webview reported. Tauri owns the webviews themselves —
                // here the app only keeps the metadata it can test without a
                // window.
                embeds,
                mcp_endpoint,
                mcp_registration: mcp_registration.clone(),
                // One in-flight command probe per workspace, for the `/` list
                // before any session exists.
                probes: Arc::new(commands::CommandProbes::new()),
                memory,
                voice_downloads: Arc::new(voice::VoiceDownloadManager::new()),
                voice_download_sink: {
                    let voice_handle = app.handle().clone();
                    Arc::new(move |progress: &voice::VoiceDownloadProgress| {
                        let _ = voice_handle.emit("voice-download-progress", progress.clone());
                    })
                },
                voice_stt: Arc::new(voice::VoiceSttEngine::new()),
                voice_tts: Arc::new(voice::VoiceTtsEngine::new()),
                voice_recorder: Arc::new(voice::VoiceRecorderState::new()),
            });
            // A damaged task profile must not prevent ordinary chat from starting.
            app.manage(tasks);
            tasks::desktop::install(app.handle());
            if let Ok(host) = app.state::<tasks::Service>().inner() {
                let app_handle = app.handle().clone();
                if let Err(error) = host.start_clock(move |next| {
                    tasks::desktop::update(&app_handle, next);
                }) {
                    eprintln!("Task scheduling unavailable: {error}");
                }
            }
            // S4 of `webview-control.md` (T3): the endpoint is written into pi's
            // global `mcp.json` so every session pi spawns already carries the
            // `nabla-browser` tools. On a background thread on purpose: the
            // registration spawns the `pi` CLI, and neither a slow nor a missing
            // binary may delay the window from painting. Best effort from here on:
            // without the entry the app works the same, only without agent control
            // of the embedded browser.
            //
            // Defect L8: the outcome is not swallowed any more. Every path —
            // registered, skipped, failed — completes the gate, so a session start
            // can only ever pay its bounded wait instead of hanging on a thread
            // that died silently. A failure is announced once, by the first
            // session start that has to live with it.
            let registration = app.handle().clone();
            let gate = mcp_registration.clone();
            let thread = std::thread::Builder::new()
                .name("nabla-mcp-register".to_string())
                .spawn(move || {
                    let state = registration.state::<AppState>();
                    gate.complete(commands::register_mcp_server(&state));
                });
            if thread.is_err() {
                // No thread, no report: the gate is opened with the failure so
                // every session start fails fast instead of waiting out the
                // timeout it would otherwise never learn the reason for.
                mcp_registration.complete(mcp_server::RegistrationOutcome::Failed(
                    "the registration thread could not start".to_string(),
                ));
            }
            let acp_discover_handle = app.handle().clone();
            let acp_discover_dir = app.state::<AppState>().data_dir.clone();
            let _ = std::thread::Builder::new()
                .name("nabla-acp-discover".to_string())
                .spawn(move || {
                    if acp::discovery::refresh_enabled_catalogs(&acp_discover_dir, true) {
                        let _ = acp_discover_handle.emit(commands::ACP_CATALOG_UPDATED_EVENT, ());
                    }
                });
            if let Ok(boot_settings) = settings::load(&commands::settings_file(
                &app.state::<AppState>().config_dir,
            )) {
                commands::apply_native_window_theme(app.handle(), &boot_settings.theme);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::remote_client,
            commands::remote_configure,
            commands::remote_offer,
            commands::remote_decide,
            commands::remote_grant,
            commands::remote_workspace_folder,
            commands::remote_take,
            commands::remote_reply,
            commands::list_workspaces,
            commands::add_workspace,
            commands::remove_workspace,
            // S8/v7: pin, manual pinned order and recency support for the spaces sidebar.
            commands::set_workspace_pinned,
            commands::reorder_pinned_workspaces,
            commands::touch_workspace,
            // S7: the model selector's source of truth.
            commands::list_models,
            // S1-S4 of `providers-pane.md`: pi's providers, the custom provider
            // form and its native model discovery.
            commands::list_providers,
            commands::save_provider,
            commands::discover_models,
            // S2/S4: refreshing an existing provider's models from pi's file, so
            // the editor never needs the api key in the webview.
            commands::discover_provider_models,
            // S3/S4: removing a provider and setting its api key in pi's file,
            // with the same backup and atomic write as `save_provider`.
            commands::delete_provider,
            commands::set_provider_key,
            // S2/S3 of `models-by-provider.md`: the models of each provider and
            // the per-model editor, over the same file and the same backup and
            // atomic write. The listing is the union of `models.json` and the
            // read-only catalog pi caches in `models-store.json`.
            commands::list_provider_models,
            commands::update_provider_model,
            commands::remove_provider_model,
            // S2/S3 of `model-visibility.md`: hiding a model is Nabla's own
            // setting, never an edit of pi's read-only catalogues.
            commands::set_model_hidden,
            commands::list_sessions,
            commands::requests::list_pending_requests,
            commands::requests::take_request_review,
            commands::requests::review_session,
            commands::tasks::list_tasks,
            commands::tasks::save_task,
            commands::tasks::pause_task,
            commands::tasks::delete_task,
            commands::tasks::run_task,
            commands::tasks::dismiss_task,
            commands::tasks::end_task,
            commands::tasks::suspend_tasks,
            commands::tasks::preview_schedule,
            commands::tasks::task_artifact,
            commands::tasks::export_task_output,
            commands::tasks::task_session,
            commands::tasks::task_attention,
            commands::tasks::get_task_desktop,
            commands::tasks::set_task_desktop,
            commands::get_settings,
            commands::save_settings,
            // S1/S3/S6 of `agent-profiles.md`: the subagent profiles are Nabla's
            // own file, and the spawn reads it fresh to decide whether a session
            // can delegate at all.
            commands::get_agents_config,
            commands::save_agents_config,
            commands::session_agents::get_session_agents,
            commands::session_agents::save_session_agents,
            // S1/S2 of `permission-modes.md`: the chat header's chip reads and
            // writes the mode, and a write reaches a live session through the
            // projection file the loaded gate reads on every tool call.
            commands::get_permission_mode,
            commands::set_permission_mode,
            // S2 of `settings-dialog.md`: the dialog shows the preferences path
            // and opens that file with the system editor.
            commands::config_file_path,
            commands::open_config_file,
            commands::start_session,
            // S1/S3/S5: existing sessions are opened lazily, reused when live,
            // and read back from the pi-owned file.
            commands::open_session,
            commands::session_transcript,
            commands::context::session_context,
            commands::history::session_history_page,
            commands::subagent_transcript_delta,
            // H3 of `subagent-helpers.md`: the subagent children a chat's manifest
            // links to it, so the sidebar can nest them under the turn that
            // started them.
            commands::subagent_sessions,
            // H4 (batching): the same children for every chat of one workspace in
            // one IPC and one manifest scan, which is what the sidebar sync reads.
            commands::subagent_sessions_batch,
            // The preview: the newest turns as the app last streamed them, with
            // their reasoning, so a session paints before pi boots.
            commands::save_session_preview,
            commands::load_session_preview,
            commands::live_session_ids,
            commands::hibernate_session,
            commands::send_prompt,
            // S1 of `composer-image-input.md`: the composer reads a picked or
            // dropped image through Rust (sniffed format, bounded size).
            commands::read_image_attachment,
            commands::read_pdf_attachment,
            commands::read_file_attachment,
            // S2/S3 of `composer-inputs.md`: the effort selector and the `/`
            // completion. The level is applied live and kept as the next
            // session's default; the commands are pi's own list, proxied.
            commands::session_thinking_levels,
            commands::set_session_thinking_level,
            // S2 of `models-by-provider.md` / v8: the model belongs to the
            // session. The read is exact for one id (stopped or spawning too);
            // the write switches a live engine or stores the pair for its next
            // open. The global default stays the webview's own settings write.
            commands::get_session_model,
            commands::set_session_model,
            // Opt-in AI next-prompt suggestion using the session's Pi model,
            // bounded context/timeout and no tools or history mutation.
            commands::suggest_next_prompt,
            commands::forks::preview_fork,
            commands::forks::summarize_fork,
            commands::forks::cancel_fork,
            commands::forks::create_fork,
            commands::forks::fork_origin,
            commands::session_commands,
            // The `/` list before a session exists: a short-lived pi that answers
            // `get_commands` and is killed, so no snapshot has to be stored.
            commands::workspace_commands,
            // S3 of `agent-question-bridge.md`: the human's answer to a question
            // the agent asked. It writes the protocol line to that session's
            // child, which is the only channel an `extension_ui_request` has.
            commands::answer_ui_request,
            commands::stop_session,
            // Per-session actions: pause is the existing stop, delete archives
            // the transcript and removes the row.
            commands::delete_session,
            commands::session_status,
            // S1-S4 of `pi-cli-bridge.md`: the allowlisted bridge to the `pi`
            // command line, its interactive sessions and the typed account
            // state. Every call runs argv-only, never through a shell.
            commands::pi_cli_run,
            commands::pi_cli_start,
            commands::pi_cli_write,
            commands::pi_cli_stop,
            // S2 of `providers-pane-refinements.md`: the account state of many
            // providers in one call, probed with a bounded pool.
            commands::pi_auth_check_many,
            // S5: the same state as the last probe left it, read from nabla.db
            // so the pane paints its badges without spawning the CLI.
            commands::cached_provider_statuses,
            commands::pi_auth_check,
            // S1 of `tool-drawer-and-mcp.md` (F0): MCP servers configured through
            // pi's own CLI — listing, add, remove, sign-in and sign-out. The
            // listing is `pi mcp list --json`, never a file read, and the
            // sign-in reuses the interactive `pi-cli` session above.
            commands::mcp_list,
            commands::mcp_add,
            commands::mcp_remove,
            commands::mcp_logout,
            commands::mcp_file_path,
            commands::mcp_login_start,
            // F1 of `tool-drawer-and-mcp.md`: the Files and Changes tabs. Every
            // call is read-only and confined to the workspace it names.
            commands::fs_list_dir,
            commands::fs_read_preview,
            // Raw bytes, so an image or media preview never pays for base64.
            commands::fs_read_image_bytes,
            commands::fs_read_preview_bytes,
            // S6 of `chat-artifact-previews.md`: the drawer's preview can be
            // copied as an image, through the OS clipboard.
            commands::fs_copy_image_to_clipboard,
            commands::fs_write_file,
            commands::fs_resolve_entry,
            commands::git_status,
            commands::git_diff,
            // F2 of `tool-drawer-and-mcp.md`: the workspace terminal, one pty per
            // tab, streaming on the `shell-output` channel. Opt-in through
            // `enabledTools` and never exposed to the agent.
            commands::shell_open,
            commands::shell_target_reply,
            commands::shell_write,
            commands::shell_resize,
            commands::shell_close,
            // The embedded browser: a child webview of the main window, moved
            // and sized by the UI, with its own lifetime per view. A real
            // webview, not an iframe (X-Frame-Options forbids that).
            commands::embed_create,
            commands::embed_set_bounds,
            commands::embed_set_visible,
            commands::embed_navigate,
            commands::embed_eval,
            commands::embed_close,
            commands::embed_url,
            // The popups of S3 (`drawer-responsiveness-oauth.md`): a page that asks
            // for a new window gets a tab inside the browser pane, and this is the
            // list the pane adopts (`embed-popup` is the live signal).
            commands::embed_popups,
            commands::embed_close_all,
            // Debug-only: one line from the webview on the dev terminal, so a
            // `.vue` handler is visible from the shell that runs `tauri dev`.
            commands::debug_log,
            // `webview-control.md` T1: the local MCP endpoint the agent connects
            // to so it can drive those views.
            commands::mcp_endpoint,
            // The UI's own zoom (`⌘`/`Ctrl` `+`, `-`, `0`): the main webview only,
            // never the embedded browser's child webviews.
            commands::set_webview_zoom,
            commands::rename_workspace,
            commands::rename_session,
            commands::search_sessions,
            commands::list_skills,
            commands::save_skill,
            commands::delete_skill,
            commands::worktree_list,
            commands::worktree_create,
            commands::worktree_remove,
            commands::notify_desktop,
            commands::doc_read,
            commands::doc_write,
            commands::doc_create_temp,
            commands::doc_set_active,
            commands::export_docx_file,
            commands::memory_list,
            commands::memory_save,
            commands::memory_delete,
            commands::memory_clear,
            commands::cancel_subagent,
            commands::voice_list_models,
            commands::voice_host_info,
            commands::voice_download_model,
            commands::voice_cancel_download,
            commands::voice_delete_model,
            commands::voice_import_custom_model,
            commands::voice_transcribe_pcm,
            commands::voice_synthesize_segment,
            commands::voice_record_start,
            commands::voice_record_stop_and_transcribe,
            commands::voice_record_cancel,
            commands::acp_list_agents,
            commands::acp_set_agent_enabled,
            commands::acp_refresh_models,
            commands::acp_set_agent_extra_args,
            commands::acp_save_custom_agent,
            commands::acp_delete_custom_agent,
            commands::acp_start_login,
            commands::get_usage_snapshot,
            commands::list_provider_usage_configs,
            commands::save_provider_usage_config,
            commands::delete_provider_usage_config,
            commands::test_provider_usage_config,
            commands::check_for_update,
            commands::install_update
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    // Tauri creates configured windows and runs setup on Ready, not build.
    // A second launch must return before either setup or its MCP teardown.
    #[cfg(desktop)]
    let mut instance = match single_instance::Instance::acquire(
        &app.path().app_data_dir().expect("cannot resolve the Nabla profile"),
    ) {
        Ok(Some(instance)) => instance,
        Ok(None) => return,
        Err(error) => {
            eprintln!("cannot secure exclusive access to the Nabla profile: {error}");
            return;
        }
    };

    app.run(move |app, event| {
        #[cfg(desktop)]
        instance.on_event(app, &event);
        // Every child webview is closed when the app exits, so nothing of
        // the embedded browser outlives the window that hosts it. This is
        // the `close_all` of the registry: a `Drop` cannot do it, because a
        // dropping registry has no app handle to close a webview with.
        if matches!(event, tauri::RunEvent::Exit) {
            let state = app.state::<AppState>();
            // Keep exclusive ownership until this run's MCP registration and
            // supervised children are gone, even during a simultaneous restart.
            tauri::async_runtime::block_on(app.state::<nabla_remote::Remote>().shutdown());
            if let Ok(host) = app.state::<tasks::Service>().inner() {
                host.shutdown();
            }
            let _ = commands::unregister_mcp_server(&state);
            state.runtime.stop_all();
            state.acp.stop_all();
            state.shells.close_all();
            state.cli.stop_all();
            state.embeds.close_all(app);
        }
    });
}
