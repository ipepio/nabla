// Shared session state (tasks L3/L4 of `odd/tasks/session-lifecycle.md`).
//
// The drawer and the chat panel both need the same answers — which session is
// active, what each session has said, and which ones have a live pi process —
// so the state lives here at module scope: one instance per app, one event
// subscription, every importer reading and writing the same objects.
//
// S4 is the rule this module exists for: switching sessions is a *view* change.
// Navigation does not stop the previous process. Each session keeps its
// own buffer, and the single `agent-event` subscription routes every frame by
// `payload.sessionId` — including frames for sessions that are not on screen —
// so a session that lost the focus keeps accumulating its transcript.
//
// S5 falls out of the same shape: `open_session` is idempotent, so a session
// that already runs is reused, never duplicated.

import {
  commandErrorMessage,
  hibernateSession,
  openSession,
  startSession,
  subscribeAgentEvents,
} from "../contracts/commands";
import type { RuntimeStatus } from "../contracts/agent-events";
import type { SessionDto, SessionSummary } from "../contracts/types";
import { forgetSavedPreview, sessionRefresh } from "./session-refresh";
import {
  sessions, activeSession, activeSessionTitle, activeSessionId, liveIds, idle, sleeping,
  reasoningExpanded, transcriptLoading, compactInactiveImages, transcriptSeeded,
  sessionGeneration, markLive, statusRevisions, statusRevisionOf, adoptCommandStatus,
  refreshLiveSessions, ensureBuffer,
} from "./session/state";
import { earlier, firstPage, reconcileTranscript, paintPreview } from "./session/history";
import { liveTimings, pushUserTurn } from "./session/messages";
import { isSessionSpawning, turnState } from "./session/queue";
import { applyEvent } from "./session/events";

export {
  type ToolEntry,
  type SubagentCall,
  type ResponseMetrics,
  type ChatMessage,
  type TurnInterruption,
  type SettledQuestion,
  type QueuedPrompt,
  type PendingQuestion,
  type SessionBuffer,
} from "./session/types";
export {
  sessions,
  activeSession,
  activeSessionTitle,
  activeSessionId,
  liveIds,
  busyIds,
  isReasoningExpanded,
  toggleReasoning,
  sessionGeneration,
  sessionBuffer,
  sessionThinkingLevel,
  sessionPromptSuggestion,
  isTranscriptLoading,
  refreshLiveSessions,
} from "./session/state";
export {
  hasEarlierPage,
  prependEarlierPage,
} from "./session/history";
export {
  enqueuePrompt,
  queuedCount,
  isSessionSpawning,
  queuedPrompts,
  removeQueuedPrompt,
  sendUserTurn,
} from "./session/queue";
export {
  pendingQuestions,
  resolveQuestion,
} from "./session/questions";
export {
  recordSessionStatus,
} from "./session/events";

// One candidate per existing sidebar tick. The active conversation is protected
// even if no prompt has ever been typed. A return during retirement joins it.
export async function hibernateIdleSession(hasActiveChildren: (id: string) => boolean): Promise<void> {
  if (sleeping.size) return;
  const id = idle.candidate(liveIds.value, (key) => {
    const buffer = sessions.get(key);
    return !buffer || key === activeSessionId.value || buffer.busy ||
      buffer.compacting || buffer.queue.length > 0 ||
      buffer.questions.length > 0 || buffer.status === "spawning" || turnState(buffer).draining ||
      turnState(buffer).awaitingRunStart || transcriptLoading.has(key) || hasActiveChildren(key);
  });
  if (!id) return;
  idle.touch(id);
  const job = hibernateSession(Number(id)).then((closed) => {
    if (closed) liveIds.value = liveIds.value.filter((key) => key !== id);
  }).catch(() => { /* An uncertain session stays warm. */ }).finally(() => sleeping.delete(id));
  sleeping.set(id, job);
  await job;
}

// ── the single event subscription (S4) ───────────────────────────────────────

let eventsInstalled = false;
let eventsInstalling: Promise<void> | null = null;
/** The live unsubscribe, kept so a module reload can hand the old one back. */
let eventsUnsubscribe: (() => void) | null = null;

/**
 * Installs the one `agent-event` subscription this app has. Called on first use
 * (a selection or the panel's mount) and never from more than one place; later
 * callers join the same promise, so no component owns a listener and none can
 * unsubscribe the others.
 *
 * It never rejects: a bridge that is not up yet leaves the flag down, so the next
 * caller retries instead of the app staying deaf for the rest of the session.
 */
export function ensureSessionEvents(): Promise<void> {
  if (eventsInstalled) return Promise.resolve();
  if (eventsInstalling === null) {
    eventsInstalling = subscribeAgentEvents((envelope) => {
      // The envelope carries the session id (S1): route by it, not by what is on
      // screen, so a background session keeps its transcript (S4).
      applyEvent(envelope.sessionId, envelope.event);
    })
      .then((unsubscribe) => {
        eventsInstalled = true;
        eventsUnsubscribe = unsubscribe;
      })
      .catch(() => {
        eventsInstalling = null;
      });
  }
  return eventsInstalling;
}

