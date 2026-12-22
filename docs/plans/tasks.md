# Tasks — workspace automation plan

**Status: implementation in progress · all six phases have code · desktop acceptance pending.**
The plan and acceptance criteria below describe the target. The following table records the current
implementation boundary; an unchecked criterion is not a claim that the full scenario passed.

> ahora no te he dicho que no implementes nada, lo que quiero es que planifiques cada fase y que la implementes con gemini neon por ACP

## Implementation handoff

Start in **Workspace → Tasks**. Creating a definition does not start a child. Run now is explicit;
a schedule without automatic starts produces a due item for review. Automatic starts require explicit
review and an awake, running desktop host. All runs currently use supervised Pi, not ACP providers.
ACP was used for development, not as the unattended execution engine.

| Phase | Implemented and exercised | Limits / remaining checks |
| --- | --- | --- |
| 1 | [Ledger](../../src-tauri/src/tasks/ledger.rs), [board](../../src/components/tasks/TaskBoard.vue), manual runs, separate history, recovery of a missing session row, and a reviewed continuation into a new chat. | Rebuild requires a matching workspace ID and path. History is retained after definition deletion; there is no automatic pruning. Verify native transcript paging and draft preservation. |
| 2 | [Calendar rules](../../src-tauri/src/tasks/schedule.rs) and [persistent queue](../../src-tauri/src/tasks/queue.rs) with named time zones, six recurrence types, missed-run choices and deduplicated claims. | Five-second host polling, not an OS alarm. No cron grammar or wake from power-off. A one-off should be scheduled in the future. |
| 3 | [Supervised runs](../../src-tauri/src/tasks/runner.rs), global suspension, two concurrent runs at most, one per Task, one tool-enabled writer per workspace, timeouts, live questions and approval-only waits. | No tools by default. Opt in to a [permission ceiling](../../src-tauri/src/tasks/access.rs), command approvals and named MCP tools. Shell and external MCP access are **not a sandbox**. No hard cost ceiling. |
| 4 | [Desktop controls](../../src-tauri/src/tasks/desktop.rs) offer opt-in tray residence and separate Linux XDG login registration. Both default off. | Native tray availability, desktop restoration, notification denial and sleep/wake need a manual pass. Launch at login is unavailable outside Linux. Tests use temporary directories, not the user's login configuration. |
| 5 | The normal Pi or ACP chat model can propose creating, editing, pausing, resuming or deleting a Task. A [review card](../../src/components/tasks/TaskChatOffer.vue) uses the current workspace and the same host commands as the board. A [local, no-AI draft](../../src/components/tasks/TaskProposal.vue) is still available. | The agent proposes, the user confirms. Ambiguous names cannot target a definition. Malformed proposals remain ordinary chat. Filtering is best effort; always inspect the preview. |
| 6 | [Advanced options](../../src-tauri/src/tasks/automation.rs) add bounded context, explicit notes, debounced regular-file changes and success-only chaining. [Isolated export](../../src-tauri/src/tasks/isolated.rs) creates a detached, sparse Git worktree only after human review. | File and chain triggers coalesce in memory while running; no offline event replay. The export writes the reviewed final Markdown answer, **not** arbitrary agent edits or patches. No automatic cleanup or merge. |

**Review before enabling unattended work.** Per-profile approval records are separate from editable
configuration. A changed definition, predecessor revision or configured engine requires review again.
An external edit while the app is running suspends admission until restart. A missing approval is never
an implicit grant. Carry-over is opt-in and may send the selected file, notes or a previous answer to
the chosen model. Do not select sensitive material. Resetting context affects future prompts only.

## Permission and conversation follow-up

> te diría que fixees el acceso libre de las autonomas, el punto 3 y cuando esté, hago yo la valicación visual

> el alcance es el que se dem al igual que nabla, si es yolo, escritura, hooks, incluso un modo que las autonomas pidan permiso

