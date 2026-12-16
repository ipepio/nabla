import { commandErrorMessage, debugLog, openSession, sendPrompt } from "../../contracts/commands";
import type { PromptImage } from "../../contracts/types";
import { queueMessages } from "../preferences";
import { sessionRefresh } from "../session-refresh";
import { type QueuedPrompt, type SessionBuffer } from "./types";
import {
  adoptCommandStatus, ensureBuffer, idle, liveIds, messageSequenceOf,
  nextMessageId, sessionBuffer, sessions, sleeping, statusRevisionOf,
} from "./state";
import { pushUserTurn, dropTranscriptMessage, promptDisplayText, settleQueuedMessage } from "./messages";

// A process may emit both terminal frames. Keep send/drain guards with the
// exact buffer, so removal and reuse of a session ID cannot inherit a lock.
interface TurnState {
  draining: boolean;
  deferred: boolean;
  awaitingRunStart: boolean;
  agentEndDue: boolean;
  deliveredThrough: number;
}

const turns = new WeakMap<SessionBuffer, TurnState>();

export function turnState(buffer: SessionBuffer): TurnState {
  let state = turns.get(buffer);
  if (!state) {
    state = {
      draining: false, deferred: false, awaitingRunStart: false, agentEndDue: false,
      deliveredThrough: 0,
    };
    turns.set(buffer, state);
  }
  return state;
}

// Both entry paths publish the echo before sending. Only a queued failure
// goes back into the queue; a direct failure leaves the composer's draft intact.
async function deliver(
  sessionId: string,
  buffer: SessionBuffer,
  workspaceId: number,
  prompt: QueuedPrompt | Pick<QueuedPrompt, "text" | "images" | "display">,
): Promise<boolean> {
  const queued = "id" in prompt ? prompt : null;
  const state = turnState(buffer);
  const previous = buffer.turnId;
  if (queued) settleQueuedMessage(sessionId, buffer, queued);
  const id = queued?.id ?? pushUserTurn(
    sessionId, buffer, prompt.display ?? promptDisplayText(prompt.text, prompt.images.length), prompt.images,
  );
  buffer.busy = true;
  state.awaitingRunStart = true;
  try {
    await sendPrompt(workspaceId, Number(sessionId), prompt.text, prompt.images);
  } catch (cause) {
    buffer.busy = false;
    buffer.compacting = false;
    state.awaitingRunStart = false;
    dropTranscriptMessage(buffer, id);
    if (!queued) throw cause;
    buffer.turnId = previous;
    buffer.queue.unshift(queued);
    buffer.error = commandErrorMessage(cause);
    return false;
  }
  sessionRefresh.note(workspaceId);
  return true;
}

/**
 * S3: adds one prompt to the session's queue. ChatPanel calls this instead of
 * `sendPrompt` when the composer's submit arrives while the agent is working, so
 * the prompt is kept rather than rejected or sent into a busy session.
 *
 * `workspaceId` is the workspace the caller already knows (the panel always
 * does: it renders a session that belongs to one). Recording it here is what
 * makes the queued prompt addressable later, when the panel may have moved to
 * another workspace or session entirely.
 *
 * The queue strip owns it until delivery moves it into the transcript.
 */
export function enqueuePrompt(
  sessionId: string,
  text: string,
  workspaceId: number | null = null,
  images: PromptImage[] = [],
  display: string | null = null,
): void {
  const prompt = text.trim();
  // S2 of `composer-image-input.md`: an image-only prompt is a prompt.
  if (prompt === "" && images.length === 0) return;
  const buffer = ensureBuffer(sessionId, workspaceId);
  // Queueing does not enter the conversation: the prompt lives in the queue
  // strip above the composer until it is actually handed to pi, which is the
  // moment it becomes a turn in the transcript.
  buffer.queue.push({
    id: nextMessageId(sessionId),
    text: prompt,
    // A copy of the payload: the composer's draft is cleared as soon as the
    // prompt is queued, and the queue is what keeps its images.
    images: [...images],
    // The label the row and the eventual turn show; an attachment-free prompt
    // leaves it to `promptDisplayText`, exactly as before.
    display,
    // Why it waits decides what may drain it: a session that is still spawning
    // has no stdin yet, which is not something the preference can switch off.
    awaitingProcess: buffer.status === "spawning",
  });
  // Debug-only, structure only (no prompt text, no payload): the queue is the
  // half of S3 that has no UI of its own until it drains.
  debugLog(
    `store queue: +1 (${buffer.queue.length} waiting, images=${images.length}, awaitingProcess=${buffer.status === "spawning"}, status=${buffer.status ?? "none"})`,
  );
}