/**
 * Vite replaces this module on every edit, and the module flag that guards the
 * subscription dies with it. Without this, each reload stacked another listener
 * while the previous one stayed attached: every pi event was then processed N
 * times and each stale copy could hand the same prompt to pi again — which looks
 * exactly like the agent repeating a turn. Disposing keeps the invariant "one
 * subscription per app", including in development.
 */
if (import.meta.hot) {
  import.meta.hot.dispose(() => {
    eventsUnsubscribe?.();
    eventsUnsubscribe = null;
    eventsInstalled = false;
    eventsInstalling = null;
  });
}

// ── lifecycle ────────────────────────────────────────────────────────────────

/** The identity the panel can bind to before the runtime has answered. */
function dtoFromSummary(
  session: SessionSummary,
  status: RuntimeStatus | null,
): SessionDto {
  return {
    sessionId: String(session.id),
    workspaceId: session.workspaceId,
    piSessionPath: session.piSessionPath,
    // Nothing claims a live process: `pid`/`status` come from the runtime the
    // moment it answers, and the panel renders the buffer's status.
    pid: 0,
    status: status ?? "stopped",
  };
}

/**
 * S3/S5: makes a session the one the chat shows.
 *
 * Switching is instant and side-effect free towards the previous session: the
 * panel binds to this session's existing buffer, nothing is stopped (S4). The
 * process is opened only when the runtime says there is none, and an already
 * live session is reused through the idempotent `open_session` (S5). The first
 * time a session is selected its transcript is painted from the stored preview,
 * or — when there is none worth painting — read from pi's file (S3).
 */
export async function selectSession(
  session: SessionSummary,
  attached?: { taskInstructions: string | null },
): Promise<void> {
  const sessionId = String(session.id);
  // S3: the workspace travels with the buffer, so a prompt queued in this
  // session can be resent even if the panel has moved on by then.
  const buffer = ensureBuffer(sessionId, session.workspaceId);
  activeSession.value = dtoFromSummary(session, buffer.status);
  activeSessionTitle.value = session.title ?? null;
  void ensureSessionEvents();

  // The conversation is painted before anything slow runs: the preview is a
  // few rows of SQLite, while pi's file is a disk read and the spawn is seconds.
  // This is the fix for "click a session and nothing happens for seconds".
  const loadTranscript = (async () => {
    // Already read once: returning to a session reconciles nothing new from
    // disk, so it must not trigger a full re-read of pi's file.
    if (transcriptSeeded.has(sessionId)) return;
    // One paint per session even when two selections race: the first one is
    // already reading, and a second would reconcile the same turns twice.
    if (transcriptLoading.has(sessionId)) return;
    // Marked before the first await, so the panel shows the conversation shell
    // instead of flashing the brand empty state while the preview is read.
    transcriptLoading.add(sessionId);
    try {
      // Paint first and immediately: the preview is a few rows of SQLite, while
      // pi's file is a disk read. Whichever lands, the conversation is on screen
      // before the (slow) spawn below even starts. Reconciliation keeps any
      // optimistic turn already sent into the buffer: matching persisted lines
      // are not duplicated and the live message (id, reasoning, metrics) stays.
      const preview = await paintPreview(sessionId, buffer);
      if (!preview.painted) {
        const history = preview.history ?? (await firstPage(sessionId, buffer));
        reconcileTranscript(sessionId, buffer, history);
      }
      transcriptSeeded.add(sessionId);
    } catch (cause) {
      // Not fatal: the session still streams, and the next selection retries.
      buffer.error = buffer.error ?? commandErrorMessage(cause);
    } finally {
      transcriptLoading.delete(sessionId);
      compactInactiveImages(sessionId);
    }
  })();

  // Opening pi boots the engine (~2 s). It must not block the first paint: run
  // it in parallel and let the runtime's status arrive through agent-events and
  // the snapshot we replace here once it resolves.
  const open = (async () => {
    const retirement = sleeping.get(sessionId);
    if (retirement) await retirement;
    const live = await refreshLiveSessions();
    // A Task launch belongs to the host. A notification attaches only to the
    // exact live session that asked; a stale click must never start Pi again.
    if (attached || live.includes(sessionId)) return;
    // A session this app has only just created is still booting: its spawn is
    // already on its way, so opening it again would start a second pi for one
    // session. The runtime registers the process before it reports `ready`, so
    // anything it reports as live is caught by the check above.
    if (isSessionSpawning(sessionId)) return;
    // If the user already switched to another session while `refreshLiveSessions`
    // was in flight, do not spawn a pi child for the abandoned selection.
    if (activeSession.value?.sessionId !== sessionId) return;
    const revision = statusRevisionOf(sessionId);
    try {
      const opened = await openSession(sessionId);
      // The runtime's answer carries the workspace too; recording it here keeps
      // the open path addressable even for a session the caller described
      // without one.
      ensureBuffer(sessionId, opened.workspaceId);
      const adopted = adoptCommandStatus(
        sessionId,
        buffer,
        opened.status,
        revision,
        true,
      );
      // The runtime's answer is better than the placeholder; only replace the
      // identity if the human has not moved on to another session meanwhile.
      if (activeSession.value?.sessionId === sessionId) {
        activeSession.value = { ...opened, status: adopted.status };
      }
    } catch (cause) {
      if (statusRevisionOf(sessionId) === revision) {
        buffer.error = commandErrorMessage(cause);
      }
    }
  })();

  await Promise.all([loadTranscript, open]);
  if (attached?.taskInstructions && buffer.transcript.length === 0) {
    pushUserTurn(sessionId, buffer, attached.taskInstructions);
  }
}