**Access and participation are separate.** A Task can use no work tools, Read (inspect files), Write
(inspect, create and edit files; approve commands) or YOLO (ordinary commands without confirmation).
The [task hook](../../resources/nabla-task-permissions.ts) checks the more restrictive of the saved
Task and the live profile on every call. Rust verifies the projection and probes the gate before
sending a prompt. Tool grants require review even for manual starts. A changed grant cannot silently
carry over. Shared terminal, browser, delegation and desktop-control tools are not granted.

- **Block** stops an action requiring approval without waiting. **Ask when required** lets the
  run wait in its own session for one confirmation. **Always ask** also confirms file mutations
  and ordinary commands even under YOLO. A read-only denial cannot be promoted by an answer.
  Administrator requests retain the existing separate graphical gate and are never auto-approved.
- The user can opt in to Nabla web search or exact external MCP names. This connects enabled
  profile servers; only the named tools are authorized. Do not select untrusted servers. Shell
  commands run as the OS user and can reach beyond the workspace. A writer's watched file is
  re-baselined at teardown, so changes during its own run do not trigger immediate re-execution.
- In a **fresh ordinary chat**, ask to schedule a Monday report. A valid final `nabla-task` block
  becomes a proposal. Review it, select tools and automatic starts explicitly, then save. A model
  cannot provide the workspace, model credentials, tool grants or activation flag. Reviewing a past
  answer, cancelling, or rendering a task/subagent transcript does not modify a definition.

**Manual checks:** with the profile in Write, run an autonomous Task with Write + Ask and request
one benign command. Check the attention badge, denial, then approval on a new run. Verify Read
blocks mutations, a live restriction takes effect, and a fresh chat can offer a schedule without
creating anything before confirmation. Use a disposable workspace and no private files.

## Request center and independent timeouts

> vale, implementa las dos mejoras y el centro global de solicitudes pendientes. si nabla está en la bandeja, al pulsar la notificación debería abrirse directamente en la sesión que pide permiso, una vez esté todo, lo metemos en el workspace original y lo probamos, vale?

- **Pending requests** in the sidebar and the tray opens one queue for Tasks, ordinary Pi chats and
  ACP chats across workspaces. Each row identifies the workspace, session and request. The deadline
  is shown for Tasks. Review opens the matching question, not the current workspace's latest chat.
- Enable **Settings → General → Notifications → The agent asks a question** and the master switch.
  The native host sends a generic background alert; neither the command nor the answer is placed in
  the notification. A body click or **Review request** restores the main window and selects the
  live session. It cannot grant consent. Dismissal is inert. A stale click falls back to the inbox.
  Platform support for click reporting varies; e.g. Windows only reports taps while the toast is on
  screen. The inbox works without OS notifications.
- **Active work:** 15 minutes by default, configurable from 1 to 120. **Wait for an answer:**
  24 hours by default (1440 minutes), configurable from 1 minute to 7 days. The first unanswered
  question pauses the work clock. Concurrent questions share one deadline; answering the last one
  resumes the remaining work budget. A new wait gets a new deadline. Expired waits are `Blocked`,
  expired work is `Failed`, and neither is implicitly retried. Shorter native authorization limits
  still apply. The suspended RPC child and its reservation must stay alive to resume safely.
- **Quit** still interrupts live runs. Wait tickets are process-local. Restarting cannot authorize
  a prior request. An old definition loads with the default wait limit; if its review stamp no longer
  matches the new limits, review and save again before enabling automatic access.

Tests: [clock](../../src-tauri/src/tasks/clock.rs), [ticket lifecycle](../../src-tauri/src/requests/tests.rs)
and [inbox navigation](../../tests/request-inbox.test.ts). For desktop acceptance, hide to the tray
with two workspaces waiting, click the second notification, and verify only its question gains focus.
Answer it and check the first is still available in the global center. Repeat with notifications off.

