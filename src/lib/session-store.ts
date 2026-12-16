// Shared session state (tasks L3/L4 of `odd/tasks/session-lifecycle.md`).
//
// The drawer and the chat panel both need the same answers — which session is
// active, what each session has said, and which ones have a live pi process —
// so the state lives here at module scope: one instance per app, one event
// subscription, every importer reading and writing the same objects.
//
// S4 is the rule this module exists for: switching sessions is a *view* change.
// Nothing here stops, restarts or recreates a process. Each session keeps its
// own buffer, and the single `agent-event` subscription routes every frame by
// `payload.sessionId` — including frames for sessions that are not on screen —
// so a session that lost the focus keeps accumulating its transcript.
//
// S5 falls out of the same shape: `open_session` is idempotent, so a session
// that already runs is reused, never duplicated.
import { computed, reactive, ref, watch } from "vue";
import { createImageCompactor, type TranscriptImage } from "./transcript-images";
import {
  commandErrorMessage,
  debugLog,
  liveSessionIds,
  hibernateSession,
  loadSessionPreview,
  openSession,
  saveSessionPreview,
  sendPrompt,
  sessionHistoryPage,
  startSession,
  subscribeAgentEvents,
} from "../contracts/commands";
import type { AgentEvent, RuntimeStatus, StopReason } from "../contracts/agent-events";
import type {
  PreviewMessage,
  PromptImage,
  SessionDto,
  SessionSummary,
  HistoryCursor,
  TranscriptMessage,
  TranscriptRole,
  UiAnswer,
} from "../contracts/types";
import { appendImageLabel } from "../components/chat/composer-images";
import { t } from "./i18n";
import { queueMessages } from "./preferences";
import {
  extractToolInputSummary,
  extractToolOutputText,
  isShellTool,
  mergeToolName,
} from "./tool-details";
import { indexedTool } from "./tool-index";
import { IdleSessions } from "./session-idle";
import {
  forgetSavedPreview,
  savePreviewOnce,
  sessionRefresh,
} from "./session-refresh";
import {
  hydratePreviewWithTranscript,
  previewIndices,
  previewNeedsHydration,
  type HydratedPreviewMessage,
} from "./preview-hydration";
import { isIntermediateTurnEnd, nextBusyForEvent } from "./turn-lifecycle";

/** One tool call of a session, kept as the compact chip the panel renders. */
export interface ToolEntry {
  toolCallId: string;
  toolName: string;
  state: "running" | "done" | "error";
  /**
   * The human turn this call was made for: the id of the message the human sent
   * (`pushUserTurn`), never the id of an assistant message.
   *
   * This is the attribution the panel groups by (S1/S5 of
   * `chat-turn-groups.md`): one human turn can take a dozen steps, and all of
   * their work belongs to the same disclosure. A call that arrives before any
   * human turn is attributed to its own step, so a chip is never unattributed;
   * the panel then keeps it in the turn it was rendered under.
   */
  turnId: string;
  /**
   * The step the call ran in: the assistant message this call belongs to.
   *
   * Stamped at tool start from `ensureLiveMessageId`, which is the same id the
   * step flushes into, so a tool that started before any text still ends up
   * attributed to the message the step produces. The panel uses it to place the
   * chips next to their own step's reasoning, inside the turn's disclosure.
   */
  stepId: string;
  /**
   * `run_agent` only: the child this call delegated to (H4 of
   * `odd/tasks/subagent-helpers.md`). Absent for every other tool, and half-filled
   * while the call is still on its way — see `SubagentCall`. The helper card in the
   * turn reads it; nothing else does.
   */
  subagent?: SubagentCall;
  /** Concise command or parameter preview from `tool_execution_start` / `update`. */
  input?: string | null;
  /** Tail-capped stdout/stderr/text output streamed from `update` / `end`. */
  output?: string | null;
  /** Whether this tool represents a shell/command execution (`bash`, ACP `execute`, etc.). */
  isShell?: boolean;
}

/**
 * What one `run_agent` call delegated to, as the bridge reported it (H4 of
 * `odd/tasks/subagent-helpers.md`).
 *
 * The call is the only handle the chat has on a child before the child's index row
 * is loaded, so the two halves of the link are stamped where they arrive: `agent`
 * (and the optional run `name`) from the call's own arguments on
 * `tool_execution_start`, `sessionPath` (and the extension's own status word) from
 * the answer's `details` on `tool_execution_end`. A field the event did not carry
 * stays `null` — nothing here is inferred, so the card can say honestly when it
 * cannot point at a child yet.
 */
export interface SubagentCall {
  /** The agent definition the call ran, from its arguments. */
  agent: string | null;
  /** The run name the call asked for, from its arguments (`null` when unnamed). */
  name: string | null;
  /** The child's own pi JSONL file, from the result's details. */
  sessionPath: string | null;
  /** The status word the extension answered with (`running`, `done`, `failed`, …). */
  outcome: string | null;
}

/**
 * One completed entry of a session's transcript, as this UI renders it.
 *
 * It extends pi's own line (`TranscriptMessage`, read back from the JSONL file)
 * with UI-only state: `id` is this store's stable handle on the message and
 * `reasoning` is what pi streamed as `thinking_delta` for the same turn. Neither
 * crosses the contracts seam — the Rust DTOs stay exactly as pi wrote them.
 */
/** Per-response performance & token telemetry attached to an assistant message. */
export interface ResponseMetrics {
  durationMs?: number;
  ttftMs?: number;
  inputTokens?: number;
  outputTokens?: number;
  cacheReadTokens?: number;
  reasoningTokens?: number;
  totalTokens?: number;
  tokensPerSecond?: number;
  costUsd?: number;
}

export interface ChatMessage {
  /** Stable for as long as the store lives; keys the reasoning open/closed state. */
  id: string;
  role: TranscriptRole;
  text: string;
  at: string | null;
  /**
   * The images that travelled with this human turn, as the live send had them or
   * as pi's JSONL file read them back. UI-only state like `reasoning`: the
   * contracts seam keeps the payload in `TranscriptMessage.images`, while the
   * stored preview only marks the turn (`PreviewMessage.hasImages`), and the
   * bubble paints either the wire image or its compact, lossless binary copy.
   */
  images?: TranscriptImage[];
  /**
   * The human turn this entry answered: the id of the human message that opened
   * the exchange (S5 of `chat-turn-groups.md`).
   *
   * Present only on assistant messages this store stamped live. Entries read
   * back from pi's JSONL file and from the stored preview have none — nothing is
   * persisted for it — so the panel derives the groups of a recovered transcript
   * from message order (a `user` line opens a turn) and this field only confirms
   * the attribution of the live ones.
   */
  turnId?: string;
  /** The turn's reasoning, absent when pi streamed none. */
  reasoning?: string;
  /** Timing, token counts, throughput and cost for this assistant reply. */
  metrics?: ResponseMetrics;
  /**
   * Why this turn did not end on its own, when it did not (S3 of
   * `turn-continuity.md`): `aborted`, `length` or `error`, with pi's own
   * explanation when it sent one.
   *
   * It belongs to the turn, not to one of its steps or chips, so the panel can
   * say so beside the exchange and offer to continue it. UI-only state like
   * `reasoning`: nothing about it is persisted, and a transcript recovered from
   * pi's file or from the stored preview carries none.
   */
  interruption?: TurnInterruption;
  /**
   * Present when this entry is a question the agent asked and the human
   * answered (or cancelled), rather than a line of dialogue (S3 of
   * `agent-question-bridge.md`). The panel renders it as the settled card, so
   * the exchange stays in the conversation after the request is gone.
   */
  question?: SettledQuestion;
}

/**
 * Why one turn was cut short (S3 of `turn-continuity.md`), as pi reported it.
 *
 * Only the reasons that mean "this turn did not end on its own" are kept: a
 * normal `stop` or `toolUse`, pi's `pending` placeholder and its own `deferred`
 * queueing announce nothing, and neither does a word from a pi newer than this
 * build — an unknown reason is never guessed into an alarming notice.
 */
export interface TurnInterruption {
  /** pi's word: `aborted` | `length` | `error`. */
  stopReason: StopReason;
  /** What pi said went wrong, for an `error` stop; `null` when it said nothing. */
  errorMessage: string | null;
}

/**
 * One question of the agent's, moved out of "the agent is blocked" into history
 * (S3 of `agent-question-bridge.md`).
 *
 * It carries the request as pi sent it plus what the human did with it, which is
 * enough to render the card read-only: the request id belongs to a protocol
 * exchange that is already closed, so it is not kept.
 */
export interface SettledQuestion {
  /** pi's wire discriminator: `select` | `confirm` | `input` | ... */
  method: string;
  /** The question itself; `""` when pi sent none. */
  title: string;
  /** `select` only, oldest-first as pi sent them; `[]` for every other method. */
  options: string[];
  /** `confirm` only: what exactly was confirmed. */
  message: string | null;
  /** `input` only: the hint the empty field carried. */
  placeholder: string | null;
  /** What the human answered, or `null` when it was cancelled. */
  answer: UiAnswer | null;
}

