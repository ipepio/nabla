# Architecture reference

Stack: Tauri v2 host (Rust 2024 edition) + Vue 3 + shadcn-vue / Tailwind v4 (TypeScript strict, Vite 8) on
top of Pi (`@earendil-works/pi-coding-agent`). App identifier `com.ipepio.nabla`, product `Nabla`.

## Process tree

```text
Nabla (one OS app, no external daemon)
├── Tauri host — Rust, src-tauri/src/
│   ├── commands.rs + commands/   IPC facade and domain adapters
│   ├── store.rs             nabla.db (SQLite/rusqlite): workspaces + session index
│   ├── settings.rs          settings.json: human-editable preferences
│   ├── tasks/               per-profile schedule, run journal and restricted Pi dispatch
│   ├── process/             one supervised Pi child per live core session (NDJSON)
│   ├── acp/                 supervised external agent CLIs, distinct from Pi
│   └── mcp_server/          authenticated loopback tools and stdio bridge
└── WebView — Vue, src/
    ├── contracts/           invoke() wrappers + DTO mirrors  →  commands.rs
    └── App.vue              shell views
```

The webview never contacts Pi directly. Commands flow Vue → `src/contracts/commands.ts` → Tauri
command → domain owner. Events flow Pi or ACP → Rust supervisor → `event_bridge.rs` → typed Tauri
events → Vue. See the [ownership map](module-ownership.md) before adding a new path.

## Module map

| Module | Current path | Owns | Must not own |
| --- | --- | --- | --- |
| Vue interface | `src/App.vue`, `src/main.ts` | Conversations, activity, configuration UI | Privileged tools, secrets, direct process access |
| IPC contracts | `src/contracts/` | Operations and payload shapes that cross processes | Generic application logic |
| Tauri host | `src-tauri/src/lib.rs` | Native integration, state wiring, supervision | Re-implementing the agent loop |
| Command layer | `src-tauri/src/commands.rs` + `commands/` | Shared host state, validation, delegation and error mapping | Domain rules that belong to the store |
| File revisions | `src-tauri/src/file_revision.rs` | File identity, change hints and verified offsets for JSONL consumers | Opening paths from IPC or trusting a cursor as authority |
| App store | `src-tauri/src/store.rs` | Owned projection: workspaces, session index | Transcript content, pi's session files |
| Human config | `src-tauri/src/settings.rs` | `settings.json` load/save | Accumulated application state |
| Image input | `src-tauri/src/image_input.rs` | Format sniffing, base64 and the per-turn bounds of a prompt's images | Reading files the human did not pick or drop; persisting a payload |
| PDF input | `src-tauri/src/pdf_input.rs` | Local `pdftotext` extraction, page numbering and its bounds (file, pages, characters, time) | OCR, inventing text for a scan, persisting an extraction |
| Runtime | `src-tauri/src/process/`, `src-tauri/src/acp/` | Child lifetime and correlated requests | Depending on Vue or presentation details |
| Zoom shortcuts | `src/lib/zoom.ts`, `src/contracts/window.ts`, `src-tauri/src/zoom.rs` | The chord, the step, the range, and which port receives the factor | DOM or Tauri calls outside the ports it is handed |
| Usage snapshot | `src/lib/usage-store.ts` | The shared in-memory quota/local-usage cache, its app-start prefetch, single visible five-minute refresh timer and account invalidation | Persistent storage or secret handling; Rust owns the scraping and endpoints |

## Capability placement

This section is the map future capabilities refer to. They follow one rule: each capability grows
where its owner lives, behind the contracts seam, using Pi's public interfaces.

| Capability | Intended home | Constraint |
| --- | --- | --- |
| Pi runtime / sessions | `process/`, `rpc/` and `commands/session_index.rs` (Rust) | Resolve the indexed row and enforce workspace scope before touching a session. |
| MCP integrations | `mcp.rs` for client configuration; `mcp_server.rs` + `mcp_server/` for the local server | Scope each handler to a capability in `host.rs`. Only dispatch needs the combined `ToolHost`. |
| Skills | `skills.rs`, `commands/skills.rs` | Discovery and activation are a runtime responsibility. |
| Subagents | `resources/nabla-subagents.ts` + `resources/subagents/` | `process/extensions.rs` ships the entry and its relative imports. Keep child state per parent and the permission allowlist per spawn. |
| Agent memory | `memory.rs` behind `commands/memory.rs` | Never a shared database as the integration point (D-008). |

Create a folder when the capability has code, tests and an owner — never in advance. Extensibility
vocabulary (Pi extension, included capability, skill, MCP integration, installable plugin) is defined
in the local `.docs/04-arquitectura-base.md`; treat it as provisional until versioned.

## Important flows

