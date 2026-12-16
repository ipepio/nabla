import { reactive } from "vue";
import { commandErrorMessage, loadSessionPreview, saveSessionPreview, sessionHistoryPage } from "../../contracts/commands";
import type { PreviewMessage, HistoryCursor, TranscriptMessage, TranscriptRole } from "../../contracts/types";
import { t } from "../i18n";
import { savePreviewOnce } from "../session-refresh";
import {
  hydratePreviewWithTranscript,
  previewIndices,
  previewNeedsHydration,
  type HydratedPreviewMessage,
} from "../preview-hydration";
import { type ResponseMetrics, type ChatMessage, type SessionBuffer } from "./types";
import { nextMessageId, sessions, compactInactiveImages } from "./state";
import { parseTimestampMs } from "./messages";

// A full SQLite preview is itself a tail. Locate its boundary only on demand;
// subsequent pages are strictly disjoint, even for identical repeated turns.
export const earlier = reactive(new Map<string, { before: HistoryCursor | null; preview?: PreviewMessage[] }>());
const readingEarlier = new Set<string>();

export function hasEarlierPage(id: string | null): boolean {
  return id !== null && earlier.has(id);
}

export async function firstPage(id: string, buffer: SessionBuffer, preview = false) {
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
export function reconcileTranscript(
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
export async function paintPreview(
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
export function snapshotPreview(sessionId: string, buffer: SessionBuffer): void {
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
