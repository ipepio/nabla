# Runtime performance contracts

## Context

`session_context` asks the existing Pi process for `get_session_stats.contextUsage` at idle
boundaries. It never starts a process. A null count after compaction is unknown, not zero.
Until Pi can report stats (including ACP), the header marks its visible-text estimate with `~`.
The header warns at 75%. The opt-in `preventiveCompaction` setting asks Pi for a summary at
85% of the current window before a core prompt, never a slash command. This can spend tokens.
Cancellation or refusal leaves the prompt unsent; without stats Pi retains its own policy.
The optional `compactionModel` (`provider/model`) reaches Pi through
`<data_dir>/compaction.json`. The loaded `nabla-compaction` extension intercepts
`session_before_compact`, calls Pi's own `compact()` with that model and no extra reasoning,
and returns to Pi's default session model when it is unavailable or fails. It applies to the
next compaction in open sessions; ACP sessions manage their own context.

### Continue with clean context (desktop)

Use a session's actions menu or context menu. The local draft combines checkpoint excerpts,
the first goal and recent conversation text. The model selector applies to the **new** session
(Pi or ACP). Only **Generate summary** sends the reviewed source excerpt to a Pi model; its
initial selection is the configured compaction model or the source's Pi model if available.
No silent fallback. The generated and local drafts remain separate and editable. Secret and
control filtering is best effort; review both the outgoing excerpt and the final selections.
Token estimates compare visible active text with selected notes, not provider billing.

The host resolves an indexed chat in the same workspace (never a Task or subagent) and checks
its file revision on read and creation. The bounded one-shot helper uses Pi's `buildSessionContext`
for the active branch, checkpoint and edits, then selects text only (≤160 rows, 56 KiB frame).
It never opens the source with a writable session manager. Optional `generateSummary` uses the
same isolated Pi SDK runtime as prompt suggestions, without tools. Cancellation targets only
that helper. A stale snapshot requires a new review, not a merge with unseen messages.

Creation writes a fresh v3 JSONL: `parentSession` for navigation, model, name, and a single
`nabla.fork.v1` custom message with ≤12,000 UTF-16 units of reviewed notes. No prompt is sent.
Pi reads this reference natively; ACP includes it in its usual bounded first-turn handoff.
The header path is an index lookup hint, never a path to open. The row has no subagent parent:
deleting the source leaves the fork usable. There is no memory write, worktree or model change
in the original chat.

### Context safeguards

The host projects three independent Chat switches to the same snapshot. All default to **off**.
The child must have loaded the updated extensions at spawn. Changes apply at subsequent hook
boundaries. There is no global reasoning downgrade, hard context cap or automatic model switch.

- `compactSummaries` passes a soft 12,000-character consolidation target (4,000 for split-turn
  prefixes) through Pi's custom focus, alongside any user focus. It does not truncate previous
  checkpoints, enforce a hard output ceiling or change the native cut. The session-model path
  keeps the selected effort; only an explicit alternate model uses `off`. Virtual or unavailable
  models, insufficient estimated alternate capacity or errors fall back to Pi. Cancellation does not.
- `deduplicateReads` affects only projected, successful, single-text `read` replies of at least
  8,192 UTF-16 units. Protect the current and two preceding user turns and the latest 12 tool
  results. Keep at least 1,024 units at each end. Replace at most one repeated passage per old
  read, pointing to its exact position inside a **protected, intact copy in the same request**.
  Partial overlaps require the same file path and a 4,096-unit verbatim match. No filesystem
  reread or active-session lookup is required for recovery. No unique text, errors, images,
  assistant messages or stored JSONL are shortened. Distinct results may produce no savings.