## Product brief

> se me acaba de ocurrir una mejora para este repo, la llamaremos tasks, que será? serán tareas que se ejecuten de forma autonoma cuando se desarrollen. en lugar de ser una sesión de pi o un workspace que se ejcute, tu desde un workspace, crearás una task, la programarás y cada task, vivirá en su propia sesión. la configuración de estas puede ser totalmente autonoma o que requiera comunicación con el usuario. si es autonoma, se podrá acceder a la sesión (ya cerrada) ver como ha trabajado, que ha generado, que ha hecho etc. en cambio, si requiere comunicación con el usuario, se abriría como una sesión normal. no se como lo ves? que gaps encuentas? como lo plantearías?

**A Task defines work. Each execution gets its own session.** The workspace supplies the working
context; the schedule decides when work is due. Neither an existing chat nor the workspace itself is
replayed. A recurring Task has one history with many independent sessions, not one ever-growing chat.

Example: schedule **Prepare the weekly report** for Fridays at 16:00 in the Finance workspace. The
first Friday produces a report. On the second Friday a source is missing. In autonomous mode, the
second run closes as **Blocked** with a reason; the first report remains accessible. In assisted mode,
the second run asks which source to use. Answering continues that same session, not a third run.

## Delivery sequence

| Phase | User-visible outcome | Release boundary |
| --- | --- | --- |
| 1. Task core | Define work, run it manually and inspect each session | Explicit, attended execution only |
| 2. Scheduler | See when work is due and what was missed | Due items require a manual start; no automatic prompt |
| 3. Execution modes | Delegate work or participate when needed | First unattended release, only while Nabla is running |
| 4. Desktop background | Keep opted-in work running with the window hidden | No independent daemon; Quit still stops work |
| 5. Conversational Tasks | Turn a chat into a reviewed schedule | A proposal is never permission to schedule work |
| 6. Advanced automation | Carry context forward, react to events and isolate changes | Each optional capability ships independently |

Phases 1–3 are sequential. Phase 3 is the minimum useful scheduled release. Phases 4 and 5 both
require phase 3 but do not require each other. Phase 6 must not delay basic scheduling. A feature
that cannot enforce its policy stays unavailable, even if another provider or platform supports it.

## User experience

- **Workspace → Tasks** sits next to Sessions. Show the next run, last outcome, pause state and
  outstanding questions. Do not insert every scheduled run into the ordinary conversation list.
- **New Task** starts with name, instructions, schedule, execution mode, provider/model, effort and
  allowed actions. Preview the next occurrences in the chosen time zone before saving. Keep limits,
  notifications, missed-run policy, skills, MCP, subagents and context under advanced settings. Show
  only supported choices and explain unavailable ones. Default to fresh context and minimal access.
- **Overview / History / Configuration** separates the next occurrence from previous results. Offer
  Run now, Pause/Resume, Cancel run and Delete Task as distinct actions. Show duration, usage and
  cost when available; unknown cost is not zero. Aggregate only comparable measurements.
- **Run detail** shows the instructions actually used, status and reason, timeline, tool activity,
  reported result, checks and artifact links. A closed run is read-only. **Run again** creates another
  run. **Continue as session** starts a separate ordinary chat with reviewed context and a link back;
  it never appends to the original. Opening an artifact must not execute it.

| Mode | On start | If a decision is needed | At the end |
| --- | --- | --- | --- |
| Autonomous | Work in the background without taking focus | Missing conversational input blocks the run. Only explicitly enabled permission confirmations may wait. | Stop the child; keep the run available for inspection |
| Assisted | Work in the background | Mark `WaitingForUser`, show a badge and optionally notify; open that chat on request | Resume the same run after a valid answer; close when finished |
| Interactive | Present the normal chat for the new session | Use the ordinary conversation and approval controls | Let the user finish the task explicitly; changing chats does not finish it |

