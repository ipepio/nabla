# Component architecture — Vue layer

Rules for new or modified code in `src/`. Start with [module ownership](module-ownership.md).
Do not add layers that the current screens do not need.

## Responsibility boundaries

| Kind | Example / path | Owns | Must not own |
| --- | --- | --- | --- |
| Shell view | `src/App.vue` | Screen composition and the user flow of the shell | Transport details, DTO mapping, process lifecycle |
| Domain component | `src/components/<domain>/` | One coherent interaction | Unrelated domains, hidden global side effects |
| Shared UI | shadcn-vue (`src/components/ui/*`, Tailwind v4) | Presentation and interaction contract | Domain state, command calls |
| Composable | `src/components/<domain>/use-*.ts` | A cohesive reactive responsibility and its cleanup | A grab bag of helpers |
| Contracts module | `src/contracts/commands.ts` | The only IPC channel and error normalization | Navigation, dialogs, form state |
| Contracts types | `src/contracts/types.ts` | Mirrors of Rust DTOs | Logic, defaults, derived values |

## The IPC channel

- Keep `@tauri-apps/api/core` and `invoke()` inside `src/contracts/`. Domain operations go through
  `commands.ts`; native window operations live in `window.ts`. Views consume typed functions.
- `src/contracts/types.ts` mirrors the Rust structs field by field in camelCase. When a payload
  changes, the Rust DTO changes first and this file follows in the same change.
- Bridge rejections are plain strings today: always render them through `commandErrorMessage()` so
  the UI never shows `[object Object]`. Typed error payloads are a pending gap, not a rule.
- No component knows a command name as a string; each one has a typed wrapper.

## shadcn-vue and the shell

- The UI system is shadcn-vue on Tailwind CSS v4, dark theme as default (`.dark` on `<html>`;
  tokens in `src/assets/index.css`). Keep one UI system; do not add another component library or
  CSS framework.
- Generated shadcn-vue components live in `src/components/ui/*` and are owned like vendored code:
  edit them only with a reason, prefer composing them. `src/lib/utils.ts` exposes `cn()`.
- Build screens from the shell parts: `AppSidebar` (left drawer: logo, workspaces, sessions &
  nested subagents, settings trigger) + `SidebarInset` (central chat column + resizable right
  tools/inspector drawer `ResizableAside`). Global overlays (`SettingsDialog`, `CommandPalette`)
  are lazy-loaded on first open.
- Icons come from `@lucide/vue` (one icon family only); accessibility belongs to the component:
  every icon-only button carries an `aria-label`.