- **Workspace Tasks:** `commands/tasks.rs` → `tasks/host.rs` → `tasks/runner.rs`. One profile owner
  checks the schedule and pending events every five seconds, independently of Vue. `tasks.json` is
  editable configuration; separate `task-approvals/` records bind unattended execution to reviewed
  definitions. `task-queue.json` tracks pending times; `tasks-journal.jsonl` records claims, immutable
  run snapshots, bindings and outcomes. Chat content stays in `sessions/task-<runId>.jsonl`. The host
  restores missing session index rows for matching workspaces and marks unresolved claims interrupted.
  Opening history reads pages without invoking `open_session`. The supervisor omits project resources
  and all work tools unless explicitly reviewed. `tasks/access.rs` defines the grant. For tool-enabled
  runs, `resources/nabla-task-permissions.ts` must register before the first prompt. It intersects the
  ceiling with the live profile and can request one-shot consent even for an autonomous run. MCP is
  opt-in by exact name. No workspace boundary is claimed for arbitrary shell commands or external MCP.
  A settled ordinary chat answer can offer a structured `nabla-task` proposal. Only the user-facing
  review card can apply it, through the same Task commands. The chat model is not a scheduler.
  `agent_settled`, not a prompt acknowledgment, ends automatic work. Close-to-tray is optional; Quit
  shuts down the clock and children. See the [phase plan and limits](../plans/tasks.md).
- **Pending requests:** `requests.rs` observes dialog frames for all indexed sessions, issues
  process-local navigation tickets and owns native background alerts. The tray and sidebar open the
  same queue; a notification click restores the main window and queues only its ticket. A remounted
  webview takes the pending activation after subscribing. `commands/requests.rs` resolves a live ticket
  to a workspace, session and question, never a command to approve. The frontend attaches without
  `open_session` and focuses that request. Successful replies, process stops and completed turns retire
  tickets. `tasks/clock.rs` stops charging work time during a wait, and expiry is checked at delivery
  as well as on the host tick. The original process must remain live to answer Pi's request ID.
- **Desktop relaunch:** `src-tauri/src/single_instance.rs` holds an OS file lock on
  `<app_data_dir>/desktop.lock` from before Tauri enters its event loop until after shutdown.
  The key is the profile, not the executable or build mode. Never unlink the lock file: its
  existence says nothing about ownership. After a crash the OS releases the lock and the next
  owner replaces `desktop-activation.json`. Only the owner runs setup, opens databases, writes
  extensions, registers MCP and tears it down. A second launch sends a per-run nonce over
  loopback UDP and returns. This only presents the native `main` window; it cannot forward
  commands, open paths or select a chat. The socket queues requests until `Ready` without idle
  polling. The desktop compositor ultimately decides keyboard focus. `--mcp-stdio-bridge` exits
  through `main.rs` before this check, so ACP helpers can run concurrently. Versions predating
  the lock must be closed manually before the first protected launch.
- **List workspaces:** `src/App.vue` `onMounted` → `listWorkspaces()` in `src/contracts/commands.ts` →
  `commands::list_workspaces` → `Store::list_workspaces` → SQLite.
- **Pin and reorder workspaces:** pinning keeps the workspace's slot in the full list. Unpinned rows
  fill the remaining slots by recency. Dragging or using the move commands in the sidebar persists
  a new order across the existing pinned slots without moving unpinned rows. Reordering is disabled
  while filtering the list.
- **Add workspace:** view trims input → `addWorkspace(path, name)` → command rejects a path that is
  not an existing directory → store insert (unique path) → view refreshes the list.
- **Settings round trip:** `getSettings()` / `saveSettings()` → `settings.rs` load/save whole with an
  atomic write; unknown fields are tolerated so newer files still parse.
- **ACP transcript writes:** each live ACP session has one serialized `TranscriptWriter`. The first
  append scans the existing JSONL for its v3 header and last entry id without materializing message
  bodies. Further appends reuse that state while the file's metadata matches. A write failure or
  external change invalidates the cache; closing the session drops it. The JSONL stays authoritative.
  The assistant entry and turn events use `session/prompt.result.usage` when supplied. Never add cache
  or reasoning a second time to `totalTokens`, or count `usage_update` (context occupancy and cumulative
  cost) as a turn. Older turns without counters are not backfilled.