Interaction and authority are independent. **Autonomous does not mean YOLO.** An answer can resolve
an ambiguity or authorize a permitted one-shot action; it cannot grant capabilities excluded by the
Task or bypass an existing native approval. Interactive scheduling must not discard an active draft.

## Technical boundaries and current gaps

These are integration points observed in the repository, not a specification for new files.

| Current behavior | Implication for Tasks |
| --- | --- |
| [Session creation](../../src-tauri/src/commands/lifecycle.rs) uses a workspace/time-based filename, takes the default model and sets the active session path. [Prompt submission](../../src-tauri/src/commands/prompts.rs) also updates that path. | Reuse supervision and validation, but separate background launch and dispatch from foreground selection. Reserve unique paths even for simultaneous starts. Resolve the intended model before launch. |
| [Session selection](../../src/lib/session-store.ts) can start a child while loading history. [History pages](../../src-tauri/src/commands/history.rs) already read indexed JSONL independently. | Provide a history-only route with no spawn, prompt, model switch or writable composer. Check that persisted tool activity survives reopening, not just live events. |
| The [Pi permission hook](../../resources/nabla-permissions.ts) reads the profile mode per call. It does not restrict every tool. [MCP session context](../../src-tauri/src/mcp_server/agents.rs) can refer to the active chat. | A prompt instruction or the global permission chip cannot isolate a run. Require enforceable per-run capabilities and caller identity; disable shared UI tools unless explicitly isolated. |
| [Questions](../../src/lib/session/questions.ts) are tied to session buffers. The [native request index](../../src-tauri/src/requests.rs) owns opt-in background question alerts. | Track waiting and expiry in the host, independent of mounted panels. Never treat a notification as a durable request or proof of delivery. |
| [Desktop ownership](../../src-tauri/src/single_instance.rs) is per profile. [Application exit](../../src-tauri/src/lib.rs) stops supervised children. | Only the profile owner schedules work. Distinguish a hidden window from actual exit, sleep and power-off. |

### Ownership and recovery

Use the existing host, not another agent loop. Rust owns due-time calculation, durable claims,
policy, execution, cancellation and reconciliation. The existing supervisor owns child processes.
Vue renders state and submits user actions through [typed contracts](../../src/contracts/commands.ts).
A remount, reload or missing webview must not decide whether a prompt runs or a run is complete.

| Concept | Proposed owner and minimum information |
| --- | --- |
| Task definition | Versioned, atomically written human configuration in the profile, bound to a stable workspace identity. Includes instructions, schedule, mode, model, capabilities, limits and enabled state. No credentials. |
| Occurrence | Host record of a scheduled instant or explicit request, its identity, disposition and any linked run. A skipped occurrence is not an empty chat. |
| Run | Immutable identity, definition revision, effective policy/model, trigger, timestamps, state, reason, usage when known, artifact references and session link. Preserve enough evidence to reconstruct history and prevent duplicate dispatch. |
| Session | The runtime owns the transcript. Read messages, tool results and final narrative from the session file. Keep only rebuildable Task metadata in the app index, not another copy of chat content. |

Follow [ADR 0004](../adr/0004-persistence-ownership.md). Before choosing a schema, resolve how to
recover claims that predate a transcript, skipped occurrences and links after an index rebuild.
A proposed option is a small profile-local run journal with a rebuildable SQLite projection. Do not
rely on a transient database row ID alone. If recovery cannot prove whether a prompt was sent,
show `Interrupted` and require review. **Never replay an uncertain side effect automatically.**

### Lifecycle rules

- A definition may be enabled or paused. `Scheduled` describes the next occurrence, not a running
  process. Pausing stops new scheduled admissions; it does not cancel an active run. Deleting a
  definition stops future work and preserves past sessions by default. Purging history is separate.
