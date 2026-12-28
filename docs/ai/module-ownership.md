# Module ownership and dependency direction

Find the existing owner first. Paths below are relative to the repository root. Read
[architecture](architecture.md), [Vue conventions](component-architecture.md) and
[runtime invariants](runtime-performance.md) for the corresponding surface.

| Entry | Owns | Keep elsewhere |
| --- | --- | --- |
| `src-tauri/src/single_instance.rs` | Exclusive desktop profile ownership and presentation of the existing main window | `lib.rs` checks admission before Tauri setup. Headless `--mcp-stdio-bridge` in `main.rs` must stay outside the gate. |
| `src-tauri/src/commands.rs` + `commands/` | Tauri adapters by domain, shared state and validation | Pi supervision in `process/`; persistence in the store or settings. Register in `lib.rs`; mirror in `src/contracts/` only. |
| `src/components/settings/SettingsDialog.vue` | Navigation, shared load and save/discard coordination | Section UI, local drafts and field validation in `settings/`; shared preferences in `src/lib/preferences.ts`. |
| `src-tauri/src/providers.rs` + `providers/reasoning.rs` | Discover model capabilities and merge Pi configuration. Explicit flags and custom `thinkingLevelMap` entries survive discovery. | `ProviderModelsEditor.vue` stages opt-in edits for existing models. `ComposerEffort.vue` asks the live Pi session for available levels; discovery never invents runtime choices. |
| `src-tauri/src/usage.rs` + `usage/` | Assemble a snapshot and coordinate providers | Local samples, provider-specific requests, parsing and progress transport each have one owner. Never mix embedded Pi, external Pi and ACP credentials. |
| `src-tauri/src/requests.rs` + `commands/requests.rs` | Ephemeral dialog tickets and native notification routing. `src/components/requests/` renders the global queue and selects a live chat. | `tasks/clock.rs` owns work and wait budgets. Only the original `answer_ui_request` bridge may deliver consent. |
| `src-tauri/src/tasks/host.rs` + `runner.rs` | Per-profile clock, admission, live run deadlines, questions and terminal outcomes. `commands/tasks.rs` resolves user actions. | `ledger.rs` owns reviewed definitions and run history; `queue.rs` owns occurrences. `process/launch.rs` restricts task children even when ordinary chats have elevated permissions. |
| `src/components/tasks/TaskBoard.vue` + `use-task-navigation.ts` | Workspace Tasks, live attachment and attention routing. `TaskHistory.vue` reads pages without opening a session. | `TaskChatOffer.vue` handles structured model proposals; `TaskProposal.vue` handles local drafts. Neither can grant access without human review. Keep the clock in Rust and use the `commands.ts` contract exports. |
| `src-tauri/src/tasks/access.rs` + `resources/nabla-task-permissions.ts` | The reviewed tool list and live per-call veto/confirmation. The child must prove hook registration before dispatch. | `TaskPermissions.vue` edits the grant, never the global chip. `nabla-permissions.ts` owns the shared policy reader and native administrator gate. |
| `src/components/ChatPanel.vue` | Compose the conversation UI for the selected session | DOM effects, drafts, attachments and context in `chat/` composables. Do not implement queue rules in the view. |
| `src/lib/session-store.ts` | Stable UI API, session selection and per-session event routing | Isolate transcript reconciliation, turn transitions and queue admission. Background sessions must work without a mounted panel. |
| `src/components/tools/terminal-target.ts` | Resolve the active dock pane to a mounted terminal, cancel stale targets. | `shell/target.rs` owns bounded request correlation and prompt recognition. `mcp_server/terminal.rs` validates the target, never chooses a PTY by registry order. |
| `src-tauri/src/privilege.rs`, `privilege/{chat,origin}.rs` | Validated native plans, per-launch chat identity, expiring local approval and OS authorization | Only the main webview answers one host ticket through `answer_ui_request`. No privileged ticket in the peer queue. Never accept passwords. Only the updater supplies verified Arch package bytes. |
| `resources/nabla-ask.ts`, `src-tauri/src/rpc/mod.rs` | The first-party `ask_select` marker is stripped into `allowCustom` before presentation. | `QuestionPrompt.vue` and `MobileQuestion.vue` send a single value with the original id. ACP permissions and confirmations are closed choices. |
| `src-tauri/src/mcp_server.rs` | Authenticated local tool dispatch | `mcp_server/transport.rs` owns HTTP, `host.rs` declares separate capabilities. Preserve `catalog.rs` tool schemas and the registration gate. |
| `resources/nabla-compaction.ts`, `resources/nabla-context.ts` | Pi summary policy and ephemeral request projections. `commands/recall.rs` owns scoped host lookup; `rpc/compaction.rs` validates live status. | Keep settings in the Rust preferences owner and historical measurement in `scripts/context-baseline.ts`. Do not rewrite transcripts. |
| `resources/nabla-subagents.ts` | Embedded Pi extension entry and per-parent lifetime | `resources/subagents/` owns child execution, tools, profiles and manifests. Ship every imported resource via `src-tauri/src/process/extensions.rs`; no global child list. |
| `src-tauri/src/process/mod.rs` | Supervised child registry and public manager API | `launch.rs` builds arguments, `startup.rs` owns attempts, `transport.rs` routes frames, `lifecycle.rs` owns shutdown. Worker threads must not retain the session itself: idle retirement counts outstanding users. |
| `crates/nabla-remote/` | Device identity, trust, invites, QUIC connection supervision, RPC allowlist and bounded fanout | No Tauri or process dependencies. Desktop installation and local handoff in `src-tauri/src/remote/`, RPC projection and management in `commands/remote.rs`. |
| `crates/nabla-remote/src/folders.rs`, `network/server.rs` | Per-device inbound folder grants; only the transport constructs a live `FolderGrant` | `src-tauri/src/commands/remote/folders.rs` checks containment and registers directories. Only local `RemoteFoldersPolicy.vue` edits policy. The phone uses `MobileWorkspacePicker.vue` and never supplies an absolute path. |
| `src-tauri/src/commands/remote/task_calls.rs` | Map linked-device calls to existing Task owners, check run bindings and scope before disclosing questions | `tasks/remote.rs` projects board metadata; only the workstation can edit or enable automation. `RemoteTasks.vue` and `use-remote-tasks.ts` own the peer/workspace view. |
| `src/components/remote/` | Peer-scoped desktop and mobile client UI, connection states, snapshot resync | `src/lib/remote-host.ts` adapts the workstation session store. `mobile/src-tauri/` accepts client calls only; no local agent commands. |
| `src/MobileApp.vue`, `src/components/mobile/`, `src/lib/mobile-app.ts` | Device settings, foreground lock, voice UX, app-scoped download events and mobile chat capabilities | `mobile/src-tauri/src/{device,preferences,speech,phone_catalog}.rs` own device authorization, atomic phone preferences and the bounded local ONNX and Phonon catalog. `mobile/src-tauri/ios/device.m` owns native consent and in-memory recording. No workstation settings transport. |
| `src/components/remote/use-mobile-location.ts`, `src/lib/mobile-gestures.ts` | Phone-only peer and workspace hint, recent rows, pending count and touch navigation | `mobile/src-tauri/src/position.rs` stores IDs only. Revalidate against live hosts. `MobileQuestion.vue` owns explicit mobile answers; never change desktop `QuestionPrompt` defaults for touch. |
| `src-tauri/src/voice/` | Shared speech catalog, downloads, phonemization and inference | `scripts/prepare-ios.mjs` regenerates Xcode assets and links frameworks. The iPhone client shares the ONNX and Phonon runtimes, not desktop state, cpal, Pi or desktop command handlers. |

## Cross-boundary changes

- **New setting:** Rust default + serialization → TS mirror → preference owner → section → translations
  and tests. Preserve older files, save/discard behavior and secret redaction.
- **New event:** decode in Rust → project only necessary IPC data → TS union → session transition →
  presentation. Exercise out-of-order, duplicate, terminal and background frames.
- **New agent tool:** define the capability and permission policy, handler and catalog together.
  Test disabled/unavailable capabilities, registration and teardown without real profiles.
- **New module:** add it to this map only if it changes where an agent starts. Keep details near
  the code; avoid a second index of every private helper.