- Colors are semantic tokens, never literals: use the Tailwind utilities that map to them
  (`bg-background`, `text-muted-foreground`, `bg-primary`, `text-success`, `bg-tertiary`, `border-border`…).
  The values live in `.env` (`VITE_COLOR_*`) and reach the CSS variables through `src/lib/theme.ts`;
  a hex or `rgb()` in a component is a defect (ADR 0009, [conventions](conventions.md#theming-and-branding)).
- Brand images resolve through `brandAsset()` from `src/lib/brand.ts` (`mark`, `logo`, `wordmark` and
  their `*Light` siblings). A component never writes an asset path such as `/logo.png`; changing the
  image in `public/` re-brands the UI without touching code.
- CSP stays enabled; `style-src 'unsafe-inline'` is currently required by the Tailwind dev
  pipeline, remote assets are not (see ADR 0007).

## State ownership

- Local `ref` first. Use the existing `src/lib/` stores when state must be shared or survive a screen
  change. Introducing a state management library needs a concrete need and approval.
- Keep one loading flag per operation (`workspacesLoading`, `adding`, `savingSettings`) so independent
  actions never block each other.
- Model absent, loading, failed and successful states explicitly. Errors are `string | null` rendered
  in an `Alert`; success is transient feedback, never a silent state change.
- Never mutate a prop or a caller-owned object; emit the intent to the owner instead.
- After a successful write, reload or patch the affected data deliberately — do not assume the
  database changed the UI state.

## Settings and chat lifetimes

- `settings/SettingsDialog.vue` owns the navigation and creates `useSettingsForm` and
  `useProviderSettings` once. The general, chat, notification, tool and provider sections consume
  those controllers. Switching sections may unmount a view, but not the draft. Reopen reloads the
  file; Save merges against fresh settings. See `tests/settings-form.test.ts`.
- Use `settings/SettingsSwitch.vue` for binary preferences, including inline agent and model
  controls. The parent supplies the localized label, checked and disabled states and handles
  `update:checked`. The switch never assumes that saving succeeded. Keep checkboxes for selecting
  multiple items, such as model modalities or a profile's tool list.
- `ChatPanel.vue` composes the active view. Keep the question-versus-submit choice there; put
  draft ownership, submission and stop continuations in `chat/use-chat-submission.ts`. The other
  `chat/use-chat-*.ts` composables own their listeners, template refs and asynchronous cleanup.
- Import the shared session API through `src/lib/session-store.ts`. Its `session/` leaves own state,
  history, messages, questions, tools, queue and events. They must not import the facade. The FIFO
  queue uses monotonic in-memory message IDs, not text or object identity, to ignore replayed entries.
  A failed entry returns to the front without advancing the delivery watermark.

## The update check — one retryable action

A network failure is a state to retry from, never a terminal one (issue #6):

- **The sidebar check is disabled only while an attempt is in flight.** `src/lib/update-check.ts`
  owns the transition (`idle → checking → idle | failed`), and every outcome leaves `checking`, so a
  failed check can always be started again. A manual failure stays in the footer as a destructive
  `Alert` with its own "Try again" button (plus the icon's "click to retry" tooltip); the silent
  background poll records nothing. Pinned by `tests/update-check.test.ts`.
- **A failed download offers "Try again".** `UpdateDialog.vue` keeps the same button enabled and
  relabels it, and the retry calls `install_update` again — a whole new download, since the Rust
  installer releases its in-progress guard on every error path. Reopening the dialog clears the
  previous failure and progress frame.
- **Arch native packages are handed off, never passed to `xdg-open`.** When Nabla runs from
  `/usr/bin/nabla` on an Arch-like system (not an AppImage), the updater selects only the matching
  `nabla-bin-<version>-1-<arch>.pkg.tar.zst` asset, requires its published SHA-256 digest, keeps the
  verified file in a private directory and asks for native approval to install and restart. Without
  the packaged helper or pkexec the dialog still offers a quoted `sudo pacman -U` command. A missing
  compatible package or digest leaves the GitHub release link as the
  actionable fallback. AppImage, `.deb`, macOS and Windows paths are unchanged. The release workflow
  builds that package from the `.deb` in an Arch container with an unprivileged `makepkg`, preserving
  the bundled Node + pi runtime and Arch metadata (`scripts/build-arch-package.mjs`).

## Drawer startup — one chooser tab, one boot read

The tools drawer is the first screen a session reaches for, so its startup path is one open and one
settings read (S1/S2 of `odd/tasks/drawer-responsiveness-oauth.md`):

- **Visibility follows the selected chat.** `App.vue` remembers whether the drawer was open for
  each chat while the app is running. New chats start closed, and the empty shell has its own
  visibility state. The dock layout, documents, terminals and browser views are scoped to the **chat
  session** (`session:<id>` in `dock.ts`; two chats in one workspace no longer share a drawer). The
  empty shell keeps a workspace-keyed drawer.
- **Agent drawer calls stay in their own session.** Each Pi child carries `NABLA_SESSION_ID`, which
  the MCP registration resolves into the `X-Nabla-Session` request header; the MCP server passes that
  session through every drawer tool, and `doc-open`, `drawer-open-tool`, `embed-need-view` and
  `terminal-target` payloads name the owning session and its workspace. A background session's tool
  call updates its own hidden dock and never opens a document or page in the drawer on screen. Native
  browser views record their owner session in `embed.rs`, so `list_targets` and every browser tool only
  see the caller's views; when a background session needs a view its pane creates a 1x1 natively hidden
  view that the same session's Browser pane places and shows when the human switches to it.
- **The drawer opens on its chooser.** `openDrawer()` in `src/components/tools/dock.ts` is the only
  path that seeds a tab: it reconciles the dock with the active workspace and the enabled tools
  first, then adds one EMPTY tab when the drawer has none, so choosing a tool is one click instead
  of `+` and then a pick. `App.vue` calls it when the human opens the drawer. Seeding is tied to the
  open and never to the reconcile: closing the last tab while the drawer is on screen leaves it
  empty (a later workspace or settings reconcile does not resurrect it), and reopening keeps every
  tab, its panes and the active tab exactly as they were. The agent's `openTool()` fills the empty
  active tab instead of leaving it beside a new one, and still reveals an existing app-wide pane
  (Browser) rather than duplicating it.
- **Heavy non-startup surfaces are lazily mounted.** `TerminalTool` (`src/components/tools/registry.ts`),
  `SettingsDialog` (`AppSidebar.vue`) plus its sub-sections (`McpSection`, `SubagentsSection`,
  `ProviderModelsEditor`, `AccountsSection`, `ProviderForm`), `CommandPalette` (`App.vue`), and
  `SubagentView` (`ChatPanel.vue`) are wrapped in `defineAsyncComponent(() => import(...))` so
  their code is only parsed and evaluated on first open. Files, Changes and Browser stay eager
  because Files/Changes are opened immediately and Browser coordinates its child webview with
  the drawer's first paint.
- **CSS containment keeps long transcripts and drawer resizes isolated.** Settled turns in
  `TurnGroup.vue` apply `content-visibility: auto` with `contain-intrinsic-block-size: auto 12rem`,
  and `ResizableAside.vue` applies `contain: layout style`. Entry and disclosure transitions
  (`src/assets/index.css`: `.nabla-enter`, `.nabla-disclosure`, `.nabla-status-pulse`) animate
  only compositor properties (`opacity`, `translate`, `transform`) and honour
  `prefers-reduced-motion`.
- **The boot settings read is handed over once.** `main.ts` already reads `settings.json` before the
  first mount for the language; it hands that payload to `src/lib/boot-settings.ts`
  (`rememberBootSettings`), and the chat's startup `loadSettings()` takes it (`takeBootSettings`)
  instead of issuing a second identical command. Taking is one-shot: every later read — the settings
  dialog, the read-merge-save of a theme or model write — asks the command again, so a hand-edited or
  externally written file is never answered from a payload read before mount.

## Drawer refresh — one workspace, one scan, one snapshot

A turn landing anywhere used to move one global counter, and the drawer answered it by dropping every
cached list and refetching every open workspace (S2 of `odd/tasks/drawer-responsiveness-oauth.md`).
Three rules now keep that cost proportional to what actually changed, and each one lives where it can
be stated once:

- **The refresh is workspace-scoped.** `src/lib/session-refresh.ts` holds the planner (`sessionRefresh`,
  created by `createSessionRefreshPlanner`). The store calls `note(workspaceId)` where activity
  originates — a prompt sent, a turn finished, a queued prompt sent, a session created — and the drawer
  watches `signal` and asks `takePlan(expandedIds)` which open lists to re-read. Only an expanded
  workspace whose revision moved is re-read: a change in a closed list costs nothing (expanding reads
  it anyway), and a change the store cannot attribute to a workspace (an event for a session it never
  placed) asks for every open list. Rows are preserved: the refresh goes through the existing
  `loadSessions`, which replaces `sessionsByWorkspace[workspaceId]` only when a different index lands
  and still lets the newest request win, so nothing blanks the drawer while a re-read is in flight.
  `sessionGeneration` keeps its own meaning (a session was created, the selection was dropped) and is
  watched by the same handler.
- **A snapshot is written once per tail.** `turn_end` and `agent_end` both close the same turn and both
  snapshot the session preview. `savePreviewOnce(sessionId, tail, write)` fingerprints the payload
  (role, text, reasoning, time and the `hasImages` marker — reasoning is what pi's file never stored,
  and the marker is the only trace of an attachment) and skips a tail it already stored, so the
  duplicate completion costs no serialization and no row write. The semantics are unchanged: every
  turn that moved the conversation is written, a write that answered `false` or rejected is not
  remembered (the next completion retries it), and `forgetSavedPreview` drops the memory when the
  session is deleted.
- **One manifest scan per workspace refresh.** `syncWorkspaceSubagents` and the running-child poll
  each batch parents by workspace. `subagent_sessions_batch` scans once off the UI thread, groups by
  parent path, and looks up live status by child path. Individual card reads share this logic. Indexing
  and deletion are serialized so a stale manifest cannot reinsert a dismissed child. The store drops
  superseded answers per parent; a forced refresh after deletion supersedes an in-flight batch.
- **A session guard is a primary-key lookup.** `ensure_session_in_workspace` checks the workspace
  and rejects child rows before returning the validated row. `prepare_prompt` reuses it and the
  resolved model for routing and dispatch rather than listing all sessions or validating twice.

See `tests/session-refresh.test.ts`, `tests/subagent-batch.test.ts` and the Rust manifest scan and
workspace guard tests in `src-tauri/src/commands/tests/`.

## Usage snapshot — one shared cache, one timer

The usage popover (header pill and empty-state corner control) shows provider quotas and local token/cost
totals. Both surfaces read the same module-scope store in `src/lib/usage-store.ts`; neither component owns
a copy or calls the command on mount/open. `main.ts` prefetches once after the first paint, and opening the
popover only calls `ensureUsageLoaded()` so a fresh snapshot costs no scan, a cold cache fills, and an
in-flight prefetch is joined.

- **Open on All.** The header still reflects the active provider. Opening the popover resets to
  all accounts and arriving data never selects a different provider on the user's behalf.
- **Match exact runtime IDs.** `usageForProvider()` scopes both the header badge and local rows to the
  same provider as the quota tab. `openai`, `openai-codex`, `anthropic`, `acp:claude-code` and
  `acp:antigravity` are independent. Local numbers describe turns recorded in Nabla for that runtime,
  not all devices or a remaining balance. A direct OpenAI login shows local 24-hour tokens instead of
  a percentage. A provider with no token reports shows an empty state, not a fabricated zero.
- **One timer, every five minutes, only while visible.** `startUsagePolling()` is idempotent and owns the
  single timer and visibility listener. A hidden document cancels its timer and a tick that slips through
  does no work; returning visible resumes when due. `stopUsagePolling()` exists for HMR disposal and tests.
- **Manual refresh coalesces.** `refreshUsage()` joins any read already on its way. A failure keeps the
  previous snapshot on screen and sets `usageError`; a successful newer answer replaces it and clears the
  error.
- **Stale replies are discarded.** `invalidateUsageSnapshot()` bumps the cache epoch and detaches the
  in-flight read, so a late answer from before an account change can neither overwrite the new snapshot
  nor set the error.
- **Account and endpoint changes invalidate.** Subscription sign-in/sign-out, provider API-key changes,
  provider add/remove, and provider-usage config save/delete call `invalidateUsageSnapshot()` and trigger
  a background refresh.
- **No loading screen, no persistent copy.** A cold open shows a meaningful empty state with an
  accessible `role="status"` announcement; a loaded popover shows the snapshot timestamp and keeps the
  previous data visible beside any error. The snapshot lives in memory only — never `localStorage`,
  `sessionStorage` or SQLite.

Pinned by `tests/usage-store.test.ts`.

## Document synchronization

The visible editor polls every 1.5 seconds. `doc_read` returns null for a matching revision, without
reading or transferring the text. A revision is a hint, not proof: `document-sync.ts` requests a full
read on focus and every 30 seconds to catch changes hidden by coarse timestamps. Saves and document
switches invalidate pending reads. Local edits still take precedence over external changes; undoing
them triggers a fresh check when an external update is pending. See `tests/document-sync.test.ts`.

## Live child transcripts

`subagent_transcript_delta` reads the indexed child's JSONL, not a path supplied by Vue. A new
view gets the newest 400 messages. The next poll sends the previous byte cursor: unchanged metadata
skips parsing, and growth checks a short anchor at the previous EOF before parsing the suffix.
An incomplete final line is retried on growth. A missing, truncated or replaced file resets the
view. The anchor detects local rewrites, not arbitrary edits to earlier bytes in a growing file.

`followSubagentTranscript` keeps the same bound and stable IDs as old messages roll off. It ignores
late replies after close, coalesces overlapping polls and queues a final read when the manifest
reports completion. The extension publishes manifests by rename so readers do not see partial JSON.
See `tests/subagent-transcript.test.ts` and `src-tauri/src/commands/transcript_tail.rs`.

## Sidebar session rows — active children inline, finished children folded

A parent's subagent rows are derived from the status the listing returned, so no component stores group
membership (`src/components/sidebar/SessionsList.vue`):

- **Active children stay inline.** `activeChildrenOf` keeps the rows whose status is running or queued
directly under their parent, with the stop button on hover and in the context menu, because the child an
agent is working in is never behind a disclosure.
- **Finished children fold into one row.** `finishedChildrenOf` collects everything else behind a single
disclosure per parent — `chat.subagent.finishedOne` / `chat.subagent.finishedMany` in `src/locales/` —
closed by default, with a chevron and `aria-expanded`. The expanded set (`expandedFinishedGroups`) is
keyed by session id and lives in component memory only. A child that finishes moves from the inline list
into the group on the next listing, since membership is computed and never written.
- **The tail is removable in one action.** The group row carries a trash button on hover and its own
context-menu variant (`finishedGroup`) offering show/hide plus
`chat.subagent.deleteAllFinishedCount`. `handleDeleteAllFinished` closes the read-only subagent view
first when the open child is inside the set, deletes with `Promise.allSettled` so one failure does not
strand the rest, forgets the group's expanded state, and force-reloads that parent's children only —
never the whole drawer.
- **A selected chat replaces an open child view.** `src/lib/subagent-selection.ts` owns the policy:
the watcher follows chat identity, not transcript loads or child opens. A change to a chat other
than the child's parent — in the same workspace or another — closes the child view. Opening a
child of a stopped parent still does not select or start that parent.
Pinned by `tests/subagent-selection.test.ts`.

## Desktop remote workspaces

`App.vue` provides one `REMOTE_DRAWER` per desktop shell. The local workspace list folds
independently of the groups below it. A shortcut records only a pairing identity, workspace
ID and display name in the webview layout. A successful host list refreshes names and removes
missing shortcuts; disconnection alone does neither. Unlinking also forgets the peer's drafts.
Only expanded, connected rows poll session lists. The manager and the sidebar share a status
loop that sleeps when neither the manager nor a shortcut is present.

`RemoteConversation` mounts the existing peer-scoped `RemoteChat` in the center. Local chat
and dock state stay mounted but hidden, including native browser views. Remote control is
based on current connection and scope, and resumes only with a fresh host snapshot. The new
session shortcut targets the current workstation and is suppressed inside the manager. Late
creation replies never override a subsequent selection. No host paths or process handles are
passed to a local session command.

## The Browser pane — one pane, N tabs

A page that opens a popup gets a tab **inside the Browser pane** — not a drawer tab and not a window of
its own (S3/L3 of `odd/tasks/drawer-responsiveness-oauth.md`; the native story and its limits are in
[browser-popups.md](browser-popups.md)). The pane therefore carries a small tab strip, and the rules
that make it safe to have a live auth window sitting next to the agent's page are split in two:

- **`src/components/tools/browser-tabs.ts` owns the model and is pure.** One tab per child webview, a
  popup inserted right after the view that opened it, exactly one drawn tab, a new tab taking the
  focus, a manual close returning to the opener, and no path at all that closes the page tab (it *is*
  the pane). A mutation that changes nothing returns the state it was given, so a caller can compare
  by identity, and a close answers the ids the pane must close natively. Pinned by
  `tests/browser-tabs.test.ts`.
- **`BrowserTool.vue` owns the platform.** Every tab is one child webview: the page is the one the pane
  created (`embed_create`, the view the agent drives), a popup arrives already built — Rust reparented
  it into the main window and keeps it hidden — and is adopted from `embed-popup`, or from
  `embed_popups` when the event fired while no listener was up. Only the drawn tab's view is placed and
  shown; the others are hidden with `embed_set_visible` and keep their document, history and login.
  Closing the page closes its popups: in the model, and in Rust, which cascades by opener and closes by
  label so a view the registry already dropped is still reached.
- **`BrowserTabs.vue` is presentation only**: it draws the items `stripItems` returns and emits
  `select`/`close`. It appears with the first popup, because a strip with one tab is noise.
- **What the agent can reach does not change.** The page tab stays the target; a popup is excluded from
  the answers the MCP bridge reads (`ready_views`, `is_ready`) because it carries the human's live
  provider session. The pane's footer still describes the page, never the popups.
- **The missing native signal is documented, not hidden.** macOS never reports `window.close()`, so a
  popup tab's close button is the end of its life — stated in [browser-popups.md](browser-popups.md) and
  in the component's own notes, instead of pretending the tab ends itself.

## Chat navigation during prompt acceptance

`sidebar/workspace-selection.ts` binds an explicit session or a cached live row in the same Vue tick as the workspace selection. Recording recency (`touch_workspace`) runs independently. Without a known live row, only the newest expanded-workspace index can complete automatic selection. Until then `ChatPanel.vue` shows a loading status instead of a new-session composer. An empty index still opens the welcome screen. The panel never borrows another workspace’s title or buffer.

`ChatPanel.vue` survives session switches. Submission state, late send errors and attachment reads
belong to the originating draft key, not the panel. `use-prompt-draft.ts` flushes pending keystrokes
before restoring the destination (including a blank draft); restoration is not an edit. A first send
moves the workspace draft to the new session, but selects it only if the originating chat is still
visible. Direct submission clears the matching text and attachments immediately, before the Pi
acknowledgement. On rejection, restore the original draft in its own empty composer; if another
message is being written, keep one separate in-memory recovery snapshot until explicit restoration
or the next submission. Never merge its attachments into the newer draft.

`session-store.ts` tracks compaction separately from a running turn. Both prevent queue draining.
Ending preflight compaction is not a turn end. The panel shows the phase for its own session only.
`tests/chat-panel-switch.test.ts` runs the real panel setup with a stub bridge and a DOM-free renderer;
`tests/session-switch-send.test.ts` covers queue and phase transitions.

## Composer images — three seams

Attaching, previewing and sending an image (`odd/tasks/composer-image-input.md`, S1-S2) is split the
same way, so no layer guesses at another's rule:

| Layer | Owns | Contract |
| --- | --- | --- |
| `src/components/chat/composer-images.ts` | What the composer accepts | The four formats pi sends inline (`image/png`, `image/jpeg`, `image/gif`, `image/webp`); `COMPOSER_IMAGE_LIMIT` images per turn and `COMPOSER_IMAGE_MAX_BYTES` per image; base64 shape and decoded size; *a clipboard with text pastes its text*, only an image-only clipboard becomes attachments; the label a transcript keeps, and `imageDataUrl` — the one `src` a preview uses, which is the same base64 the model received. Pinned by `tests/composer-images.test.ts`. |
| `src/lib/composer-attachments.ts` | Where a pending image belongs | One list per draft key (`nabla.draft.<sessionId>` or `nabla.draft.new.<workspaceId>`), in memory only: switching conversations switches images, a rejected send keeps them with the text (`moveAttachments` covers the key the first send creates), and nothing ever writes base64 to `localStorage`, a log line or SQLite. |
| `src-tauri/src/image_input.rs` | What a file and a prompt may carry | The format is sniffed from the bytes, never the extension; the metadata size is checked before the file is read; at most `MAX_PROMPT_IMAGES` per prompt and `MAX_IMAGE_BYTES` per image; the payload leaves as pi's own `ImageContent` (`type: "image"`, `data`, `mimeType`). `send_prompt` runs the same bounds again, so the webview is never the authority. |

`Composer.vue` only wires the entry points: the `+` menu asks the system pickers (through
`src/contracts/`), a paste is filtered by the clipboard rule, and a desktop drop arrives from the
window because Tauri hands the OS paths there, not to the DOM (`onFileDrop`, positioned against the
card's rectangle). `ChatPanel.vue` turns every candidate into a pending attachment and sends or queues
the whole turn (text plus images, or images alone) through the same `sendUserTurn` / `enqueuePrompt`
path a text prompt uses.

**A user turn keeps its images after it is sent.** `ChatMessage.images` is the UI's copy of pi's
`ImageContent`; `MessageBubble.vue` paints each one with `imageDataUrl`, so the thumbnail is the same
base64 the agent received. The payload crosses back through both transcript seams: the Rust
`session_transcript` parser reads user image blocks from pi's JSONL (where a core turn already stores
them) and the ACP adapter appends the same blocks for its own user turns, so reopening an ACP session
shows what the core path shows. The stored preview keeps only `PreviewMessage.hasImages`; its base64
never enters SQLite. On reopen `src/lib/preview-hydration.ts` matches every marked turn against pi's
JSONL and reattaches the images while preserving the snapshot's text and reasoning; if any turn does
not match reliably it falls back to the file alone, so a thumbnail can never land under the wrong
turn. A text-only preview keeps the old first-paint path and reads no file. Pinned by the Rust
transcript and preview tests plus `tests/session-message-images.test.ts` and
`tests/session-preview-hydration.test.ts`.

## Composer ghost suggestions

The composer shows one inline suggestion without turning the native `<textarea>` into a
`contenteditable` (issue #8). The ordinary placeholder is never inserted. Settings → General →
Suggest the next message with AI is off by default. When enabled, the last completed exchange
is excerpted for a separate, bounded Pi SDK completion using the session model (no tools, drafts,
ACP fallback, or history writes). This can cost tokens. Responses are cached per turn/model in
memory and ignored after navigation. When the draft becomes empty, the composer can resume a
skipped suggestion. An unavailable suggestion offers explicit retry instead of failing silently.
A plain `ArrowRight` inserts it for editing. Bundles use the embedded SDK; unbundled debug builds
can also resolve `dist/index.js` beside the configured npm Pi CLI, never from a chat workspace.
While typing, `composer-prediction.ts` works offline. The Predictive text switch in Settings →
General → Chat defaults on (`predictiveText`). Turning it off leaves empty-draft AI suggestions
under their separate opt-in. An in-memory index of recent plain user
prompts and common phrases matches the last one to three words, including after a space, and
suggests a short continuation. No draft is sent. Accept with `Tab` or `ArrowRight`. IME composition, disabled input, an open `/` or `@` menu, a
selection, or a caret away from the end suppresses prediction, so normal navigation and menus keep
priority. The pure policy is pinned by `tests/composer-prediction.test.ts`.

## What's New per release

`src/locales/release-notes/<version>.json` is the single changelog source for both the
in-app first-run modal (`WhatsNewDialog.vue`) and the GitHub release body generated by
`scripts/release-notes.mjs`. The version comes from Tauri (`src/contracts/app.ts`), the
notes ship in the webview without network access, and `localStorage` stores only
`nabla.whatsNew.seenVersion`; the modal opens once per newly installed version when notes
exist — including a fresh install — and never blocks the shell. Pinned by
`tests/whats-new.test.ts` and `tests/release-notes.test.ts`.

## Composer PDFs and tool requests — four seams

The same feature (`odd/tasks/composer-tools-pdf.md`, S2-S3) adds two things a turn can carry besides
its text, and each rule lives in exactly one module:

| Layer | Owns | Contract |
| --- | --- | --- |
| `src-tauri/src/pdf_input.rs` | Extraction and its bounds | `pdftotext` runs as an argv-only child (never a shell string); the file must be a regular file under 32 MiB starting with `%PDF-`; the child is killed at 20 s and its stdout is capped; the answer is refused over 200 pages or 1,000,000 characters. The form feed splits pages, so page N is index N-1 and an empty page stays `""`; a document with no selectable text answers `hasText: false` and no OCR runs. A missing `pdftotext` names the poppler package. Pinned by the module's own `#[cfg(test)]` tests, which build their PDFs in a temp dir. |
| `src/components/chat/composer-pdfs.ts` | What the composer accepts | `COMPOSER_PDF_LIMIT` documents per turn; the page/character ceilings re-applied to the payload; the page-numbered block (`[page N]` before each page, nothing for an empty one); `hasUnreadablePdf` for the scan case, which attaches and blocks sending. Pinned by `tests/composer-pdfs.test.ts`. |
| `src/components/chat/composer-tools.ts` | What a tool request is | Text only: `web-search` and `browser`, each one explicit line the turn carries. Both are published from the local MCP endpoint this run bound and registered with pi, so without it neither request exists — whatever `settings.json` says. Above that each has its own human switch: `browser` needs the Browser tool in Settings → Tools (`enabledTools`), and `web-search` needs `settings.webSearchEnabled`. `web-search` additionally stays disabled with `search-verification-pending` until the SearXNG round trip is proven end to end: a switch and a bound endpoint are not that proof, and `webSearchEndToEndVerified` is the single place that fact changes. A request that is not available stays visible, disabled, with the reason — the first unmet precondition, in the order the rule reads it — never advertised as ready. Choosing one executes nothing, flips no setting, makes no network call, and the underlying service is never disabled. Pinned by `tests/composer-tools.test.ts`. |
| `src/components/chat/composer-turn.ts` | What a turn really contains | `composeTurnPrompt` is the single place question + request lines + PDF blocks become the wire text, and `composeTurnDisplay` the single place the transcript/queue label is built. The panel composes once per send or queue, then clears the draft; the label names attachments, never their content. Pinned by both Node suites. |

`ChatPanel.vue` owns the facts a row is decided from: the MCP endpoint is read once at mount (a
process property, not a turn's), `webSearchEnabled` and `isToolEnabled("browser")` come from the
shared preference refs, so a flip in the settings dialog reaches an open menu without a reload, and
no switch is ever inferred from the endpoint being up.

The queue owns what it is given: `enqueuePrompt` / `sendUserTurn` store the composed text, the image
payloads and the label, so a queued turn keeps its PDFs and its requests while it waits, and a
rejected send leaves the whole draft (text, images, PDFs, requests) in place. Nothing extracted is
ever persisted: the PDF text lives in `src/lib/composer-attachments.ts` for as long as the draft does.

**The capability preflight is two-layered on purpose.** The composer shows the notice as soon as the
named model's catalogue entry lacks `image` in its `input` list, and Rust refuses before writing to the
child when the *live* model's own `get_state` says the same (falling back to the catalogue when pi
reports no model). Nothing switches models automatically: the human picks, and a refused turn keeps
the draft.

## Long conversations — three seams

A conversation that has run for hours is a long list of turns, a growing answer and a scroll column that
receives requests from everywhere at once. Three pure modules keep that bounded, and each one states its
contract so a view never re-implements it:

| Module | Owns | Contract |
| --- | --- | --- |
| `src/components/chat/turn-window.ts` | How many turn groups are mounted | The newest page (`INITIAL_VISIBLE_TURNS`, default 12) plus one page per `showOlder()`; it is derived from the list, so history that arrives *after* mount is bounded too; the visible window ends at the newest turn, so the live turn is always mounted; a change of identity (session id, open child) starts over. |
| `src/components/chat/code-segments.ts` (`createSegmentCache`) | Reuse of already-formatted blocks | `segmentsFor(text)` returns exactly what `segmentsOf(text)` returns, always. It may only reuse when the new text extends the previous one, and only up to the last *complete* line where the parser would start a fresh block — a heading, a list row that does not continue the run above it, prose after a non-prose line, and the closing line of a fence. An open paragraph or an open list run is never split, so no block boundary is invented. The search for those boundaries is incremental: a delta reads only the lines that arrived since the previous call, so a plain formatted answer does not pay a full scan per delta. A replaced, truncated or reordered text restarts the parse. |
| `src/components/chat/transcript-follow.ts` (`createTranscriptFollow`) | Every movement of a transcript's scroll offset | `request()` scrolls at most once per frame and only while the view is pinned to the end; moving up unpins (`handleScroll`), returning re-pins, `handleResize` re-glues immediately, `detach()` cancels the pending frame, and `snapshot()`/`restore()` keep a reader's place when content is added above them. |

Both transcripts (`ChatPanel.vue`, `SubagentView.vue`) wire the same three: a turn window over their
groups, a follow controller over their scroller, and `OlderTurnsControl` above the first mounted turn,
whose reveal is anchored with `snapshot()`/`restore()` so the reader keeps the line they were on. The
views keep ownership of their refs, listeners and `ResizeObserver`; the modules keep the policy.

## Chat artifact previews and Mermaid — four seams

An answer that mentions a file it wrote should show it, without turning the chat into a renderer with an
opinion about paths. Four pieces divide that job, and only one of them talks to the filesystem:

| Piece | Owns | Contract |
| --- | --- | --- |
| `showChatPreviews` (`src-tauri/src/settings.rs`, `src/contracts/types.ts`, `src/lib/preferences.ts`) | Whether the chat shows previews at all | One persisted preference (`settings.json`, camelCase `showChatPreviews`), default `true`: a local, passive render, the repo's precedent for shipping a display toggle on (`showReasoning`, `queueMessages`), while what reaches the network or runs code (`web_search`, `terminal`) ships off. Settings → General flips the shared ref; no `localStorage`, no `provide`. |
| `src/components/chat/artifact-paths.ts` | Which mentions are candidates | A pure function over the text. POSIX relative or workspace-absolute paths only — a `\` is a refusal, not a separator (S4 of `odd/tasks/chat-artifact-previews.md`) — and only `.png`, `.jpg`, `.jpeg`, `.gif`, `.webp`, `.pdf` (`.svg` is out of v1). Inline code spans are mentions (that is how an agent cites a file); fenced blocks are discarded, with the fence character and the line position deciding what is a fence and what is prose. Document order is preserved, `%`-escapes are decoded once, and dotfiles are judged on the `relPath` left after the workspace root is stripped. It touches no disk. |
| `src/components/chat/ArtifactPreviews.vue` | Which candidates become cards | Rust is the only witness: `fsReadPreview` decides existence and kind, the blob's MIME is the one `FsPreview` reported, and only `image` (never `image/svg+xml`) or `pdf` is drawn, so a missing file, a directory or an oversized one never becomes a button. Verified entries are cached by `root + "\0" + relPath` while the text still mentions them; failures are **not** cached, because a file the agent writes a moment later must be retried. `generation` advances only in `clearAll()` (and on unmount), so a read in flight survives the next streamed delta instead of being dropped while `pending` blocks its retry. Cards render in user and assistant bubbles alike. |
| `src/components/tools/dock.ts` (`openFileInDrawer`, `setFilePreviewPath`) | Where a click opens the file | A Files pane carries `context.previewPath`. `openFileInDrawer` reveals the pane already showing that file, re-points a pane on the same root, or opens the tool — writing the root first when the fresh pane was pointed elsewhere. `mountKey` in `DockPane.vue` stays `instanceId:rootPath`, so a preview never remounts the tree; `FilesTool.vue` reports tree selections back through `previewChange`, closing the loop. With `files` disabled the click is a silent no-op, exactly like `openDocumentInDrawer`. |

Mermaid is a second, narrower seam, and it stops at the assistant's message (S5): a user bubble keeps
its plain text, because re-rendering it as Markdown would change what the human wrote.

- `src/components/chat/mermaid-policy.ts` decides whether a closed fence can be drawn at all. It is a
  list of SHAPES, not of words: a curated HTML/SVG tag set plus `on*=`, the `click` directive only at the
  start of a line, a `data:` URI only in its MIME form, and `%%{ … }%%` directives — so `A[Click here]`,
  `Result<T, E>` and a `%% tema oscuro` comment all pass.
- `src/components/chat/MermaidPreview.vue` is the triple defence's second and third layers: Mermaid is
  initialized with `securityLevel: "strict"` and `htmlLabels: false`, and the SVG it returns is painted
  as `<img src="blob:">`, never through `v-html`. The library and its `initialize` are one module-scope
  singleton (one chunk fetch, one `initialize` per resolved theme) and `render` is serialized through a
  queue, because both calls are global state inside the library. The theme comes from
  `useAppearance().isDark`; a flip re-renders only a diagram that had not failed and only in the view the
  human had open. View switching is two `aria-pressed` buttons over `CodeBlock`, not a tablist, and a
  source Mermaid rejects falls back to the code the human pasted.

Each seam has a test that fails when the seam moves: `tests/dock-file-preview.test.ts` (the dock's three
cases, the root-before-preview write, and the local↔chat loop), `tests/chat-artifacts.test.ts`
(extraction, fences, order, decoding, dotfiles, the extension whitelist), `tests/chat-mermaid.test.ts`
(the policy, shape by shape) and the `settings.rs` cases (default on, round-trip as `false`, a legacy file
without the key).

**Copying from a preview (S6).** "Copy" is three different actions, so the choice is a pure function
(`copyActionFor` in `src/components/tools/file-preview.ts`) and never a guess in the view: `"text"` copies
what the pane shows (pretty JSON, the SVG source, an archive/database summary formatted by
`formatPreviewCopyText`), `"image-rust"` asks Rust for the native pasteboard first, and
`"image-fallback"` rasterizes the blob the webview already holds — the only route for SVG, which Rust
refuses by design. `src/lib/clipboard.ts` owns the three implementations and the fallback order
(Clipboard API → hidden-selection `execCommand` → `false`, never an exception), with
`fsCopyImageToClipboard` (macOS `osascript -l JavaScript` + `NSPasteboard`, no new crate) behind
`copyWorkspaceImageToClipboard`, whose ANY failure falls back without inspecting the error string. The
copy-path control is always available, because naming a file never depends on what Rust could read; the
content/image control is hidden when there is nothing to copy.

## Tests

- Deterministic behaviour of the pure modules and composables lives in `tests/*.ts` and runs with the
  runtime already on the machine: `node --test tests/` (Node strips the types; no test framework is a
  dependency). The files import the modules with their `.ts` extension, which `tsconfig.json` allows
  (`allowImportingTsExtensions`).
- Test only through the public contract, and compare against the naive reference where one exists (the
  segment cache is checked against `segmentsOf`, prefix by prefix and on generated append-only streams;
  reuse itself is observed as block identity, because that is what a caller can see).
- A module that imports `.vue` files or the `@/` alias is still testable: `tests/drawer-startup.test.ts`
  registers Node's synchronous module hooks (`registerHooks`) to map the alias, stub `.vue` modules
  and resolve extensionless `.ts` imports, then imports the real `dock.ts` and asserts the tab model
  through its public functions. The same hook records which `.vue` modules were evaluated, which is
  how the deferred Terminal load is proven from the outside.
- A test that needs state on disk creates it in a fresh `mktemp -d` and removes it before it ends; no
  scratch path, cache or fixture is left in the worktree.

## Extraction

- Extract when a block is a coherent interaction with clear inputs and outputs, not because a file
  grew long. A 300-line shell view with two panels is acceptable; two files with one panel each whose
  contracts are unclear is not.
- Promote to shared UI only when the contract is independent of the domain and a real reuse case
  exists. A wrapper must add policy; do not add pass-through components for symmetry.
- Keep pure transformations as plain functions; use `computed` for derived values and `watch` only
  for effects.

## Review checklist

Identify each changed component's category, state owner, inputs/outputs and the UI states it must
handle (see [verification](verification.md)). Check keyboard operation, labels and focus when you
touch an interactive control. `npm run build` proves types and bundling, not that the screen works.