- Claim an occurrence before dispatch. `Queued` → `Running` → `WaitingForUser` → `Running` is the
  normal assisted path. Allocate one unique session before the first prompt. A rejected preflight
  can have a reason and no session; a run that did start must retain its session link.
- Terminal outcomes: `Completed` (valid result), `Blocked` (missing input, permission or prerequisite),
  `Failed` (runtime, limit or result error), `Cancelled` (explicit stop), `Interrupted` (lost owner or
  uncertain execution). Finalize once. A late event must not revive a run or overwrite its outcome.
- `Completed` requires a final result, no pending question or required work, and passing configured
  checks. Label unverified claims as agent-reported. A prompt acknowledgment, turn end or process exit
  alone is insufficient. Report partial outputs on failure; cancellation does not undo external effects.
- A deliberate retry gets a new run and session linked to the prior attempt. Distinguish this from a
  supervisor retry before prompt delivery. Do not retry a delivered prompt on an ambiguous timeout.

## Design decisions and proposed defaults

Each row names the earliest phase that needs a decision. The suggested defaults make acceptance
scenarios concrete; record a different choice and update its checks before implementing that slice.

| ID | Before | Gap | Proposed resolution |
| --- | --- | --- | --- |
| G01 | 1 | Identity, storage and retention | Decide configuration location, stable IDs, revision history and journal recovery. Preserve runs on definition deletion. Never silently rebind a missing workspace to a reused path or row. |
| G02 | 1 | Session fidelity and provider support | Start with supervised Pi. Expose ACP only after equivalent transcript, cancellation and policy tests. Pin the selected model; block unavailable selections instead of silently switching. |
| G03 | 1 | What counts as a result? | Define the result fields, artifact checks and explicit interactive finish action. Distinguish a reported outcome from a verified file or check. |
| G04 | 2 | Calendar semantics | Store a named time zone for calendar rules and UTC instants for claims. Skip nonexistent local times, take the first repeated time, skip missing month days. Use elapsed time for intervals. Decide cron dialect and time-zone dependency before adding either. |
| G05 | 2 | Missed work, duplicates and retry | Default to the latest missed occurrence only; also offer Skip and one catch-up at next startup. Define lateness and expiry. Never backfill paused periods or replay a whole backlog. |
| G06 | 3 | Permission and configuration trust | Enforce the intersection of live profile restrictions, approved Task scope and runtime support. Review externally changed instructions, schedules or permissions before re-enabling automation. No implicit grants from workspace files. |
| G07 | 3 | Concurrent work and isolation | Serialize runs of the same Task. Bound global parallelism. Allow independent safe reads; defer conflicting writers and block unattended writes where interference with a user or another process cannot be excluded. |
| G08 | 3 | Questions, quotas and cancellation | Decide finite run and answer deadlines, global concurrency and per-run limits. Expire unanswered requests as `Blocked`. Do not advertise a hard spending cap if the provider reports cost only after use. |
| G09 | 4 | Window close, login and OS support | Opt-in tray residence, separate opt-in launch at login, explicit Quit. Define fallback and test support on each desktop. No wake-from-power-off promise. |
| G10 | 5 | Authority to create automation | Only an explicit human review can activate a proposal. Bind confirmation to exact content and workspace; prohibit recursive creation by unattended runs. |
| G11 | 6 | Context, event loops and isolated writes | Opt in per capability. Define retention, provenance, trigger budgets, conflict handling and cleanup before enabling each one. |

## Phase 1 — Task core and manual execution

**Goal:** prove the complete path from a workspace definition to an inspectable, closed session.
Resolve G01–G03 first. No scheduler or automatic dispatch.

**Implementation slices**

1. Define the versioned configuration, workspace validation and run/session linkage. Exercise atomic
   save, stale edits, profile isolation, restart and index reconstruction before building the editor.
2. Add workspace-scoped management and the Tasks list, editor and detail tabs. Include empty, invalid,
   saving, error and recovery states. Distinguish pause, deletion and cancellation.