- **Usage & Quotas:** `commands::get_usage_snapshot` → `usage.rs`. Local usage is aggregated from
  Nabla's assistant entries, in parallel with live quota reads. Pi credentials come exclusively from
  `<data_dir>/pi-agent/auth.json`. Only `openai-codex` goes to the Codex usage endpoint; `anthropic`
  has its own endpoint. Within five minutes of expiry or on HTTP 401, only bundled Pi may run
  `auth print-bearer-token --min-expiry 5m`, once, with both streams discarded at spawn. The Rust
  reader reopens the same isolated profile and requires a changed, fresh credential with matching
  account ID and subject. The generic CLI bridge rejects credential-print commands. Never fall back
  to the user's Pi or Codex CLI. Direct `openai`
  shows the token counts reported by the provider and links to [ChatGPT plan usage](https://developers.openai.com/siwc/token-sharing-open-source/profiles-and-sessions#tracking-usage);
  its sign-in does not authorize the Codex quota endpoint.
- **ACP account limits:** ACP itself does not report plan limits. For enabled built-in agents only,
  use the catalog's own login CLI: Claude Code `get_usage` (a stream-JSON control request in safe mode,
  without a prompt, history scan or persisted session) and `agy usage --json`. The CLIs own their
  credentials and refresh. Only parsed account windows and plan labels reach the UI.
- **Prompt with images:** the composer collects candidates (the `+` menu's image entry, a screenshot
  paste, or a native desktop drop) into `src/lib/composer-attachments.ts`, keyed by draft. Sending
  hands them to `sendPrompt(...)` → `commands::send_prompt`, which validates count, format and size,
  asks whether the active model declares image input (`get_state` of the live child, else pi's
  catalogue) and refuses with an explanation instead of switching models. The prompt line carries
  pi's own `ImageContent`. The user turn keeps those blocks: pi's JSONL transcript already stores
  them for a core turn, and the ACP adapter writes the same shape. The stored preview never carries
  the base64 — it keeps only a `hasImages` marker per image-bearing turn; reopening such a snapshot
  reads the payload back from pi's JSONL (keeping the snapshot's text and reasoning when every turn
  matches), while a text-only preview still paints without touching the file. The text label is
  still there for any transcript that has no payload.
- **Images returned by tools:** Nabla's Pi RPC sessions load `resources/nabla-tool-image-context.ts`.
  Before a model call it keeps tool-result images within an 8 MiB base64 budget, preferring recent
  images. Omitted blocks get a text placeholder; user attachments, tool text and the on-disk Pi
  session are unmodified. Separately, `src-tauri/src/rpc/mod.rs` strips unused tool images from
  live chat events before forwarding them to the webview. This is not a token or total request limit.
- **Prompt with a PDF and/or a tool request:** the same draft holds the PDFs and the per-turn tool
  requests. The PDF entry (or a dropped `*.pdf`) goes to `read_pdf_attachment` → `pdf_input.rs`, which
  runs `pdftotext` as an argv-only child and answers the selectable text of every page, bounded in
  size, pages, characters and time, keeping page numbers even for empty pages and reporting a scan as
  `hasText: false`. `src/components/chat/composer-turn.ts` composes the turn's text once — question,
  one line per requested tool, then the page-numbered document — and the label the transcript and the
  queue keep names the attachments without copying the text. A request is a line of the prompt, never
  an execution, a settings write or a permission bypass.
- **Permission mode:** one mode per profile across Pi and ACP. Only `set_permission_mode` changes it;
  ordinary settings saves preserve the current value under the settings writer lock. The chip verifies
  `settings.json` against `permissions.json` on focus, session/provider changes and before cycling.
  Automatic ACP decisions use one-shot options only, never persistent approvals or denials.
- **Terminal routing:** `terminal_list` describes the active workspace, including `selected` and
  `awaitingAuth`. `open_tool(terminal)` and `terminal_write` reveal the selected PTY or mount one
  when none is selected; `terminal_read` never creates one. An explicit write ID is a precondition,
  not permission to type into a hidden terminal. Use `open_tool(terminal, sessionId)` to switch
  deliberately. The host waits up to eight seconds for a correlated `terminal-target` reply from
  the main window; failed mounts, changed selections and late replies never fall back to another
  shell. The UI binds a pane only after the output subscription and PTY startup have succeeded.
  The model cannot answer recognized private prompts via `terminal_write` (interrupt excepted).
  A notice points to the visible terminal; the actual prompt and echo behavior belong to the OS.
  Prompt recognition is advisory, not authentication: check the command before entering anything.
  Pi gates terminal writes like shell tools. The MCP writer refuses direct `sudo` input rather
  than creating a password prompt in a shared PTY. This is not a shell sandbox; it cannot detect
  every script or a command assembled across keystrokes. No input is automatically replayed.
- **Graphical sudo (Linux, Pi only):** for actions not covered by the fixed native plans, the Pi
  permission hook recognizes a standalone `sudo [--] program args` in the existing bash tool.
  It requires a separate one-shot confirmation in Nabla even in YOLO and rechecks the permission
  projection before returning the approved call. No sudo flags, shell expansions or compound
  commands are accepted on that path. The app forwards only a local display number to this hook.
  The system `sudo` uses `-k -A` and Arch's root-owned `/usr/lib/ssh/x11-ssh-askpass` on X11 or
  XWayland. Credentials go directly from the OS helper to sudo. Read mode, missing UI, missing or
  untrusted helper, malformed permissions, denied or expired approval all fail closed. No fallback
  to chat input, terminal passwords or non-interactive elevation. This is not a generic root RPC.
  The user approves the exact command, **not** a verified snapshot of any referenced files: never
  approve a script or executable whose contents or origin you cannot verify.
