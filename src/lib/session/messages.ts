import type { StopReason } from "../../contracts/agent-events";
import type { PromptImage } from "../../contracts/types";
import { appendImageLabel } from "../../components/chat/composer-images";
import { t } from "../i18n";
import { type ResponseMetrics, type ChatMessage, type TurnInterruption, type QueuedPrompt, type SessionBuffer } from "./types";
import { nextMessageId } from "./state";

/**
 * The message id of the turn in progress, minting it on the turn's first delta.
 * One id per turn, shared by the live view and by whatever it flushes into.
 */
export function ensureLiveMessageId(sessionId: string, buffer: SessionBuffer): string {
  buffer.liveMessageId ??= nextMessageId(sessionId);
  return buffer.liveMessageId;
}

interface LiveTimingState {
  startedAt: number | null;
  firstTokenAt: number | null;
  lastAssistantId: string | null;
}

/** Non-reactive per-session timing state so delta arrival stays zero-overhead. */
export const liveTimings = new Map<string, LiveTimingState>();

export function timingOf(sessionId: string): LiveTimingState {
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

export function attachTurnMetrics(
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

export function parseTimestampMs(raw: string | null): number | null {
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
export function flushStreaming(sessionId: string, buffer: SessionBuffer): void {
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
export function recordInterruption(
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
export function pushUserTurn(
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
  buffer.compactionStatus = undefined;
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
export function dropTranscriptMessage(buffer: SessionBuffer, id: string): void {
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
export function promptDisplayText(text: string, imageCount: number): string {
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
export function settleQueuedMessage(
  sessionId: string,
  buffer: SessionBuffer,
  entry: QueuedPrompt,
): void {
  void sessionId;
  // The queued prompt opens its own turn, exactly as a direct send does: its id
  // (minted at enqueue time) becomes the turn id the answer is attributed to.
  buffer.compactionStatus = undefined;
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