/** How many prompts of one session are waiting; `0` when there are none. */
export function queuedCount(sessionId: string | null): number {
  if (sessionId === null) return 0;
  return sessions.get(sessionId)?.queue.length ?? 0;
}

/**
 * The session exists but its pi is not addressable yet: `start_session` answered
 * `spawning` and the process has not reported `ready` (S1, S4).
 *
 * A prompt typed now cannot be sent — pi's stdin does not exist — so it goes to
 * the session's own queue instead, which drains the moment the process is live.
 * The panel asks this to make that decision in one place, next to the state it
 * reads.
 */
export function isSessionSpawning(sessionId: string | null): boolean {
  return sessionBuffer(sessionId)?.status === "spawning";
}

/**
 * S3: the prompts of one session that are still waiting, oldest first.
 *
 * A copy, not the buffer's own array: the panel renders the list but only
 * `removeQueuedPrompt` may change it. Reading the reactive queue here is what
 * keeps the panel up to date — a computed over this function re-evaluates
 * whenever an entry is added, sent or removed.
 */
export function queuedPrompts(sessionId: string | null): string[] {
  const buffer = sessionBuffer(sessionId);
  if (buffer === null) return [];
  return buffer.queue.map((entry) =>
    entry.display ?? promptDisplayText(entry.text, entry.images.length),
  );
}

/**
 * S3: drops one waiting prompt of a session by position. The human's own undo
 * for a queued item; out-of-range indices are ignored instead of throwing, since
 * the list can shrink on its own when a turn ends and drains it.
 */
export function removeQueuedPrompt(
  sessionId: string | null,
  index: number,
): void {
  const buffer = sessionBuffer(sessionId);
  if (buffer === null) return;
  if (!Number.isInteger(index) || index < 0 || index >= buffer.queue.length) return;
  // `splice` on the reactive array: the queue is mutated in place so every
  // computed watching it (the counter, the list) updates.
  const [removed] = buffer.queue.splice(index, 1);
  // Withdrawing a queued prompt withdraws the muted turn it rendered, so the
  // transcript never keeps a question the human took back.
  if (removed !== undefined) dropTranscriptMessage(buffer, removed.id);
}

/**
 * S3: hands the next queued prompt of a session to pi, after the turn that just
 * ended. Exactly one per turn end, so a queue of three takes three turns — same
 * order the human typed them.
 *
 * Addressability comes first. `send_prompt` takes the (workspace, session) pair,
 * so a session whose workspace is unknown cannot be sent to; the queue is left
 * exactly as it is then, and its first entry goes out on a later turn, once a
 * path that knows the workspace has recorded it. Shifting before that check
 * destroyed the prompt instead — it was reported as sent and never processed.
 * Nothing is written to `buffer.error` either: a workspace that is merely not
 * known yet is not a failure to show the human.
 *
 * At most one prompt per session is on its way at a time. pi closes a turn with
 * `turn_end` *and* `agent_end`, and both land here, so without this guard the
 * second event would drain the next entry while the first is still in flight —
 * two prompts into one process turn. A second entry then waits for the turn its
 * predecessor really starts, which is the "one per turn end" this owns.
 *
 * Two events drain: a finished turn (the usual one) and the process becoming
 * live, which is what releases a prompt typed while pi was still spawning.
 * Which of the two releases an entry is decided by why it was queued: the queue
 * preference governs prompts waiting for a turn, never prompts waiting for the
 * process itself (see `QueuedPrompt.awaitingProcess`).
 */
