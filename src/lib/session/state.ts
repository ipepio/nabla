import { computed, reactive, ref, watch } from "vue";
import { createImageCompactor } from "../transcript-images";
import { liveSessionIds } from "../../contracts/commands";
import type { RuntimeStatus } from "../../contracts/agent-events";
import type { SessionDto } from "../../contracts/types";
import { IdleSessions } from "../session-idle";
import { type SessionBuffer } from "./types";

/**
 * Id of the next message. Prefixed with the session id so a deleted session's
 * bookkeeping (the reasoning toggle state) can be pruned by prefix, and
 * monotonic — one counter for the whole app run, never reset — so no id is ever
 * reused, inside one session or across sessions. A reused id would make Vue
 * patch the wrong node (or skip one), which is exactly how a message goes
 * missing from a transcript. Everything that needs a message mints it here and
 * nowhere else.
 */
let messageSequence = 0;
export function nextMessageId(sessionId: string): string {
  messageSequence += 1;
  return `${sessionId}:${messageSequence}`;
}

/** Inverse of nextMessageId for in-memory FIFO entries, never transcript IDs from disk. */
export function messageSequenceOf(id: string): number {
  return Number(id.slice(id.lastIndexOf(":") + 1));
}

/** Per-session state, keyed by the session index id in decimal form (S1). */
export const sessions = reactive(new Map<string, SessionBuffer>());

/** The session the chat panel follows, or `null` before the first selection. */
export const activeSession = ref<SessionDto | null>(null);
/** Title of the selected session from the index, when known. */
export const activeSessionTitle = ref<string | null>(null);

/** Id of the active session (S1: the row id, never the workspace). */
export const activeSessionId = computed<string | null>(
  () => activeSession.value?.sessionId ?? null,
);

/**
 * L4: ids with a live process, as last reported by the runtime. The drawer marks
 * them; nothing here infers liveness, it only mirrors `live_session_ids` and the
 * lifecycle events.
 */
export const liveIds = ref<string[]>([]);

export const idle = new IdleSessions();
export const sleeping = new Map<string, Promise<void>>();

/**
 * Ids whose agent is currently doing work. Derived from the buffers, so the
 * drawer shows a spinner on the row that is actually producing output.
 */
export const busyIds = computed<string[]>(() =>
  [...sessions.entries()]
    .filter(([, buffer]) => buffer.busy || buffer.compacting)
    .map(([sessionId]) => sessionId),
);

/**
 * Open/closed state of the reasoning blocks the human toggled, keyed by message
 * id. Collapsed is the default (pi's own setting keeps reasoning hidden), so an
 * entry exists only after an explicit toggle and survives re-renders and session
 * switches for as long as the session lives in this store.
 */
export const reasoningExpanded = reactive(new Map<string, boolean>());

/** Whether a message's reasoning block is open. Collapsed until toggled. */
export function isReasoningExpanded(messageId: string): boolean {
  return reasoningExpanded.get(messageId) === true;
}

/** Flips one message's reasoning block; the state is remembered here, not in a
 * component, so switching sessions does not collapse it. */
export function toggleReasoning(messageId: string): void {
  reasoningExpanded.set(messageId, !isReasoningExpanded(messageId));
}

/** Sessions whose transcript is being read from pi's file (S3, first open). */
export const transcriptLoading = reactive(new Set<string>());

export const compactInactiveImages = createImageCompactor(
  (id) => id === activeSessionId.value || transcriptLoading.has(id) ? undefined : sessions.get(id),
  (step) => {
    if (typeof requestIdleCallback === "function") requestIdleCallback(step);
    else setTimeout(step, 50);
  },
);

watch(activeSessionId, (current, previous) => {
  if (current !== null) idle.touch(current);
  if (previous !== null) {
    idle.touch(previous);
    compactInactiveImages(previous);
  }
});

/**
 * Sessions whose transcript has already been read. Kept beside the buffers (not
 * inside them) so the buffer stays exactly the shape the panel renders and
 * returning to a session does not re-read pi's file. (A session created in this
 * run starts here too: its conversation arrives live, there is nothing older to
 * read back.)
 */
export const transcriptSeeded = new Set<string>();

/**
 * Bumped when a session is created or the selection is dropped: the index gained
 * or lost a row. Per-turn activity does not bump it any more — it goes through
 * `sessionRefresh` (`src/lib/session-refresh.ts`), which names the workspace that
 * changed so the drawer re-reads one open list instead of all of them.
 */
export const sessionGeneration = ref(0);

/** The buffer of one session, or `null` when the store has never seen it. */
export function sessionBuffer(sessionId: string | null): SessionBuffer | null {
  if (sessionId === null) return null;
  return sessions.get(sessionId) ?? null;
}

/**
 * S2 of `composer-inputs.md`: the thinking level pi confirmed for one session, or
 * `null` when it has announced none (a session that just booted, one that never
 * ran). The effort selector falls back to the persisted default in that case —
 * which is exactly the level the spawn passed as `--thinking`.
 */
export function sessionThinkingLevel(
  sessionId: string | null,
): string | null {
  if (sessionId === null) return null;
  return sessions.get(sessionId)?.thinkingLevel ?? null;
}