3. Connect an explicit **Run now** to the attended session path. Bind the definition revision and
   model, reserve a unique session, send once when ready and collect outcomes. Support cancel and finish.
4. Add read-only history, artifact inspection, Run again and Continue as session. Keep the original
   transcript intact. Make missing or changed artifacts explicit instead of claiming a stored snapshot.

**Acceptance criteria**

- [ ] **1.1** Create, edit, pause and reopen a Task after restart. Invalid or interrupted saves leave
  the last good definition intact. A different workspace cannot run or edit it by supplying its ID.
- [ ] **1.2** Run twice with a definition edit between runs. History shows two distinct sessions and
  the instructions/model used by each. A repeated submission of the same request starts only one.
- [ ] **1.3** Close the run, restart Nabla and inspect a multi-page transcript, tool activity, outcome
  and generated file. No child starts and no prompt is sent. A missing file shows as unavailable.
- [ ] **1.4** Cancel during startup and during work. No orphan remains. A startup failure has an
  actionable reason. Closing the chat view alone does not cancel or complete work.
- [ ] **1.5** Continue as session creates an independent chat. Deleting the definition prevents new
  runs without erasing the original history. Rebuilding the index restores the correct associations.

## Phase 2 — Scheduling and recovery without unattended dispatch

**Goal:** make due times predictable and recoverable before giving the scheduler permission to act.
Requires phase 1 and decisions G04–G05.

**Implementation slices**

1. Build a deterministic schedule evaluator with a controllable clock. Cover once, interval, daily,
   weekdays, weekly and monthly rules. Keep advanced cron unavailable until its grammar is settled.
2. Add schedule editing, local-time previews and missed-run choices. Define **Skip** as no catch-up,
   **Latest** as one pending occurrence on wake or restart, and **On startup** as one catch-up only
   after relaunch. Make a manual Run now independent of the next recurring occurrence.
3. Let Rust wake for the next due instant and recalculate after edits, pause/resume, sleep, clock
   changes and restart. Persist a unique claim per Task and scheduled occurrence before any handoff.
4. Show due items for explicit start or dismissal. Reconcile stale claims and interrupted runs before
   admitting new ones. Do not start a child because the clock advanced, even on restart.

**Acceptance criteria**

- [ ] **2.1** For each supported rule the displayed next three instants, or remaining instants for a
  finite rule, match the host clock tests. Cover DST gaps and repeats, leap day and a missing 31st.
- [ ] **2.2** Simulate ten missed occurrences, sleep and restart. Skip yields none, Latest yields one,
  On startup waits for relaunch. Reopening the window cannot claim the same occurrence twice.
- [ ] **2.3** Race two wake-ups, a backward clock change and a restart at the claim boundary. Each
  occurrence has at most one dispatch. An uncertain prior send is never automatically retried.
- [ ] **2.4** Pause, edit, resume and delete a schedule with an outstanding timer. No stale timer
  fires. A one-off ends after its occurrence. Manual runs do not shift recurring schedules.
- [ ] **2.5** With the webview unmounted, due items are still recorded. The fake runtime records zero
  automatic prompts. An explicit start consumes only the selected due item.

## Phase 3 — Safe autonomy, assistance and interactive sessions

**Goal:** enable automatic starts only after the host can enforce the chosen mode. Requires phases
1–2 and G06–G08. Existing definitions remain manual until the user explicitly enables scheduling.

**Implementation slices**

1. Validate the approved revision, workspace, credentials availability, model and effective access
   before dispatch. Restrict tools at execution, including delegated calls. Deny unknown capabilities,
   unsafe paths, shared browser/terminal control and unsupported MCP or subagent access by default.
2. Add bounded admission, workspace conflict checks, cancellation, timeouts and measurable usage
   limits. Recheck restrictions at action time. A more permissive global mode must not widen a run.
