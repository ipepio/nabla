// A session preview paints instantly because it is a few rows of SQLite. It must
// not become a copy of the conversation: pi's JSONL file owns the transcript,
// image payloads included, and the database only keeps the reasoning the file
// never stored plus a `hasImages` marker for turns that carried attachments.
//
// So an image-bearing preview has to borrow its images from pi's file on reopen.
// That is the one place a wrong association would be visible — a thumbnail under
// the wrong turn — so hydration is all-or-nothing: every preview message has to
// match a distinct file message in order, role, text and image presence
// included. If it does not, the caller falls back to the file itself, which is
// always safe even though it loses the preview's reasoning.
import type {
  PreviewMessage,
  PromptImage,
  TranscriptMessage,
  TranscriptRole,
} from "../contracts/types";

/** One preview turn after its images were recovered from pi's file. */
export interface HydratedPreviewMessage {
  role: TranscriptRole;
  text: string;
  reasoning: string | null;
  at: string | null;
  images?: PromptImage[];
}

/** Whether any turn in this snapshot needs its images recovered from the file. */
export function previewNeedsHydration(preview: readonly PreviewMessage[]): boolean {
  return preview.some((message) => message.hasImages === true);
}

/**
 * Reattaches the images pi's JSONL file stored to a preview's turns.
 *
 * Matching walks both lists backwards, because a preview is the newest tail of
 * the conversation: the nearest compatible file message wins, and tool entries
 * or older turns the snapshot never held are skipped. A preview message matches
 * only a file message with the same role, the same image presence, and the same
 * text — the one exception is an image turn, whose preview text is the human's
 * text plus the image-count label the transcript keeps.
 *
 * `null` means no reliable association exists; the caller must use the file as
 * the safe fallback instead of attaching images by position.
 */
export function hydratePreviewWithTranscript(
  preview: readonly PreviewMessage[],
  history: readonly TranscriptMessage[],
): HydratedPreviewMessage[] | null {
  const matches = previewIndices(preview, history);
  if (!matches) return null;
  return preview.map((message, index) => {
    const source = history[matches[index]!]!;
    const hydrated: HydratedPreviewMessage = {
      role: message.role,
      text: message.text,
      reasoning: message.reasoning,
      at: message.at,
    };
    if (source.images !== undefined && source.images.length > 0) {
      hydrated.images = source.images;
    }
    return hydrated;
  });
}

/** Also locates the first snapshot turn when loading earlier pages on demand. */
export function previewIndices(preview: readonly PreviewMessage[], history: readonly TranscriptMessage[]): number[] | null {
  const matches = new Array<number>(preview.length).fill(-1);
  let cursor = history.length - 1;
  for (let index = preview.length - 1; index >= 0; index -= 1) {
    const wanted = preview[index]!;
    while (cursor >= 0 && !sameTurn(wanted, history[cursor]!)) {
      cursor -= 1;
    }
    if (cursor < 0) return null;
    matches[index] = cursor;
    cursor -= 1;
  }
  return matches;
}

function sameTurn(preview: PreviewMessage, history: TranscriptMessage): boolean {
  if (preview.role !== history.role) return false;
  const marked = preview.hasImages === true;
  const images = history.images ?? [];
  if (marked !== images.length > 0) return false;

  const expected = history.text.trim();
  const actual = preview.text.trim();
  // A marked turn's snapshot text always carries the image-count label, so raw
  // text equality is only enough for a text-only turn.
  if (actual === expected) return !marked;
  // The snapshot text of an image turn is the typed text plus its image-count
  // label. Anything else is not a reliable match, whichever language the label
  // was written in: the typed text has to be the prefix and the label's count
  // has to agree with the file's images.
  if (!marked) return false;
  const label = expected === "" ? actual : actual.slice(expected.length + 1);
  if (expected !== "" && !actual.startsWith(`${expected}\n`)) return false;
  return trailingCount(label) === images.length;
}

/** The number a label ends with (`Images: 2`), regardless of its language. */
function trailingCount(label: string): number | null {
  const match = /(\d+)\s*$/.exec(label);
  return match === null ? null : Number(match[1]);
}