- **Authorization appearance:** `AdminApproval.vue` is consent only. It displays the complete
  command as text, has no credential field and does not approve on bare Enter. The transcript
  distinguishes approval from successful execution. The title/shape check in `admin-command.ts`
  selects presentation only; it is not proof of authority. The extension and OS still check access.
  The Arch package generates GTK message-dialog CSS and X11 askpass resources from the semantic
  palettes via `scripts/auth-theme.mjs`. `permissions.json` carries the palette name, not a path.
  Only a trusted packaged asset can be selected with `XENVIRONMENT` for an individual invocation;
  system mode or absent assets keep stock styling. No `xrdb` merge or global GTK setting is needed.
  A separate Polkit GTK3 agent may opt into the generated GTK theme via its own `GTK_THEME` service
  environment. This affects **all Polkit challenges handled by that agent**, not other applications'
  ordinary windows. It does not follow Nabla's theme switches or replace system prompts and icons.
- **Native authorization:** `admin_action` exposes fixed actions, not a command, through authenticated
  MCP. `privilege.rs` checks the mode before and after the native confirmation (also in YOLO), then
  uses graphical Polkit on Linux or a fixed AppleScript on macOS. No credential passes through chat.
  Linux supports FFmpeg and PDF tool packages on selected distributions; DNS cache flushing requires
  systemd-resolved on Linux or macOS. This does not intercept arbitrary scripts that invoke sudo.
  A timeout is not proof of cancellation: the host retains the reservation until the child exits.
  The Arch updater alone can request the installed, non-setuid `scripts/install-arch-update` helper;
  it copies the input to root-private staging, verifies the digest again and checks the package name.
- **Session start:** the supervisor reserves a key before launching `pi --mode rpc`. The reservation
  spans the readiness probe and crash retry. Concurrent callers see `Spawning` instead of starting
  another child. Stop can cancel a reserved launch; it waits outside the registry lock. Both `Ready`
  and `Running` remain live. Typed Tauri events update the Vue buffer for the originating session.
- **Pi prompt acceptance:** Pi can compact the transcript *before* acknowledging `prompt`, notably
  on switching to a smaller context window. `process/transport.rs` forwards `compaction_start` and
  `compaction_end` (also legacy `auto_compaction_*`) via `other.kind` and signals only the pending
  prompts of that child. The usual 60 s RPC wait resumes after compaction, with a hard total bound
  of 11 minutes. Progress never substitutes for the correlated reply or causes a resend. The NDJSON
  reader searches only newly received bytes for line endings, including for large summary frames.
- **Zoom (`⌘`/`Ctrl` `+`, `-`, `0`):** a document-level `keydown` in `src/App.vue` → `zoomAction` /
  `nextZoomLevel` in `src/lib/zoom.ts` (pure; covered by `tests/zoom.test.ts`) → `setWebviewZoom()` in
  `src/contracts/window.ts` → `commands::set_webview_zoom` → `zoom::validate_scale` → Tauri
  `Webview::set_zoom` on the **main** webview. That is `wry`'s page zoom: `WKWebView.setPageZoom`
  (macOS 11+), WebView2 `SetZoomFactor`, webkit2gtk `set_zoom_level` — present in this build on all
  three desktops, taking a factor where `1.0` is 100%. Zoom belongs to ONE webview, so the embedded
  browser's child webviews (`embed-<n>`) keep their own scale, and because page zoom does not change
  CSS pixels, the rect the UI sends for a child stays valid under zoom. The JS route
  (`getCurrentWebview().setZoom()`) exists but is a `core:` command and would need
  `core:webview:allow-set-webview-zoom` in `capabilities/default.json`; the app's own command answers
  the same question without widening a capability for one keystroke. A refusal (a plain browser during
  `vite dev`, or a platform without it) falls back to CSS `zoom` on the root element, which is a
  DEGRADED mode: viewport units and the child-webview rect stop agreeing — that is why native is
  always tried first and why the fallback is sticky.

## Accepted rules

- Presentation never owns security or infrastructure policy; the command layer validates.
- The database is a projection of pi's files, never a second source of truth for sessions.
- Contract shape changes start in Rust and are mirrored in TypeScript in the same change.
- Shared code needs identified consumers and regression checks before modification.
- Prefer deep modules with small interfaces; do not add a layer, bus or package per feature without a
  concrete need.

## Decisions

The decision register (D-001 … D-011, plus proposals T-001 … T-005) is local and gitignored in
`.docs/02-decisiones.md`. Durable decisions belong in the [ADR register](../adr/README.md).