/**
 * S2: creates a session for a workspace. This is the only creation path — the
 * drawer's button and the composer's first send both land here, so pi is never
 * spawned twice for one intent.
 *
 * It returns as soon as the index row exists: `start_session` answers `spawning`
 * and boots pi behind that answer (`mostrar el chat y que arranque por detrás`),
 * so the composer is usable immediately instead of after the readiness probe. No
 * process is live yet, so the buffer is not marked live and no green dot is
 * claimed; the runtime's `ready` event arrives through the one subscription and
 * drains whatever the human typed in the meantime.
 *
 * Failures propagate to the caller: each caller owns the surface it renders the
 * message on, and this module never invents UI state.
 */
export async function newSession(
  workspaceId: number,
  stillSelected: () => boolean = () => true,
): Promise<SessionDto> {
  // Remember the selection at the click/Enter: if the human moved to another
  // session while `start_session` was answering, creating this row must not
  // yank the chat back. The new row still exists and is addressable.
  const selectionBefore = activeSession.value;
  const started = await startSession(workspaceId);
  const buffer = ensureBuffer(started.sessionId, workspaceId);
  // The detached boot can emit status events before this IPC answer lands. A
  // new session has no earlier revision, so any revision already recorded for
  // it came from an event that is newer than the snapshot `start_session`
  // returns; never let the answer downgrade or revive that status.
  const eventRevision = statusRevisionOf(started.sessionId);
  const currentStatus =
    eventRevision === 0
      ? adoptCommandStatus(
          started.sessionId,
          buffer,
          started.status,
          eventRevision,
          true,
        ).status
      : (buffer.status ?? started.status);
  // `spawning` is not live: nothing is registered under this key yet, so the
  // drawer keeps its dot off until the process really exists.
  markLive(started.sessionId, currentStatus);
  // The event stream must be up before the process is: the `ready` transition
  // that drains a prompt typed right now arrives through it.
  void ensureSessionEvents();
  // A session created here has no earlier conversation to read back.
  transcriptSeeded.add(started.sessionId);
  // Two workspaces without a session can have the same selection (null).
  // The composer also checks the draft key that initiated this creation.
  if (activeSession.value === selectionBefore && stillSelected()) {
    activeSession.value = { ...started, status: currentStatus };
    activeSessionTitle.value = null;
  }
  // The index gained a row in this workspace, so the list that shows it must
  // re-read — one open list, not every one of them (S2 of
  // `drawer-responsiveness-oauth.md`). `sessionGeneration` still marks the shape
  // change itself, which every surface that lists sessions may follow.
  sessionRefresh.note(workspaceId);
  sessionGeneration.value += 1;
  return started;
}

/** Drops the active session, e.g. before the chat binds to a new workspace. */
export function clearSession(): void {
  if (activeSession.value === null) return;
  activeSession.value = null;
  activeSessionTitle.value = null;
  sessionGeneration.value += 1;
}

/**
 * Forgets a session the app just deleted: its buffer, its seeded/loading marks
 * and its liveness entry go with it, so a deleted session can never come back as
 * a stale row in the chat. When it was the active session the chat is left with
 * nothing bound, which is the honest state — the row no longer exists.
 */
export function removeSession(sessionId: string | number): void {
  const key = String(sessionId);
  sessions.delete(key);
  // The toggle state of a session that no longer exists has nothing left to
  // open: message ids are prefixed with their session, so they prune by prefix.
  for (const messageId of [...reasoningExpanded.keys()]) {
    if (messageId.startsWith(`${key}:`)) reasoningExpanded.delete(messageId);
  }
  transcriptSeeded.delete(key);
  earlier.delete(key);
  transcriptLoading.delete(key);
  liveTimings.delete(key);
  // A row that no longer exists can never be snapshotted again, so its stored
  // tail is not knowledge worth keeping.
  forgetSavedPreview(key);
  statusRevisions.delete(key);
  liveIds.value = liveIds.value.filter((id) => id !== key);
  if (activeSession.value?.sessionId === key) {
    activeSession.value = null;
    activeSessionTitle.value = null;
  }
}