/**
 * One prompt waiting in a session's queue (S3), with the handle of the pending
 * transcript entry it already owns. The id is minted once, at enqueue time, so
 * the entry that waits and the entry that is finally sent are the same message.
 */
export interface QueuedPrompt {
  /** Id of the transcript entry the human already sees, muted. */
  id: string;
  /** What pi will receive when the queue drains. */
  text: string;
  /**
   * S1-S2 of `odd/tasks/composer-image-input.md`: the images that travel with this
   * prompt, already pi's `ImageContent`. Held in memory while it waits; when it is
   * sent they also enter the turn and pi's JSONL, and the stored preview keeps only
   * a `hasImages` marker for the turn, exactly like an attachment sent directly.
   */
  images: PromptImage[];
  /**
   * S3 of `odd/tasks/composer-tools-pdf.md`: what the queue row and the turn's
   * transcript entry say — the typed text plus a label for the attachments that
   * travel with it. `null` means "derive it from the text and the images", which is
   * what every prompt without a PDF or a tool request keeps doing.
   *
   * The label never carries the PDF's extracted text: the queue keeps the prompt
   * that will be sent and a human-readable name for what came with it.
   */
  display: string | null;
  /**
   * The prompt was typed before its pi process existed (`spawning`), so it waits
   * for the process, not for a turn. It is the one entry a drain may send with
   * the queue preference off: waiting for a process that does not exist yet is
   * never optional, while waiting for a working agent is the preference's own
   * decision.
   */
  awaitingProcess: boolean;
}

/**
 * One question the session's agent is blocked on (S3 of
 * `agent-question-bridge.md`), as the chat renders it.
 *
 * Not a transcript message: it is a live request, not history. It lives in the
 * session's buffer so a question survives switching to another session and back
 * (it belongs to the session that asked it, S3), and it leaves the buffer only
 * when it is answered or when its process can no longer receive an answer.
 *
 * The wire shape comes from `AgentEvent::ExtensionUiRequest`, whose optional
 * fields are normalized here: a card always has a title, an option list and the
 * two method-specific fields, empty or absent rather than undefined.
 */
export interface PendingQuestion {
  /** pi's request id; the answer must echo it verbatim. */
  id: string;
  /** pi's wire discriminator: `select` | `confirm` | `input` | `editor`. */
  method: string;
  /** The question itself; `""` when pi sent none. */
  title: string;
  /** `select` only, oldest-first as pi sent them; `[]` for every other method. */
  options: string[];
  /** `confirm` only: what exactly is being confirmed. */
  message: string | null;
  /** `input` only: the hint shown inside the empty field. */
  placeholder: string | null;
}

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
function nextMessageId(sessionId: string): string {
  messageSequence += 1;
  return `${sessionId}:${messageSequence}`;
}

/**
 * Everything one session has accumulated. One of these exists per session the
 * store has seen, whether or not it is on screen: that is what makes S4 work.
 */