export function drainQueue(sessionId: string, buffer: SessionBuffer): void {
  const state = turnState(buffer);
  if (state.draining) {
    state.deferred = true;
    return;
  }
  // Only an idle session may start the next queued turn: status churn or a
  // terminal frame that raced the previous send must not talk over work that is
  // still running.
  if (buffer.busy || buffer.compacting) return;
  const workspaceId = buffer.workspaceId;
  if (workspaceId === null) return;
  const head = buffer.queue[0];
  if (head === undefined) return;
  if (!queueMessages.value && !head.awaitingProcess) {
    debugLog(
      `store drain: held (${buffer.queue.length} waiting, queue pref is off)`,
    );
    return;
  }
  const next = buffer.queue.shift();
  if (next === undefined) return;
  // IDs increase in FIFO order. While draining, no other entry can pass us;
  // a failure goes back to the front without advancing the watermark. This
  // also rejects a copied entry without retaining every ID for the session.
  const sequence = messageSequenceOf(next.id);
  if (sequence <= state.deliveredThrough) return;
  state.draining = true;
  const unlock = (sent: boolean) => {
    if (sent) state.deliveredThrough = sequence;
    state.draining = false;
    const deferred = state.deferred;
    state.deferred = false;
    if (sent && deferred && sessions.get(sessionId) === buffer) drainQueue(sessionId, buffer);
  };
  void deliver(sessionId, buffer, workspaceId, next).then(unlock, () => unlock(false));
}

/**
 * Sends one prompt the human typed *now*, and is the only path the panel has to
 * pi — the single place a human turn is recorded, so a prompt can be appended
 * once and once only. The turn is written to the transcript before the bridge is
 * asked (the question is always above its answer, whichever of the two channels
 * arrives first) and the session is marked working at the same moment.
 *
 * Both are rolled back when the send does not land — the entry is removed so no
 * phantom question is left behind, and the flag is lowered so the composer offers
 * send again — and the caller surfaces the reason. The text stays in the
 * composer, so nothing the human typed is lost.
 */
export async function sendUserTurn(
  sessionId: string,
  workspaceId: number,
  text: string,
  images: PromptImage[] = [],
  display: string | null = null,
): Promise<void> {
  const prompt = text.trim();
  // S2 of `composer-image-input.md`: an image-only prompt is a prompt.
  if (prompt === "" && images.length === 0) return;
  const buffer = ensureBuffer(sessionId, workspaceId);
  // A session the runtime no longer hosts — stopped, crashed, or its child
  // gone — has no stdin to receive this prompt: sending would only fail and
  // roll the turn back. The send re-opens the session instead. `open_session`
  // is idempotent, so a live child is reused (a stale liveness hint costs one
  // harmless call) and a dead one is re-spawned, pi reloading its own
  // transcript; a re-opened child answers `spawning`, and the prompt waits in
  // the queue until it reports live — the same drain that carries a prompt
  // typed while a session spawns. Stop is a pause, not a dead end.
  idle.touch(sessionId);
  const retirement = sleeping.get(sessionId);
  if (retirement) await retirement;
  if (!liveIds.value.includes(sessionId)) {
    const revision = statusRevisionOf(sessionId);
    const opened = await openSession(sessionId);
    // Record status before enqueuing so `enqueuePrompt` marks `awaitingProcess`
    // accurately. If a newer status event landed while `openSession` awaited,
    // its revision wins over this snapshot.
    const status = adoptCommandStatus(
      sessionId,
      buffer,
      opened.status,
      revision,
    ).status;
    if (status === "spawning") {
      enqueuePrompt(sessionId, prompt, workspaceId, images, display);
      return;
    }
  }
  await deliver(sessionId, buffer, workspaceId, { text: prompt, images, display });
}