3. Route questions, approvals and answers by run, session and request identity. Persist attention
   state, not reusable approval tokens. Offer in-app badges and optional, privacy-safe notifications.
4. Implement the three mode transitions and result validation. Test automatic dispatch with an
   isolated fake runtime before exposing the opt-in switch. Add a profile-wide pause for new starts.

**Acceptance criteria**

- [ ] **3.1** An autonomous run finishes and releases its child without changing the active chat,
  draft, selected terminal, browser or MCP chat context. A conversational question ends it as `Blocked`
  without a dialog or fabricated answer. A permission-only wait requires an explicit approval policy
  and must resume the same child at most once.
- [ ] **3.2** Assisted mode waits visibly. With OS notifications denied, the in-app badge still works.
  A valid answer resumes the same session once; a stale, duplicate or wrong-session answer does not.
  Timeout closes the wait; restarting never reuses a dead child's approval request.
- [ ] **3.3** Interactive mode presents a normal chat, preserves the previous draft and supports
  follow-up turns. Only the explicit finish action closes a successful interactive run.
- [ ] **3.4** Attempt an out-of-scope write, path escape, shell command, privileged action and indirect
  MCP/subagent call. Each prohibited action has zero effects even under global YOLO. Tightening live
  permissions takes effect; editing configuration outside the review flow suspends automatic starts.
- [ ] **3.5** Overlap two writers and an active user edit. Conflicting work queues or blocks without
  overwriting user changes. Enforce concurrency and time limits. Cancellation releases reservations
  only after affected work stops; late events cannot produce a second outcome.
- [ ] **3.6** A missing required artifact, failed check, unavailable model or ambiguous prompt timeout
  never appears as success. Unknown usage stays unknown. No run repeats side effects on recovery.
- [ ] **3.7** Prove the automatic-start switch defaults off, enables only reviewed definitions and
  stops new dispatches immediately on global pause. Review the permission boundary independently.

## Phase 4 — Desktop background operation

**Goal:** make the difference between hiding the window and quitting unmistakable. Requires phase 3
and G09. This phase does not install a service or run tasks while the computer is off.

**Implementation slices**

1. Add an opt-in close-to-tray preference, resident status, next run, pending questions, Show Nabla,
   Pause schedules and Quit. Preserve the current exit behavior when residence is disabled.
2. Keep scheduling and attention tracking in the single profile owner. Define how interactive work
   presents a hidden window and how to defer it if no usable desktop is available.
3. On Quit, stop admissions, settle or interrupt runs, persist dispositions and stop supervised
   children. Reconcile on restart. Treat launch at login as a separate reversible option.

**Acceptance criteria**

- [ ] **4.1** With residence enabled, hide the window across a due time. One autonomous run finishes;
  reopening shows the result. A second app launch presents the owner without a second scheduler.
- [ ] **4.2** An assisted question remains reachable from the tray without notifications. Interactive
  work presents the correct session or visibly defers; it never becomes autonomous as a fallback.
- [ ] **4.3** Quit during a run and during a question. No supervised child survives orderly exit,
  no new work starts while closed, and restart reconciles both without replaying a sent prompt.
- [ ] **4.4** Verify enabled, disabled and unsupported tray/login behavior on each claimed platform.
  The user can always restore or quit the app. No login registration occurs without opt-in.

## Phase 5 — Conversational Tasks

**Goal:** create reusable work from natural language without giving a model scheduling authority.
Requires phase 3 and G10. This phase reuses the same editor, validation, scheduler and run history.

**Implementation slices**

1. Produce a draft from a request or selected conversation steps. Extract reusable instructions, not
   the whole transcript, hidden context, credentials or one-time approvals. Ask about ambiguous timing.
2. Present an editable review card with workspace, instructions, next occurrences and zone, mode,
   model, allowed actions, expected outputs and limits. Bind one confirmation to one reviewed revision.