export interface SessionBuffer {
  /** Completed turns, oldest first: seeded from pi's file, then appended live. */
  transcript: ChatMessage[];
  /** The assistant turn being streamed right now; flushed into `transcript`. */
  streamingText: string;
  /**
   * The reasoning pi is streaming for the turn in progress (`thinking_delta`).
   * It is folded into the message `flushStreaming` writes and then cleared: the
   * live field only ever holds the current turn, so a session switch shows a
   * completed turn's reasoning from the transcript and never from here.
   */
  streamingReasoning: string;
  /**
   * Id of the message being streamed. Minted on the turn's first delta and
   * reused by the message it flushes into, so the reasoning block a human opens
   * while it streams stays open once the turn lands in the transcript.
   */
  liveMessageId: string | null;
  /**
   * Id of the human message that opened the turn in progress — its `turnId`.
   *
   * Minted in `pushUserTurn`, so the human message id *is* the turn id: there is
   * no second id space to keep in sync. Every assistant message and every tool
   * chip pushed afterwards is attributed to it, which is what lets the panel
   * fold a whole 13-step turn into one disclosure (S1/S5 of
   * `chat-turn-groups.md`). It names the most recent human turn, so it keeps
   * pointing at it while the turn is being answered.
   */
  turnId: string | null;
  tools: ToolEntry[];
  status: RuntimeStatus | null;
  /** Runtime diagnosis (a crash's stderr tail) or the last command failure. */
  error: string | null;
  /**
   * Exit code of the last `process_exit`, so the status line can say
   * "pi is stopped (exit code N)" as it did before the buffers existed.
   */
  exitCode: number | null;
  /**
   * The agent is doing work for this session right now.
   *
   * This flag is the single authority for "working": the drawer's spinner reads
   * it through `busyIds`, and the chat panel's composer (its stop control, its
   * send/queue decision and its disabled state) derives from the same field, so
   * the two surfaces cannot disagree.
   *
   * It goes up the moment a prompt is handed to pi — `sendUserTurn` and the
   * queue drain raise it *before* the bridge is asked — not on the first delta,
   * because pi working on an accepted prompt produces no event for a while
   * (model latency, a tool's own startup) and the panel used to read that silence
   * as "finished". Streaming and tool events raise it again for the rest of the
   * turn; `turn_end`, `agent_end`, `process_exit`, a stop or a crash lower it, and
   * so does a failed send, so a session is never left stuck working.
   */
  busy: boolean;
  /**
   * Owning workspace, remembered when the session is created, opened, seeded or
   * enqueued into. `send_prompt` takes the pair, so a queued prompt cannot be
   * sent without it; `null` for a session the store only learned about from an
   * event. While it is `null` the queue waits instead of being dropped.
   */
  workspaceId: number | null;
  /**
   * S3 of `chat-preferences-and-queue.md`: prompts the human sent while this
   * session's agent was working, oldest first. Per session, never global — a
   * queue belongs to the conversation it was typed into. One entry is shifted
   * and sent each time a turn ends, so it drains in order. A queue left over
   * after the toggle is turned off simply waits and drains on the next finished
   * turn once it is back on, and so does one whose session cannot be addressed
   * yet: an entry leaves this list only when it is really sent.
   *
   * Each entry already owns its transcript message (see `QueuedPrompt`): the
   * queue only says what is still waiting, it never holds the only copy of a
   * prompt the human typed.
   */
  queue: QueuedPrompt[];
  /**
   * S3: the questions this session's agent is blocked on, in arrival order.
   *
   * A stack, because pi allows any number of concurrent dialogs and each one
   * waits for its own answer: the first question asked is the first card. It is
   * cleared when the process stops or crashes — nobody can answer a dead
   * session — and an answered question is removed by id, never by position.
   */
  questions: PendingQuestion[];
  /**
   * S2 of `composer-inputs.md`: the thinking level pi CONFIRMED for this session
   * (`thinking_level_changed`), or `null` while it has announced nothing.
   *
   * It is the only truth the effort selector renders, because pi clamps a request
   * to what the model accepts: what the UI asked for is a wish, this is the level
   * the agent is really reasoning at. `null` means "pi has not said", which the
   * selector shows as the persisted default rather than inventing a value.
   */
  thinkingLevel: string | null;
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

const idle = new IdleSessions();
const sleeping = new Map<string, Promise<void>>();

// One candidate per existing sidebar tick. The active conversation is protected
// even if no prompt has ever been typed. A return during retirement joins it.
export async function hibernateIdleSession(hasActiveChildren: (id: string) => boolean): Promise<void> {
  if (sleeping.size) return;
  const id = idle.candidate(liveIds.value, (key) => {
    const buffer = sessions.get(key);
    return !buffer || key === activeSessionId.value || buffer.busy ||
      ("compacting" in buffer && buffer.compacting === true) || buffer.queue.length > 0 ||
      buffer.questions.length > 0 || buffer.status === "spawning" || draining.has(key) ||
      awaitingRunStart.has(key) || transcriptLoading.has(key) || hasActiveChildren(key);
  });
  if (!id) return;
  idle.touch(id);
  const job = hibernateSession(Number(id)).then((closed) => {
    if (closed) liveIds.value = liveIds.value.filter((key) => key !== id);
  }).catch(() => { /* An uncertain session stays warm. */ }).finally(() => sleeping.delete(id));
  sleeping.set(id, job);
  await job;
}

/**
 * Ids whose agent is currently doing work. Derived from the buffers, so the
 * drawer shows a spinner on the row that is actually producing output.
 */
export const busyIds = computed<string[]>(() =>
  [...sessions.entries()]
    .filter(([, buffer]) => buffer.busy)
    .map(([sessionId]) => sessionId),
);

/**
 * Open/closed state of the reasoning blocks the human toggled, keyed by message
 * id. Collapsed is the default (pi's own setting keeps reasoning hidden), so an
 * entry exists only after an explicit toggle and survives re-renders and session
 * switches for as long as the session lives in this store.
 */
const reasoningExpanded = reactive(new Map<string, boolean>());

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
const transcriptLoading = reactive(new Set<string>());

const compactInactiveImages = createImageCompactor(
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
const transcriptSeeded = new Set<string>();

// A full SQLite preview is itself a tail. Locate its boundary only on demand;
// subsequent pages are strictly disjoint, even for identical repeated turns.
const earlier = reactive(new Map<string, { before: HistoryCursor | null; preview?: PreviewMessage[] }>());
const readingEarlier = new Set<string>();

export function hasEarlierPage(id: string | null): boolean {
  return id !== null && earlier.has(id);
}

async function firstPage(id: string, buffer: SessionBuffer, preview = false) {
  const page = await sessionHistoryPage(id, null, preview);
  if (sessions.get(id) === buffer && page.before) earlier.set(id, { before: page.before });
  return page.messages;
}

export async function prependEarlierPage(id: string): Promise<void> {
  const cursor = earlier.get(id);
  const buffer = sessions.get(id);
  if (!cursor || !buffer || readingEarlier.has(id)) return;
  readingEarlier.add(id);
  try {
    const page = await sessionHistoryPage(id, cursor.before, !!cursor.preview);
    if (sessions.get(id) !== buffer || earlier.get(id) !== cursor) return;
    let rows = page.messages;
    if (cursor.preview) {
      const start = previewIndices(cursor.preview, rows)?.[0];
      if (start === undefined) {
        // Never prepend an unverified slice over a live transcript.
        buffer.error = t("chat.transcript.historyChanged");
        return;
      }
      rows = rows.slice(0, start);
    }
    if (page.before) earlier.set(id, { before: page.before });
    else earlier.delete(id);
    buffer.transcript.unshift(...rows.map((row, i) => chatMessageFromTranscript(id, row, i, rows)));
    compactInactiveImages(id);
  } catch (error) {
    buffer.error = commandErrorMessage(error);
  } finally {
    readingEarlier.delete(id);
  }
}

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
function isLive(status: RuntimeStatus): boolean {
  return status === "ready" || status === "running";
}

function markLive(sessionId: string, status: RuntimeStatus): void {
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
const statusRevisions = new Map<string, number>();

function statusRevisionOf(sessionId: string): number {
  return statusRevisions.get(sessionId) ?? 0;
}

function bumpStatusRevision(sessionId: string): void {
  statusRevisions.set(sessionId, statusRevisionOf(sessionId) + 1);
}

/** Writes an authoritative runtime status and records its new revision. */
function writeRuntimeStatus(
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
function adoptCommandStatus(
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

/**
 * Creates the buffer for a session the store has not seen yet.
 *
 * `workspaceId` is optional because an event can arrive for a session this store
 * never opened; a later call that does know the workspace fills it in, so the
 * queue of a session learned from an event still becomes sendable.
 */
function ensureBuffer(sessionId: string, workspaceId: number | null = null): SessionBuffer {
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
    workspaceId,
    queue: [],
    questions: [],
    // S2 of `composer-inputs.md`: nothing is claimed about the level until pi
    // reports one.
    thinkingLevel: null,
  });
  sessions.set(sessionId, created);
  return created;
}

/**
 * The message id of the turn in progress, minting it on the turn's first delta.
 * One id per turn, shared by the live view and by whatever it flushes into.
 */
function ensureLiveMessageId(sessionId: string, buffer: SessionBuffer): string {
  buffer.liveMessageId ??= nextMessageId(sessionId);
  return buffer.liveMessageId;
}

interface LiveTimingState {
  startedAt: number | null;
  firstTokenAt: number | null;
  lastAssistantId: string | null;
}

/** Non-reactive per-session timing state so delta arrival stays zero-overhead. */
const liveTimings = new Map<string, LiveTimingState>();

function timingOf(sessionId: string): LiveTimingState {
  let state = liveTimings.get(sessionId);
  if (state === undefined) {
    state = { startedAt: null, firstTokenAt: null, lastAssistantId: null };
    liveTimings.set(sessionId, state);
  }
  return state;
}

function numericField(source: Record<string, unknown>, keys: readonly string[]): number | undefined {
  for (const key of keys) {
    const val = source[key];
    if (typeof val === "number" && Number.isFinite(val) && val >= 0) return val;
  }
  return undefined;
}

function extractUsageFromMessage(message: unknown): Partial<ResponseMetrics> | null {
  if (message === null || typeof message !== "object") return null;
  const usage = (message as Record<string, unknown>).usage;
  if (usage === null || typeof usage !== "object") return null;
  const obj = usage as Record<string, unknown>;
  const inputTokens = numericField(obj, ["input", "inputTokens", "input_tokens"]);
  const outputTokens = numericField(obj, ["output", "outputTokens", "output_tokens"]);
  const cacheReadTokens = numericField(obj, ["cacheRead", "cacheReadTokens", "cache_read_tokens"]);
  const reasoningTokens = numericField(obj, ["reasoning", "reasoningTokens", "reasoning_tokens"]);
  const totalTokens =
    numericField(obj, ["totalTokens", "total_tokens"]) ??
    (inputTokens !== undefined || outputTokens !== undefined || cacheReadTokens !== undefined
      ? (inputTokens ?? 0) + (outputTokens ?? 0) + (cacheReadTokens ?? 0)
      : undefined);
  let costUsd: number | undefined;
  const cost = obj.cost;
  if (cost !== null && typeof cost === "object") {
    costUsd = numericField(cost as Record<string, unknown>, ["total"]);
  }
  if (
    totalTokens === undefined &&
    inputTokens === undefined &&
    outputTokens === undefined &&
    costUsd === undefined
  ) {
    return null;
  }
  return {
    ...(inputTokens !== undefined ? { inputTokens } : {}),
    ...(outputTokens !== undefined ? { outputTokens } : {}),
    ...(cacheReadTokens !== undefined && cacheReadTokens > 0 ? { cacheReadTokens } : {}),
    ...(reasoningTokens !== undefined && reasoningTokens > 0 ? { reasoningTokens } : {}),
    ...(totalTokens !== undefined ? { totalTokens } : {}),
    ...(costUsd !== undefined && costUsd > 0 ? { costUsd } : {}),
  };
}

function attachTurnMetrics(
  sessionId: string,
  buffer: SessionBuffer,
  wireMessage?: unknown,
): void {
  const timing = liveTimings.get(sessionId);
  const now = Date.now();
  const usage = extractUsageFromMessage(wireMessage);
  const startedAt = timing?.startedAt ?? null;
  const firstTokenAt = timing?.firstTokenAt ?? null;

  let target: ChatMessage | undefined;
  if (timing?.lastAssistantId) {
    target = buffer.transcript.find((m) => m.id === timing.lastAssistantId);
  }
  if (target === undefined) {
    for (let i = buffer.transcript.length - 1; i >= 0; i -= 1) {
      const candidate = buffer.transcript[i];
      if (candidate?.role === "assistant") {
        if (buffer.turnId === null || candidate.turnId === buffer.turnId) {
          target = candidate;
        }
        break;
      }
      if (candidate?.role === "user") break;
    }
  }

  if (timing !== undefined) {
    timing.startedAt = null;
    timing.firstTokenAt = null;
    timing.lastAssistantId = null;
  }
  if (target === undefined) return;

  const durationMs =
    startedAt !== null && now >= startedAt ? Math.max(1, now - startedAt) : undefined;
  const ttftMs =
    startedAt !== null && firstTokenAt !== null && firstTokenAt >= startedAt
      ? firstTokenAt - startedAt
      : undefined;
  const outputTokens = usage?.outputTokens;
  const genMs =
    firstTokenAt !== null && now - firstTokenAt >= 50
      ? now - firstTokenAt
      : durationMs;
  const tokensPerSecond =
    outputTokens !== undefined && outputTokens > 0 && genMs !== undefined && genMs >= 50
      ? outputTokens / (genMs / 1000)
      : undefined;

  const next: ResponseMetrics = {
    ...(target.metrics ?? {}),
    ...(usage ?? {}),
    ...(durationMs !== undefined ? { durationMs } : {}),
    ...(ttftMs !== undefined ? { ttftMs } : {}),
    ...(tokensPerSecond !== undefined ? { tokensPerSecond } : {}),
  };
  if (Object.keys(next).length > 0) {
    target.metrics = next;
  }
}

function parseTimestampMs(raw: string | null): number | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (/^\d+$/.test(trimmed)) {
    const num = Number(trimmed);
    if (!Number.isFinite(num)) return null;
    return num > 10_000_000_000 ? num : num * 1000;
  }
  const parsed = Date.parse(trimmed);
  return Number.isNaN(parsed) ? null : parsed;
}

/**
 * Moves the streamed assistant turn into the completed transcript: text and
 * reasoning land as one message, and both live fields are emptied so the next
 * turn starts clean in every session that stayed open off screen.
 */
function flushStreaming(sessionId: string, buffer: SessionBuffer): void {
  const text = buffer.streamingText;
  const reasoning = buffer.streamingReasoning;
  if (text === "" && reasoning === "") return;
  buffer.streamingText = "";
  buffer.streamingReasoning = "";
  // The live id becomes the message's id, so an open reasoning block stays open.
  const id = buffer.liveMessageId ?? nextMessageId(sessionId);
  buffer.liveMessageId = null;
  const message: ChatMessage = {
    id,
    role: "assistant",
    text,
    at: new Date().toISOString(),
  };
  if (reasoning !== "") message.reasoning = reasoning;
  // S5: a step belongs to the human turn it answered. Absent when no human turn
  // opened it (an agent resuming on its own), never invented.
  if (buffer.turnId !== null) message.turnId = buffer.turnId;
  buffer.transcript.push(message);
  timingOf(sessionId).lastAssistantId = id;
}

/**
 * S3 of `turn-continuity.md`: the reasons that mean the turn did not end on its
 * own, and are therefore announced. `stop` and `toolUse` are a normal turn
 * (`toolUse` merely hands the turn to its next step), `pending` is pi's own
 * placeholder for a message still being written and `deferred` is its queueing.
 * A reason from a newer pi is not guessed into a notice either.
 */
function isInterruption(stopReason: StopReason): boolean {
  return (
    stopReason === "aborted" || stopReason === "length" || stopReason === "error"
  );
}

/**
 * S3/S4: records why the turn that just ended stopped, so the panel can say it
 * inside that turn and offer to continue it.
 *
 * It is attached to the turn, never to a step or a chip: the turn it belongs to
 * is the human line that opened it (`buffer.turnId`), which is still there when
 * the cut turn wrote nothing at all — the empty assistant turn is exactly the
 * case this notice exists for. A turn with no opening line (the agent resumed on
 * its own) hangs it on the step that did land; a turn that produced neither gets
 * no notice, because there is nothing on screen to put it beside.
 */
function recordInterruption(
  buffer: SessionBuffer,
  stopReason: StopReason | undefined,
  errorMessage: string | undefined,
): void {
  if (stopReason === undefined || !isInterruption(stopReason)) return;
  const interruption: TurnInterruption = {
    stopReason,
    errorMessage:
      errorMessage === undefined || errorMessage === "" ? null : errorMessage,
  };
  const opener =
    buffer.turnId === null
      ? undefined
      : buffer.transcript.find((message) => message.id === buffer.turnId);
  if (opener !== undefined) {
    opener.interruption = interruption;
    return;
  }
  for (let index = buffer.transcript.length - 1; index >= 0; index -= 1) {
    const message = buffer.transcript[index];
    if (message !== undefined && message.role === "assistant") {
      message.interruption = interruption;
      return;
    }
  }
}

/**
 * Pushes one human turn into the transcript and returns its id. Called from the
 * direct send path and from the queue once a prompt is actually handed to pi.
 */
function pushUserTurn(
  sessionId: string,
  buffer: SessionBuffer,
  text: string,
  images: PromptImage[] = [],
): string {
  const id = nextMessageId(sessionId);
  // S5 of `chat-turn-groups.md`: the human message id *is* the turn id. Minting
  // it here rather than in a second counter is what makes the attribution
  // unambiguous — there is one id per human turn and everything the agent does
  // for it (steps, chips) inherits that same id.
  buffer.turnId = id;
  const entry: ChatMessage = {
    id,
    role: "user",
    text,
    at: new Date().toISOString(),
  };
  // A copy, like the queue: this entry must not share its list with a draft
  // that can still change. The payload itself is immutable base64.
  if (images.length > 0) entry.images = [...images];
  buffer.transcript.push(entry);
  return id;
}

/** Removes one transcript entry by id; a no-op once it is gone. */
function dropTranscriptMessage(buffer: SessionBuffer, id: string): void {
  const index = buffer.transcript.findIndex((message) => message.id === id);
  if (index !== -1) buffer.transcript.splice(index, 1);
}

/**
 * What a transcript entry (or a queued row) says for a prompt that carries
 * images: the typed text, with the image count under it, or the count alone for
 * an image-only turn. The label is still what a transcript line says when the
 * payload itself is not available; when it is, the entry's `images` renders the
 * same attachment as thumbnails.
 */
function promptDisplayText(text: string, imageCount: number): string {
  if (imageCount === 0) return text;
  return appendImageLabel(text, t("chat.message.images", { count: imageCount }));
}

/**
 * Clears the pending mark of a prompt that really went out. This is the whole of
 * the "it was sent" bookkeeping: the message is already in the transcript, in the
 * position the human typed it, so sending it must never add another one.
 *
 * The one exception is a prompt withdrawn while its send was already in flight: pi
 * has it, so it is recorded once here instead of vanishing from the conversation.
 */
/**
 * S3: a queued prompt enters the conversation at the moment it is handed to pi —
 * not before, when it was only waiting in the queue strip above the composer.
 * The queue's id becomes the message id, so the entry and the turn are the same
 * thing and nothing can be duplicated.
 */
function settleQueuedMessage(
  sessionId: string,
  buffer: SessionBuffer,
  entry: QueuedPrompt,
): void {
  void sessionId;
  // The queued prompt opens its own turn, exactly as a direct send does: its id
  // (minted at enqueue time) becomes the turn id the answer is attributed to.
  buffer.turnId = entry.id;
  const message: ChatMessage = {
    id: entry.id,
    role: "user",
    text: entry.display ?? promptDisplayText(entry.text, entry.images.length),
    at: new Date().toISOString(),
  };
  if (entry.images.length > 0) message.images = [...entry.images];
  buffer.transcript.push(message);
}

// ── per-session prompt queue (S3) ────────────────────────────────────────────

/**
 * The queued send in flight for each session, keyed by session id. Only the drain
 * reads it: it keeps one prompt on its way at a time (see `drainQueue`).
 */
const draining = new Map<string, Promise<void>>();

/**
 * Sessions whose a drain was requested while a queued send was still waiting
 * for its IPC answer (a turn ended during that round-trip). Replayed once that
 * send unlocks — and only after a successful send; a failed send puts its prompt
 * back at the front of the queue and waits for the next turn instead.
 */
const drainDeferred = new Set<string>();

/**
 * Sessions whose accepted prompt is waiting for its run to start (`agent_start`,
 * `turn_start` or the first stream/tool frame). An older run's trailing
 * `agent_end` still arrives around a queued drain or a quick follow-up send; it
 * belongs to the previous turn and must not clear the busy flag or close the
 * new turn. Cleared on the new run's first event and on any terminal exit/stop.
 */
const awaitingRunStart = new Set<string>();

/**
 * Sessions whose terminal `turn_end` has not yet been followed by the matching
 * `agent_end`. pi closes one run with both frames, in that order, so this is
 * what tells a trailing `agent_end` apart from the legitimate final frame of a
 * new run — only the former may be ignored.
 */
const agentEndDue = new Set<string>();

/**
 * Queue entries that were already handed to pi, per session. Belt to the
 * `draining` guard: duplicate frames (or a stale listener from a hot reload)
 * must never send the same prompt twice, which is what looked like a loop.
 */
const settledQueueIds = new Map<string, Set<string>>();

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
 * The turn is echoed into the transcript **now**, in the order the human typed
 * it, marked pending — waiting in a queue must never mean invisible. The queue
 * entry carries that message's id, so the send that finally happens only clears
 * the mark (`settleQueuedMessage`) while withdrawing one (`removeQueuedPrompt`)
 * takes the message with it: a prompt is neither duplicated nor orphaned.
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

// ── the agent's questions (S3 of `agent-question-bridge.md`) ────────────────

/**
 * Normalizes one wire request into the shape the card renders. The optional
 * fields of `AgentEvent::ExtensionUiRequest` become empty or absent values here,
 * so a template never has to ask whether a title or an option list exists.
 */
function normalizeQuestion(event: {
  id: string;
  method: string;
  title?: string;
  options?: string[];
  message?: string;
  placeholder?: string;
}): PendingQuestion {
  return {
    id: event.id,
    method: event.method,
    title: event.title ?? "",
    // A copy of pi's array: the card renders it, and the store never hands out a
    // reference into the event the bridge created.
    options: [...(event.options ?? [])],
    message: event.message ?? null,
    placeholder: event.placeholder ?? null,
  };
}

/**
 * S3: the questions of one session still waiting for an answer, in arrival
 * order. A copy, like the queue above: only `resolveQuestion` and the lifecycle
 * may change the list, while the panel only renders it.
 *
 * Reading through the reactive buffer is what keeps the panel live: a question
 * that arrives while the chat is on screen renders without another event, and an
 * answered one disappears the moment it is removed.
 */
export function pendingQuestions(sessionId: string | null): PendingQuestion[] {
  const buffer = sessionBuffer(sessionId);
  if (buffer === null) return [];
  return buffer.questions.map((question) => question);
}

/**
 * S3: the line a settled question contributes when a surface renders plain text
 * instead of the card. The stored preview (`snapshotPreview`) keeps role, text
 * and time only, so reopening a session still shows what was asked and answered
 * even though the structured half of the entry cannot be persisted without
 * changing the contract.
 */
function settledText(question: SettledQuestion): string {
  const headline =
    question.title !== ""
      ? question.title
      : question.message ?? "The agent asked a question.";
  const answer = question.answer;
  if (answer === null || "cancelled" in answer) return `${headline} — cancelled`;
  if ("confirmed" in answer) return `${headline} — ${answer.confirmed ? "Yes" : "No"}`;
  return `${headline} — ${answer.value}`;
}

/**
 * S3: turns one question into a transcript entry. This is how a question leaves
 * the pending stack: answered or cancelled, it settles into the conversation as
 * the human's side of the exchange — the request itself is gone, so an entry
 * that vanished with it would leave the transcript holding one half of a
 * dialogue.
 *
 * The card is read-only from here (`ChatMessage.question`), which is why it does
 * not need a second message kind: it is the same `ChatMessage` the transcript
 * already renders, carrying the settled question as extra UI-only state.
 */
function settleQuestion(
  sessionId: string,
  buffer: SessionBuffer,
  question: PendingQuestion,
  answer: UiAnswer | null,
): void {
  const settled: SettledQuestion = {
    method: question.method,
    title: question.title,
    options: [...question.options],
    message: question.message,
    placeholder: question.placeholder,
    answer,
  };
  const id = nextMessageId(sessionId);
  // The answer opens the turn the agent continues in: the card is a `user` line
  // of the transcript, so it starts a group like any other, and the steps that
  // follow the answer are attributed to it (`ChatMessage.turnId`). Without this
  // the continuation would be stamped with the turn that asked the question and
  // the panel would read the exchange out of order.
  buffer.turnId = id;
  buffer.transcript.push({
    id,
    // The human's side of the exchange: what the conversation gained. A surface
    // without the structured half (the stored preview) then still reads as the
    // human answering the agent.
    role: "user",
    text: settledText(settled),
    at: new Date().toISOString(),
    question: settled,
  });
}

/**
 * S3: drops one answered question by its id and settles it into the transcript
 * with the answer the human gave. The id, not a position: the human can answer
 * the second question first, and a stale answer must never close a different
 * one.
 */
export function resolveQuestion(
  sessionId: string | null,
  requestId: string,
  answer: UiAnswer,
): void {
  const buffer = sessionBuffer(sessionId);
  if (buffer === null || sessionId === null) return;
  const index = buffer.questions.findIndex(
    (question) => question.id === requestId,
  );
  if (index === -1) return;
  const [resolved] = buffer.questions.splice(index, 1);
  if (resolved !== undefined) settleQuestion(sessionId, buffer, resolved, answer);
}

/**
 * Empties the pending stack of a session by settling every question as
 * cancelled. Called on the transitions that make an answer impossible —
 * stopped, crashed, exited — because pi is blocked on an answer that can never
 * reach it, and a question nobody can answer is worse than none.
 *
 * Settling rather than deleting is the whole point: a question the process can
 * no longer receive must not vanish from the conversation either. The stack is
 * emptied only after every entry has been recorded, so a failure in between
 * cannot silently drop one.
 */
function clearQuestions(sessionId: string, buffer: SessionBuffer): void {
  if (buffer.questions.length === 0) return;
  for (const question of [...buffer.questions]) {
    settleQuestion(sessionId, buffer, question, { cancelled: true });
  }
  buffer.questions.splice(0, buffer.questions.length);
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
function drainQueue(sessionId: string, buffer: SessionBuffer): void {
  if (draining.has(sessionId)) {
    drainDeferred.add(sessionId);
    return;
  }
  // Only an idle session may start the next queued turn: status churn or a
  // terminal frame that raced the previous send must not talk over work that is
  // still running.
  if (buffer.busy) return;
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
  // Belt to the guard above: an entry that was already handed to pi is never
  // sent again, whatever the event stream does. Duplicate turn_end frames (or a
  // stale listener from a hot reload) used to look like the agent looping.
  const sent = settledQueueIds.get(sessionId) ?? new Set<string>();
  settledQueueIds.set(sessionId, sent);
  if (sent.has(next.id)) return;
  sent.add(next.id);
  const send = sendQueuedTurn(sessionId, buffer, workspaceId, next).then(
    (sent) => {
      draining.delete(sessionId);
      const deferred = drainDeferred.delete(sessionId);
      if (sent && deferred) drainQueue(sessionId, buffer);
    },
    () => {
      // A failed send already put its prompt back at the front; retrying now
      // would loop on the same failure, so only clear the lock and wait.
      draining.delete(sessionId);
      drainDeferred.delete(sessionId);
    },
  );
  draining.set(sessionId, send);
}

/**
 * Sends one dequeued prompt. Its transcript entry is minted at enqueue time and
 * settled into the visible conversation before the bridge is asked, so a slow
 * IPC round-trip or a session switch during the drain never hides a prompt that
 * already left the queue strip. A failure rolls the entry back to the queue
 * (front, with its id intact so a retry does not duplicate it) and records the
 * reason on the session's error field, which the panel already renders.
 *
 * The session is marked working before the bridge is asked: an accepted prompt is
 * work even while pi produces no event at all.
 */
async function sendQueuedTurn(
  sessionId: string,
  buffer: SessionBuffer,
  workspaceId: number,
  entry: QueuedPrompt,
): Promise<boolean> {
  const previousTurnId = buffer.turnId;
  // The drained prompt becomes the visible turn immediately, exactly like a
  // direct send: a slow IPC round-trip or a switch to another session must not
  // hide a prompt that already left the queue strip. A failure below rolls it
  // back to the waiting queue with its pending state intact.
  settleQueuedMessage(sessionId, buffer, entry);
  buffer.busy = true;
  awaitingRunStart.add(sessionId);
  try {
    await sendPrompt(
      workspaceId,
      Number(sessionId),
      entry.text,
      entry.images,
    );
  } catch (cause) {
    buffer.busy = false;
    awaitingRunStart.delete(sessionId);
    dropTranscriptMessage(buffer, entry.id);
    buffer.turnId = previousTurnId;
    // Allow this entry to be retried on the next drain instead of silently
    // dropping it as already settled.
    settledQueueIds.get(sessionId)?.delete(entry.id);
    buffer.queue.unshift(entry);
    buffer.error = commandErrorMessage(cause);
    debugLog(`store drain: send failed, prompt put back (${buffer.queue.length} waiting)`);
    return false;
  }
  debugLog(
    `store drain: sent one queued prompt (${buffer.queue.length} still waiting, awaitingProcess=${entry.awaitingProcess})`,
  );
  // The drawer sorts by activity, so a queued turn is activity too — of this
  // session's workspace, which is the only list whose order it can move.
  sessionRefresh.note(workspaceId);
  return true;
}

function findTool(buffer: SessionBuffer, toolCallId: string) {
  return indexedTool(buffer.tools, toolCallId);
}

/**
 * The one tool of the subagent extension that spawns a child (`run_agent`, H2 of
 * `odd/tasks/subagent-helpers.md`). The other three — status, cancel, steer — are
 * control calls on children that already exist, so they stay compact chips.
 */
const SUBAGENT_RUN_TOOL = "run_agent";

/** One string field of a wire payload this build only partly models. */
function stringField(source: unknown, key: string): string | null {
  if (source === null || typeof source !== "object") return null;
  const value = (source as Record<string, unknown>)[key];
  return typeof value === "string" && value !== "" ? value : null;
}

/**
 * H4: the child a `run_agent` call names, read from the call's own arguments.
 * Every other tool answers `null`, and so does a call whose arguments this build
 * does not recognize — a card without an agent name is then the honest chip.
 */
function subagentCallOf(toolName: string, args: unknown): SubagentCall | null {
  if (toolName !== SUBAGENT_RUN_TOOL) return null;
  const agent = stringField(args, "agent");
  const name = stringField(args, "name");
  if (agent === null && name === null) return null;
  return { agent, name, sessionPath: null, outcome: null };
}

/**
 * H4: what `run_agent` answered — the child's session file and the extension's own
 * status word — read from the tool result's `details`. `null` for every other tool
 * and for a result that carried none.
 */
function subagentOutcomeOf(
  toolName: string,
  result: unknown,
): { sessionPath: string | null; outcome: string | null } | null {
  if (toolName !== SUBAGENT_RUN_TOOL) return null;
  const details =
    result !== null && typeof result === "object"
      ? (result as Record<string, unknown>).details
      : null;
  const sessionPath = stringField(details, "sessionPath");
  const outcome = stringField(details, "status");
  if (sessionPath === null && outcome === null) return null;
  return { sessionPath, outcome };
}

/**
 * H4: folds one half of a `run_agent` link into what the chip already carries, so
 * a call that started before its result arrived is completed rather than replaced.
 */
function mergeSubagentCall(
  existing: SubagentCall | undefined,
  patch: { sessionPath: string | null; outcome: string | null } | null,
): SubagentCall | undefined {
  if (patch === null) return existing;
  const base: SubagentCall = existing ?? {
    agent: null,
    name: null,
    sessionPath: null,
    outcome: null,
  };
  return {
    ...base,
    sessionPath: patch.sessionPath ?? base.sessionPath,
    outcome: patch.outcome ?? base.outcome,
  };
}

/**
 * Appends one tool chip: the only writer of `buffer.tools`.
 *
 * A chip carries two attributions, and both are stamped here so neither can
 * drift (S5): the *step* it ran in (`ensureLiveMessageId`, the id the step's
 * message flushes into) and the *human turn* it was made for (`buffer.turnId`,
 * minted by `pushUserTurn`). A tool that starts before its step streamed any
 * text mints the step id here and the message reuses it (`flushStreaming`), so a
 * chip is never unattributed.
 */
interface ToolDetailsPatch {
  input?: string | null;
  output?: string | null;
  isShell?: boolean;
}

function pushTool(
  sessionId: string,
  buffer: SessionBuffer,
  toolCallId: string,
  toolName: string,
  state: ToolEntry["state"],
  subagent: SubagentCall | null = null,
  details: ToolDetailsPatch = {},
): void {
  const stepId = ensureLiveMessageId(sessionId, buffer);
  const resolvedName = mergeToolName("", toolName);
  buffer.tools.push({
    toolCallId,
    toolName: resolvedName,
    state,
    // Falls back to the step when no human turn opened the exchange: the panel
    // then keeps the chip in the turn it is rendered under instead of dropping it.
    turnId: buffer.turnId ?? stepId,
    stepId,
    // H4: only a delegation carries this, and only once its arguments are read.
    ...(subagent === null ? {} : { subagent }),
    ...(details.input !== undefined ? { input: details.input } : {}),
    ...(details.output !== undefined ? { output: details.output } : {}),
    ...(details.isShell !== undefined ? { isShell: details.isShell } : {}),
  });
}

/**
 * Closes the turn that just ended: the streaming tail becomes a message, the
 * preview is snapshotted, the drawer is told there was activity and the next
 * queued prompt may go out. `turn_end` and `agent_end` both close a turn, so
 * both come through here; only `turn_end` carries the reason the turn ended.
 */
function finishTurn(sessionId: string, buffer: SessionBuffer): void {
  // Belt to the `done` slice above: a stream that ends without one still lands
  // in the transcript instead of vanishing.
  flushStreaming(sessionId, buffer);
  // The finished turn is exactly what an open will paint next time, so the
  // snapshot is taken here and nowhere else: after the flush, the buffer is the
  // whole conversation including this turn's reasoning. `agent_end` closes the
  // same turn right after `turn_end`, and the snapshot is per tail, so the second
  // close costs nothing (`savePreviewOnce`).
  snapshotPreview(sessionId, buffer);
  // A finished turn is activity the drawer must see, so the row moves up now
  // instead of on the next poll tick. Only its own workspace is noted: the other
  // open lists cannot have changed (S2 of `drawer-responsiveness-oauth.md`).
  sessionRefresh.note(buffer.workspaceId);
  // S3: a finished turn releases the next queued prompt, so nothing ever talks
  // to pi while it is working. Flushing first keeps the conversation in order:
  // the answer lands above the next question. This is one of the two drains; the
  // other is the process becoming live (see `drainQueue`).
  drainQueue(sessionId, buffer);
  compactInactiveImages(sessionId);
}

/** Applies one forwarded pi event to the buffer of the session it belongs to. */
function applyEvent(sessionId: string, event: AgentEvent): void {
  const buffer = ensureBuffer(sessionId);
  // A trailing `agent_end` from the previous run can arrive after a queued
  // prompt was already handed to pi (or after a quick follow-up send). It is
  // ignored only when a terminal `turn_end` is still waiting for its own
  // `agent_end`; the legitimate final `agent_end` of the new run still closes
  // it. The first event of the new run clears the latch; stops and exits clear
  // it too.
  if (
    event.type !== "agent_end" &&
    event.type !== "process_status" &&
    event.type !== "process_exit"
  ) {
    awaitingRunStart.delete(sessionId);
  }
  const staleAgentEnd =
    event.type === "agent_end" &&
    awaitingRunStart.has(sessionId) &&
    agentEndDue.has(sessionId);
  // Busy is "the agent is working for this session", not "a process exists":
  // agent/turn starts, streaming and tool activity raise it; only a terminal
  // `turn_end`, `agent_end`, `process_exit`, or a stopped/crashed process
  // lowers it. Intermediate `turn_end` frames (`stopReason: "toolUse"`) keep
  // `busy` raised so the Stop button and live activity stay steady between steps.
  const nextBusy = nextBusyForEvent(event);
  if (nextBusy !== null && !(staleAgentEnd && nextBusy === false)) {
    buffer.busy = nextBusy;
  }
  switch (event.type) {
    case "agent_start":
    case "turn_start": {
      const timing = timingOf(sessionId);
      timing.startedAt = Date.now();
      timing.firstTokenAt = null;
      timing.lastAssistantId = null;
      return;
    }
    case "message_update": {
      const slice = event.assistantMessageEvent;
      const delta = slice.delta;
      if (delta !== undefined && delta !== "") {
        const timing = timingOf(sessionId);
        const now = Date.now();
        if (timing.startedAt === null) timing.startedAt = now;
        if (timing.firstTokenAt === null) timing.firstTokenAt = now;
        // Both kinds of delta grow the same turn; the kind only decides whether
        // the text is the answer or the reasoning kept behind its own block.
        if (slice.type === "text_delta" || slice.type === "thinking_delta") {
          ensureLiveMessageId(sessionId, buffer);
          if (slice.type === "thinking_delta") buffer.streamingReasoning += delta;
          else buffer.streamingText += delta;
        }
      } else if (slice.type === "done" || slice.type === "error") {
        // The turn is complete on pi's side; the growing tail becomes a message.
        flushStreaming(sessionId, buffer);
      }
      return;
    }
    case "tool_execution_start": {
      const existing = findTool(buffer, event.toolCallId);
      const input = extractToolInputSummary(event.toolName, event.args);
      const shell = isShellTool(event.toolName, event.args);
      if (existing === undefined) {
        pushTool(
          sessionId,
          buffer,
          event.toolCallId,
          event.toolName,
          "running",
          subagentCallOf(event.toolName, event.args),
          { input, isShell: shell },
        );
      } else {
        existing.toolName = mergeToolName(existing.toolName, event.toolName);
        existing.state = "running";
        if (input !== null) existing.input = input;
        if (shell) existing.isShell = true;
      }
      return;
    }
    case "tool_execution_update": {
      const entry = findTool(buffer, event.toolCallId);
      const input = extractToolInputSummary(event.toolName, event.args);
      const output = extractToolOutputText(event.partialResult);
      const shell = isShellTool(event.toolName, event.args);
      if (entry === undefined) {
        pushTool(
          sessionId,
          buffer,
          event.toolCallId,
          event.toolName,
          "running",
          subagentCallOf(event.toolName, event.args),
          { input, output, isShell: shell },
        );
      } else {
        entry.toolName = mergeToolName(entry.toolName, event.toolName);
        entry.state = "running";
        if (input !== null && !entry.input) entry.input = input;
        if (output !== null) entry.output = output;
        if (shell) entry.isShell = true;
      }
      return;
    }
    case "tool_execution_end": {
      const entry = findTool(buffer, event.toolCallId);
      const outcome = subagentOutcomeOf(event.toolName, event.result);
      const output = extractToolOutputText(event.result);
      if (entry === undefined) {
        // A call this store never saw start (a bridge attached mid-turn): the
        // result still carries the child's file, so the card links where it can.
        pushTool(
          sessionId,
          buffer,
          event.toolCallId,
          event.toolName,
          event.isError ? "error" : "done",
          mergeSubagentCall(undefined, outcome) ?? null,
          { output, isShell: isShellTool(event.toolName) },
        );
      } else {
        entry.toolName = mergeToolName(entry.toolName, event.toolName);
        entry.state = event.isError ? "error" : "done";
        if (output !== null) entry.output = output;
        const linked = mergeSubagentCall(entry.subagent, outcome);
        if (linked !== undefined) entry.subagent = linked;
      }
      return;
    }
    case "turn_end":
      if (isIntermediateTurnEnd(event)) {
        // An intermediate tool step finished and the agent loop is about to
        // invoke the model for the next step. Commit any unflushed text for
        // this step without lowering `busy` or draining the prompt queue.
        flushStreaming(sessionId, buffer);
        attachTurnMetrics(sessionId, buffer, event.message);
        return;
      }
      // S3 of `turn-continuity.md`: the turn that just ended may have been cut,
      // and pi sends the reason with it. Recorded as the turn closes, so the
      // notice and its button are part of that turn from the start.
      recordInterruption(buffer, event.stopReason, event.errorMessage);
      flushStreaming(sessionId, buffer);
      attachTurnMetrics(sessionId, buffer, event.message);
      // pi sends `agent_end` right after this frame; remember it so a new send
      // that lands in between is not mistaken for that trailing frame.
      agentEndDue.add(sessionId);
      finishTurn(sessionId, buffer);
      return;
    case "agent_end":
      agentEndDue.delete(sessionId);
      if (staleAgentEnd) return;
      awaitingRunStart.delete(sessionId);
      flushStreaming(sessionId, buffer);
      attachTurnMetrics(sessionId, buffer);
      finishTurn(sessionId, buffer);
      return;
    case "process_status": {
      const previous = buffer.status;
      writeRuntimeStatus(sessionId, buffer, event.status, event.error ?? null);
      // S3: a question only exists while the process that asked it is alive. pi
      // stays blocked on an answer that can no longer arrive, so the question
      // settles as cancelled instead of waiting for a human who cannot be heard.
      if (event.status === "stopped" || event.status === "crashed") {
        awaitingRunStart.delete(sessionId);
        agentEndDue.delete(sessionId);
        clearQuestions(sessionId, buffer);
      }
      // A prompt typed while pi was still booting waits in the queue (its stdin
      // does not exist yet). The transition into a live process is what drains
      // it, so the prompt the human typed into a session that was still starting
      // goes out on its own instead of waiting for a turn that never began.
      if (!isLive(previous ?? "stopped") && isLive(event.status)) {
        drainQueue(sessionId, buffer);
      }
      return;
    }
    case "process_exit":
      buffer.exitCode = event.code ?? null;
      awaitingRunStart.delete(sessionId);
      agentEndDue.delete(sessionId);
      // The question bridge dies with the child (S3): no process, no answer.
      clearQuestions(sessionId, buffer);
      liveIds.value = liveIds.value.filter((id) => id !== sessionId);
      return;
    case "extension_ui_request": {
      // One card per request id: pi allows concurrent dialogs, so the list is a
      // stack, but a duplicated frame (a stale hot-reload listener) must never
      // ask the same question twice.
      if (buffer.questions.some((question) => question.id === event.id)) return;
      buffer.questions.push(normalizeQuestion(event));
      return;
    }
    case "thinking_level_changed": {
      // S2 of `composer-inputs.md`: pi's confirmation, not the UI's wish — it
      // clamps a requested level to what the model accepts, and it also changes
      // the level on its own (a model switch, a cycle).
      buffer.thinkingLevel = event.level;
      return;
    }
    default:
      // A fresh turn no longer discards the previous one's chips: each entry
      // carries its `turnId` (the human turn) and its `stepId` (the assistant
      // message), so the panel folds a finished turn's work into one collapsed
      // row with that turn instead of losing it. Only the step in progress keeps
      // its chips expanded, which is where they are informative.
      return;
  }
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
 * Whether a persisted message and a live UI message describe the same turn.
 * Plain text matches verbatim. A user turn carrying images may be labelled by
 * the UI (`text\nImages: N`) while pi's JSONL stores only the raw text, so the
 * image count and the base text are compared as well.
 */
function matchesIncoming(
  incoming: { role: TranscriptRole; text: string; images?: readonly unknown[] },
  live: ChatMessage,
): boolean {
  if (incoming.role !== live.role) return false;
  if (incoming.text === live.text) return true;
  const incomingImages = incoming.images?.length ?? 0;
  const liveImages = live.images?.length ?? 0;
  if (incoming.role === "user" && incomingImages > 0 && liveImages === incomingImages) {
    return (
      incoming.text === "" ||
      live.text === incoming.text ||
      live.text.startsWith(`${incoming.text}\n`)
    );
  }
  return false;
}

/**
 * Reconciles persisted history into a session's live buffer without replacing
 * what is already there (S3/S4).
 *
 * `incoming` is chronological and may be older than the buffer (first paint),
 * or end with the turn that is still only optimistic in the buffer. Only that
 * boundary overlap is deduplicated, and live objects are kept — ids, reasoning,
 * metrics — so Vue keys and open disclosures survive while older history is
 * prepended. Distinct repeated prompts stay separate. New entries get an id
 * here, at the one place message ids are minted.
 */
function findBoundaryOverlap<T extends { role: TranscriptRole; text: string; images?: readonly unknown[] }>(
  incoming: readonly T[],
  live: readonly ChatMessage[],
): number {
  const max = Math.min(incoming.length, live.length);
  for (let size = max; size > 0; size -= 1) {
    let matched = true;
    for (let offset = 0; offset < size; offset += 1) {
      const item = incoming[incoming.length - size + offset];
      const candidate = live[offset];
      if (
        item === undefined ||
        candidate === undefined ||
        !matchesIncoming(item, candidate)
      ) {
        matched = false;
        break;
      }
    }
    if (matched) return size;
  }
  return 0;
}

function mergeIncomingHistory<T extends { role: TranscriptRole; text: string; images?: readonly unknown[] }>(
  buffer: SessionBuffer,
  incoming: readonly T[],
  make: (item: T, index: number) => ChatMessage,
): void {
  if (incoming.length === 0) return;
  const live = buffer.transcript;
  if (live.length === 0) {
    buffer.transcript = incoming.map((item, index) => make(item, index));
    return;
  }
  // Only a confirmed overlap at the boundary is a duplicate: the tail of the
  // persisted history must equal the head of what is already live. Matching
  // repeated text anywhere would erase distinct prompts (an older "hello" and
  // its reply must stay before a new live "hello").
  const overlap = findBoundaryOverlap(incoming, live);
  const older =
    overlap === 0 ? incoming : incoming.slice(0, incoming.length - overlap);
  buffer.transcript = [...older.map((item, index) => make(item, index)), ...live];
}

/** Converts one pi JSONL line into a UI transcript entry with a stable id. */
function chatMessageFromTranscript(
  sessionId: string,
  message: TranscriptMessage,
  idx: number,
  history: readonly TranscriptMessage[],
): ChatMessage {
  const entry: ChatMessage = {
    id: nextMessageId(sessionId),
    role: message.role,
    text: message.text,
    at: message.at,
  };
  if (message.images !== undefined && message.images.length > 0) {
    entry.images = message.images;
  }
  if (message.role === "assistant" && message.usage) {
    const u = message.usage;
    const metrics: ResponseMetrics = {
      inputTokens: u.inputTokens,
      outputTokens: u.outputTokens,
      ...(u.cacheReadTokens > 0 ? { cacheReadTokens: u.cacheReadTokens } : {}),
      ...(u.reasoningTokens > 0 ? { reasoningTokens: u.reasoningTokens } : {}),
      totalTokens: u.totalTokens,
      ...(u.costUsd > 0 ? { costUsd: u.costUsd } : {}),
    };
    const prev = idx > 0 ? history[idx - 1] : undefined;
    const startMs = prev ? parseTimestampMs(prev.at) : null;
    const endMs = parseTimestampMs(message.at);
    if (startMs !== null && endMs !== null) {
      const diff = endMs - startMs;
      if (diff >= 100 && diff <= 3_600_000) {
        metrics.durationMs = diff;
        if (u.outputTokens > 0) {
          metrics.tokensPerSecond = u.outputTokens / (diff / 1000);
        }
      }
    }
    entry.metrics = metrics;
  }
  return entry;
}

/** Seeds or reconciles a buffer with the history pi already has on disk (S3). */
function reconcileTranscript(
  sessionId: string,
  buffer: SessionBuffer,
  history: TranscriptMessage[],
): void {
  mergeIncomingHistory(buffer, history, (message, index) =>
    chatMessageFromTranscript(sessionId, message, index, history),
  );
}

// ── the session preview: first paint before pi boots ─────────────────────────

/**
 * How many trailing messages a snapshot keeps. Enough to paint the conversation
 * the human was looking at, few enough that the snapshot stays one small row;
 * Rust enforces the same bound on its side.
 */
const PREVIEW_MESSAGE_LIMIT = 30;

/** What `paintPreview` did with the snapshot and what the caller still owes it. */
interface PreviewPaint {
  /** The buffer already holds the conversation; do not read the file. */
  painted: boolean;
  /**
   * The file read `paintPreview` already did when an image-bearing snapshot
   * could not be hydrated. The caller must reconcile it instead of a second read.
   */
  history: TranscriptMessage[] | null;
}

/** Reconciles preview turns into a buffer without replacing live messages. */
function paintPreviewTurns(
  sessionId: string,
  buffer: SessionBuffer,
  turns: readonly HydratedPreviewMessage[],
): void {
  mergeIncomingHistory(buffer, turns, (message) => {
    const entry: ChatMessage = {
      id: nextMessageId(sessionId),
      role: message.role,
      text: message.text,
      at: message.at,
    };
    if (message.images !== undefined && message.images.length > 0) {
      entry.images = message.images;
    }
    // `reasoning` is only present when it is real: an empty string would render
    // an empty block the human could open.
    if (message.reasoning !== null && message.reasoning !== "") {
      entry.reasoning = message.reasoning;
    }
    return entry;
  });
}

/** A snapshot turn without its images: the text/reasoning fast path. */
function withoutImages(
  preview: readonly PreviewMessage[],
): HydratedPreviewMessage[] {
  return preview.map((message) => ({
    role: message.role,
    text: message.text,
    reasoning: message.reasoning,
    at: message.at,
  }));
}

/**
 * Paints the session's stored preview into its buffer, if Rust has one worth
 * painting.
 *
 * The precedence rule starts here and is decided by Rust: a preview comes back
 * only when pi's JSONL file has not outgrown the snapshot (`load_session_preview`),
 * so a painted preview is *at least as fresh as the file* and, unlike the file, it
 * carries each turn's reasoning. Live turns already in the buffer stay untouched;
 * reconciliation adds only what the snapshot has and the buffer does not. When the
 * preview is absent, unusable or stale, nothing is painted and the file fills the
 * gap exactly as it did before previews existed.
 *
 * A text-only snapshot still paints without touching the disk. Only a snapshot
 * marked `hasImages` reads pi's file first: the marker says the conversation has
 * attachments whose base64 deliberately never entered SQLite, so the file is the
 * only place to recover them. If every snapshot turn matches a file turn the
 * snapshot keeps its text and reasoning and gains the images; otherwise the file
 * paints alone, because a guessed association would put a thumbnail under the
 * wrong turn.
 */
async function paintPreview(
  sessionId: string,
  buffer: SessionBuffer,
): Promise<PreviewPaint> {
  let preview: PreviewMessage[] | null;
  try {
    preview = await loadSessionPreview(Number(sessionId));
  } catch {
    // A preview is an optimization, never the transcript: a failed read leaves
    // the file read to paint the conversation.
    return { painted: false, history: null };
  }
  if (preview === null || preview.length === 0) {
    return { painted: false, history: null };
  }
  if (!previewNeedsHydration(preview)) {
    if (preview.length >= PREVIEW_MESSAGE_LIMIT && sessions.get(sessionId) === buffer) {
      earlier.set(sessionId, { before: null, preview });
    }
    paintPreviewTurns(sessionId, buffer, withoutImages(preview));
    return { painted: true, history: null };
  }

  let history: TranscriptMessage[] = [];
  try {
    history = await firstPage(sessionId, buffer, true);
  } catch {
    // No file to read: the snapshot's text and reasoning are still better than
    // an empty conversation, so paint them without the unavailable images.
  }
  if (history.length === 0) {
    paintPreviewTurns(sessionId, buffer, withoutImages(preview));
    return { painted: true, history: null };
  }
  const hydrated = hydratePreviewWithTranscript(preview, history);
  if (hydrated === null) {
    // Reliable hydration is impossible; the file is the safe fallback and it
    // already carries the images. The caller seeds it without a second read.
    return { painted: false, history };
  }
  if (preview.length >= PREVIEW_MESSAGE_LIMIT && sessions.get(sessionId) === buffer) {
    earlier.set(sessionId, { before: null, preview });
  }
  paintPreviewTurns(sessionId, buffer, hydrated);
  return { painted: true, history: null };
}

/**
 * Snapshots the newest turns of a session so its next open paints instantly
 * (`mostrar los últimos mensajes y por detrás, abrir la sesión`).
 *
 * Called after every finished turn (`turn_end`/`agent_end`, once the streaming
 * tail has been flushed into the transcript), because that is the only moment the
 * buffer is a complete conversation. The buffer is the source and not pi's file:
 * it still holds the reasoning pi streamed, which the file never stored.
 *
 * Best-effort and fire-and-forget: a failed save resolves to silence and is never
 * surfaced, because a preview must never break the turn that produced it.
 *
 * Two events can snapshot the same turn (`turn_end` then `agent_end`), and they
 * send the same tail. That duplicate is skipped by `savePreviewOnce`, which
 * remembers the tail it last stored per session: the payload is not serialized
 * and the row is not rewritten twice for one fact, while a turn that really moved
 * the conversation still produces a different tail and is written.
 */
function snapshotPreview(sessionId: string, buffer: SessionBuffer): void {
  if (buffer.transcript.length === 0) return;
  const messages: PreviewMessage[] = buffer.transcript
    .slice(-PREVIEW_MESSAGE_LIMIT)
    // The UI-only id is stripped: it means nothing outside this app run, and the
    // contract carries role, text, reasoning and time. An image turn contributes
    // only a marker — the base64 stays in pi's file and is hydrated on reopen.
    .map((message) => ({
      role: message.role,
      text: message.text,
      reasoning: message.reasoning ?? null,
      at: message.at,
      ...((message.images?.length ?? 0) > 0 ? { hasImages: true } : {}),
    }));
  void savePreviewOnce(sessionId, messages, (tail) =>
    saveSessionPreview(Number(sessionId), tail),
  ).catch(() => {
    /* best effort: pi's file is the transcript, this is only a head start */
  });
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
export async function selectSession(session: SessionSummary): Promise<void> {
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
    if (live.includes(sessionId)) return;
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
export async function newSession(workspaceId: number): Promise<SessionDto> {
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
  if (activeSession.value === selectionBefore) {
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
  // A send that was still on its way for a session that no longer exists must not
  // keep a later session with the same id from draining its own queue.
  draining.delete(key);
  settledQueueIds.delete(key);
  awaitingRunStart.delete(key);
  agentEndDue.delete(key);
  drainDeferred.delete(key);
  statusRevisions.delete(key);
  liveIds.value = liveIds.value.filter((id) => id !== key);
  if (activeSession.value?.sessionId === key) {
    activeSession.value = null;
    activeSessionTitle.value = null;
  }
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
  const id = pushUserTurn(
    sessionId,
    buffer,
    display ?? promptDisplayText(prompt, images.length),
    images,
  );
  buffer.busy = true;
  awaitingRunStart.add(sessionId);
  try {
    await sendPrompt(workspaceId, Number(sessionId), prompt, images);
  } catch (cause) {
    buffer.busy = false;
    awaitingRunStart.delete(sessionId);
    dropTranscriptMessage(buffer, id);
    throw cause;
  }
  // The human turn moved this session's `updated_at`: one workspace's rows
  // changed, not every open list.
  sessionRefresh.note(workspaceId);
}

/**
 * Confirms a lifecycle transition the user asked for (an explicit stop) with the
 * runtime's own answer instead of assuming the transition landed. A process that
 * is stopped or crashed is not working, so the busy flag follows it: an explicit
 * stop must clear the spinner even when no turn ever ends.
 */
export function recordSessionStatus(
  sessionId: string,
  status: RuntimeStatus,
  error: string | null,
): void {
  const buffer = ensureBuffer(sessionId);
  writeRuntimeStatus(sessionId, buffer, status, error);
  if (status === "stopped" || status === "crashed") {
    // A session that is stopped or crashed is not working, and every pending
    // question became unanswerable with the process that asked it (S3): pi stays
    // blocked on an answer that can never arrive, so each one settles as
    // cancelled instead of disappearing.
    buffer.busy = false;
    awaitingRunStart.delete(sessionId);
    agentEndDue.delete(sessionId);
    clearQuestions(sessionId, buffer);
  } else if (buffer.busy) {
    // S2 of `turn-continuity.md`: the stop settled and the session survived (a
    // stop is a pause, not a kill), so no `process_status` transition will lower
    // the spinner. This function only runs for a transition the human asked for,
    // so the reason is not in doubt — it was stopped by hand — and the turn that
    // ends here is still a turn: it says "you stopped this turn" and offers to
    // continue it, even when pi closed the run without a `turn_end` of its own
    // (a retry or a compaction ends the run before any turn).
    buffer.busy = false;
    flushStreaming(sessionId, buffer);
    recordInterruption(buffer, "aborted", undefined);
    // The open questions die with the turn that asked them: pi aborted the tool
    // call that was waiting, so an answer can no longer reach it. Settling them
    // as cancelled is the same rule the stopped-process path follows, and it is
    // what gives the composer back instead of leaving a card nobody can close.
    clearQuestions(sessionId, buffer);
  }
}