- `recallWorkspaceMemory` permits sending at most two short notes to the selected provider in
  a request-only reference block before the matching prompt. No automatic extraction or saving.
  Choose a workspace in Settings → Memory, add the `recall` tag, and use a durable kind other
  than `note`. Only the newest 48 in that exact `workspace:<path>` scope are considered. Require
  two matching terms, age ≤90 days, ≤480 characters including title and basic sensitive-data
  filtering. Never store secrets: filtering is not a guarantee. Global notes are not injected.
  Rust publishes the selected hints, not the query, under `<data_dir>/recall` for the duration
  of core prompt preflight (0600 on Unix). The lease is removed on return/error and stale files
  are cleaned at boot. Pi validates session, cwd and freshness, clears in-memory hints on end
  and never elevates notes to system instructions. This is not an access boundary for MCP tools.

The routing prompt prefers direct, targeted work and independent parallel tasks over blocking
handoffs for routine lookups. Keep high-risk review and explicit delegation. These are instructions,
not execution quotas. Compare matched workloads using the [offline baseline](context-baseline.md)
and check recall, correctness and rework before enabling any opt-in more broadly.

## Event bridge

`event_bridge.rs` merges consecutive text or reasoning fragments within 20 ms (64 KiB cap),
keyed by session and content block. It flushes synchronously before every boundary. The Pi and
ACP supervisors still receive raw frames. Only IPC omits repeated terminal bodies: `turn_end`
keeps usage, stop/error and tool IDs; `agent_end` is a boundary with an empty messages array.

A reserved `setStatus` key (`nabla.compaction`) carries only a bounded phase, reason, model,
fallback flag, elapsed hook time and summary length. The codec rejects unknown fields. The UI
keeps the latest status in the owning session only, separate from queue/turn lifecycle events.
Failures and fallback stay visible even without response metrics. Successful details use the
existing response metrics switch. Pi calls both explicit and host-requested compaction `manual`;
this is shown as requested, not proof of a human click. Timing excludes pre-hook preparation.
No external telemetry or checkpoint content enters this channel.

The transcript keeps assistant text outside tool disclosures, including intermediate updates.
Only consecutive internal steps between updates are folded; failure badges stay on each header.

## Idle core sessions

The existing visible sidebar tick keeps three hot sessions and may retire one older Pi child
per tick after 15 minutes idle. Selection, work, compaction, questions, queued prompts and
known active children renew the lease. Rust also requires a positive idle `get_state`, no RPCs
in flight and the same process and activity revision. Missing information vetoes retirement.
The buffer and JSONL survive; selection and sending join a pending retirement before reopening.
ACP sessions stay alive because provider-side state may not be resumable.

## History pages

The main chat reads 96 normalized messages from the end of the indexed JSONL in reverse
64 KiB blocks. The cursor points before the oldest returned line and validates file identity
and an anchor; appending does not move earlier boundaries. Only preview matching uses the
larger 400-message tail. Full text-only previews defer even that read until the first request
for older history. Verified non-overlapping pages preserve repeated messages and live IDs.

## Usage

A process-local cache holds numeric samples by file identity, not transcript text. Validate the
old EOF anchor, reparse a partial last line after growth, and rebuild after replacement, shrink
or same-size edits. Recompute rolling totals even without appends. A request-scoped Tauri
channel streams the local snapshot and individual quotas; the final response determines tab
order and membership. Account changes invalidate partial and final results alike.

## Embedded browser

Hiding the host document, switching away from Browser or collapsing the drawer parks the
pane: disconnect layout and modal observers, cancel pending frame/settle work and stop the
one-second reconciliation timer. A modal alone leaves its dismissal observer running. On wake,
check for a covering dialog before remeasuring and showing the selected child. Visibility IPC
is serialized per view; already hidden siblings do not receive another hide.

Native hide allows the engine to suspend rendering. It does **not** forcibly evict memory, stop
JavaScript, clear cookies or replace a document. In a standalone WebKitGTK 2.54.4 probe with
an ephemeral profile, a two-second hidden interval produced zero animation frames and three
20 ms timer ticks, compared with 128 frames and 84 ticks before hiding. The test form value
survived show/hide/show. This measures the engine, not total application RAM.

Desktop QA: enter unsaved text, open a popup, switch tabs and minimize. Restore under a modal,
dismiss it and check placement, text, history, popup opener and MCP access to the page tab.