3. Route confirmed creation and later management through the same host checks as the Tasks UI.
   Show a link to the resulting Task. Distinguish schedule changes from running immediately.

**Acceptance criteria**

- [ ] **5.1** “Do this every Monday at 09:00” yields a reviewable draft with the resolved time zone.
  Dismissal, timeout or unresolved ambiguity creates no enabled Task, process or scheduled occurrence.
- [ ] **5.2** Confirm twice, reload the card and retry delivery. Exactly one definition exists. Changing
  the target workspace, instructions, schedule or permissions invalidates the old confirmation.
- [ ] **5.3** Converting a conversation excludes unrelated turns and secrets from the test fixture.
  A tool result or background run cannot approve itself, create a recurrence or broaden access.
- [ ] **5.4** The confirmed definition and next occurrences match the editor exactly. Editing, pausing
  and deleting through chat obey the same review, history and cancellation rules as manual management.

## Phase 6 — Optional advanced automation

**Goal:** add continuity and composition without losing isolation. Requires phase 3 and G11.
Treat each row as a separate opt-in slice with its own acceptance test, not a single release.

| Slice | Implementation plan | Acceptance criterion |
| --- | --- | --- |
| 6.1 Context | Offer fresh, previous successful summary or Task-scoped memory. Define size, retention, reset and deletion rules. Treat carried text as data, never authority. | Two runs remain separate. Only approved context crosses runs; a second Task cannot read it. Reset removes future carry-over. A failed run cannot silently replace the last good summary. |
| 6.2 Event triggers | Define supported local events, deduplication, debounce, provenance and rate limits. | A burst produces the configured bounded number of runs. A Task's own output does not retrigger it indefinitely. Pausing stops new admissions. |
| 6.3 Chaining | Connect declared outputs to downstream inputs with explicit success conditions, bounded fan-out and cycle rejection. | Reject a cycle before activation. A failed prerequisite blocks dependent work. Repeated completion events dispatch a dependent run at most once without inheriting permissions. |
| 6.4 Isolated edits | Offer a dedicated Git worktree where supported, with diff review, ownership and cleanup rules. Keep non-Git workspaces usable. | The original working tree stays untouched. Cancellation preserves unreviewed changes. No automatic merge, push or destructive cleanup. Unsupported isolation never falls back to in-place writes. |

## Verification and handoff

For each slice, capture the failing example first, implement the smallest behavior, then check an
existing chat still works. Use temporary profiles, a fake clock and fake Pi frames; never schedule
against live accounts or the maintainer's files. Include crash points before and after the claim,
session allocation, prompt dispatch and final result write. Record observed outcomes by criterion ID.

- **Rust:** inside `src-tauri/`, run `cargo test` and `cargo clippy`. Exercise rejected requests,
  restart, process cleanup and policy enforcement without depending on Vue.
- **Frontend and contracts:** run `node --test tests/` and `npm run build`. Check Rust → TypeScript
  payloads, stale events, history-only navigation and ordinary session regressions.
- **Desktop:** use `npm run tauri dev` with an isolated profile for window focus, notification denial,
  tray behavior, sleep/wake and relaunch. Record the platform and any unverified scenarios explicitly.
- **Release:** follow the [verification guide](../ai/verification.md) and [review matrix](../ai/refactor-review.md).
  Keep failed or untested acceptance items open. Require independent review for cross-boundary changes.

**Next acceptance pass:** in a disposable desktop profile, create a manual interactive Task, change
chats with an unsent draft and finish it. Inspect the result after restart, then exercise the scheduled
and assisted cases with the window hidden. Verify the tray and explicit Quit before enabling residence
on any new platform. Record untested behavior separately from the automated evidence in
[host acceptance tests](../../src-tauri/src/tasks/acceptance_tests.rs),
[fake-Pi runs](../../src-tauri/src/tasks/runtime_tests.rs) and
[proposal tests](../../tests/task-proposal.test.ts).