/** Native follow-up prompt suggestion pushed by an ACP session, or `null`. */
export function sessionPromptSuggestion(
  sessionId: string | null,
): string | null {
  if (sessionId === null) return null;
  return sessions.get(sessionId)?.promptSuggestion ?? null;
}

/** S3: the transcript of a session that is being read for the first time. */
export function isTranscriptLoading(sessionId: string | null): boolean {
  if (sessionId === null) return false;
  return transcriptLoading.has(sessionId);
}

// ── live-process bookkeeping (L4) ────────────────────────────────────────────

/**
 * Whether a status has an addressable process behind it: pi exists and its stdin
 * is there, so a prompt can be handed to it (S1).
 *
 * `spawning` is deliberately *not* live. Creating a session now answers
 * `spawning` immediately and the process is not registered yet, so the row must
 * not wear the live dot before something live exists — the dot arrives with
 * `ready`, from the same event stream it has always read. A prompt typed in the
 * meantime waits in the session's queue (see `drainQueue`).
 */
export function isLive(status: RuntimeStatus): boolean {
  return status === "ready" || status === "running";
}

export function markLive(sessionId: string, status: RuntimeStatus): void {
  const live = isLive(status);
  const known = liveIds.value.includes(sessionId);
  if (live === known) return;
  liveIds.value = live
    ? [...liveIds.value, sessionId]
    : liveIds.value.filter((id) => id !== sessionId);
}

/**
 * Revision of each session's runtime status. Every authoritative status write —
 * an event, an explicit stop confirmation, or a command answer — bumps it.
 * Async command answers capture the revision before their IPC round-trip and
 * apply only when it is unchanged: an event that landed meanwhile (a stop, a
 * crash with its error) is newer than the snapshot the command returns.
 */
export const statusRevisions = new Map<string, number>();

export function statusRevisionOf(sessionId: string): number {
  return statusRevisions.get(sessionId) ?? 0;
}

function bumpStatusRevision(sessionId: string): void {
  statusRevisions.set(sessionId, statusRevisionOf(sessionId) + 1);
}

/** Writes an authoritative runtime status and records its new revision. */
export function writeRuntimeStatus(
  sessionId: string,
  buffer: SessionBuffer,
  status: RuntimeStatus,
  error?: string | null,
): void {
  buffer.status = status;
  if (error !== undefined) buffer.error = error;
  bumpStatusRevision(sessionId);
  markLive(sessionId, status);
}

/**
 * Applies a command's runtime snapshot unless a newer status write happened
 * while the IPC round-trip was in flight. A stale answer changes nothing (no
 * revival of a stopped/crashed session, no clearing of a newer crash error).
 * An otherwise current answer still never downgrades a live status back to
 * `spawning`: the detached boot can report ready before the command answers.
 */
export function adoptCommandStatus(
  sessionId: string,
  buffer: SessionBuffer,
  next: RuntimeStatus,
  revision: number,
  clearError = false,
): { status: RuntimeStatus; applied: boolean } {
  if (statusRevisionOf(sessionId) !== revision) {
    return { status: buffer.status ?? next, applied: false };
  }
  let status = next;
  const current = buffer.status;
  if (next === "spawning" && current !== null && isLive(current)) {
    status = current;
  }
  buffer.status = status;
  if (clearError) buffer.error = null;
  bumpStatusRevision(sessionId);
  markLive(sessionId, status);
  return { status, applied: true };
}

/**
 * L4: re-reads the liveness the runtime reports. Failures keep the previous list
 * instead of claiming every session stopped: this is a hint on a list row, not a
 * decision, and it must never turn an unknown answer into "nothing is running".
 */
export async function refreshLiveSessions(): Promise<string[]> {
  try {
    const ids = await liveSessionIds();
    const prev = liveIds.value;
    if (
      ids.length !== prev.length ||
      ids.some((id, index) => id !== prev[index])
    ) {
      liveIds.value = ids;
    }
    return ids;
  } catch {
    return liveIds.value;
  }
}

/**
 * Creates the buffer for a session the store has not seen yet.
 *
 * `workspaceId` is optional because an event can arrive for a session this store
 * never opened; a later call that does know the workspace fills it in, so the
 * queue of a session learned from an event still becomes sendable.
 */
export function ensureBuffer(sessionId: string, workspaceId: number | null = null): SessionBuffer {
  const existing = sessions.get(sessionId);
  if (existing !== undefined) {
    if (existing.workspaceId === null && workspaceId !== null) {
      existing.workspaceId = workspaceId;
    }
    return existing;
  }
  // `reactive` here keeps the proxy identity stable: the map stores the raw
  // target and hands back this same proxy, so callers may hold either.
  const created = reactive<SessionBuffer>({
    transcript: [],
    streamingText: "",
    streamingReasoning: "",
    liveMessageId: null,
    turnId: null,
    tools: [],
    status: null,
    error: null,
    exitCode: null,
    busy: false,
    compacting: false,
    workspaceId,
    queue: [],
    questions: [],
    // S2 of `composer-inputs.md`: nothing is claimed about the level until pi
    // reports one.
    thinkingLevel: null,
    promptSuggestion: null,
  });
  sessions.set(sessionId, created);
  return created;
}
