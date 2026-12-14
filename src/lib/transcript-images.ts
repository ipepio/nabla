import type { PromptImage } from "../contracts/types";

// Only display copies can become blobs. Drafts, the outbound queue and IPC
// always keep PromptImage. Unlike eviction, this preserves old attachments even
// when the file is absent or the turn falls outside the 400-message disk tail.
export type TranscriptImage = PromptImage | Blob;

interface ImageBuffer {
  busy: boolean;
  queue: readonly unknown[];
  transcript: { images?: TranscriptImage[] }[];
}

function compact(image: PromptImage): TranscriptImage {
  try {
    const native = (Uint8Array as typeof Uint8Array & {
      fromBase64?: (input: string) => Uint8Array<ArrayBuffer>;
    }).fromBase64;
    if (native) return new Blob([native(image.data)], { type: image.mimeType });
    // Older WebKit: avoid creating another full-size decoded string alongside
    // the original base64 and the new byte array.
    const parts: BlobPart[] = [];
    const chunkSize = 64 * 1024; // a multiple of four base64 characters
    for (let i = 0; i < image.data.length; i += chunkSize) {
      const decoded = atob(image.data.slice(i, i + chunkSize));
      const bytes = new Uint8Array(decoded.length);
      for (let j = 0; j < decoded.length; j++) bytes[j] = decoded.charCodeAt(j);
      parts.push(bytes);
    }
    return new Blob(parts, { type: image.mimeType });
  } catch {
    return image; // A display optimization must never discard an attachment.
  }
}

/** At most one large image per idle callback. Recheck ownership on every slice:
 * a queued callback must not touch a selected, deleted or newly busy buffer. */
export function createImageCompactor(
  inactive: (id: string) => ImageBuffer | undefined,
  schedule: (callback: () => void) => void,
) {
  const pending = new Set<string>();
  return (id: string) => {
    if (pending.has(id) || !inactive(id)) return;
    pending.add(id);
    let row = 0;
    let index = 0;
    function step() {
      const buffer = inactive(id);
      if (buffer && !buffer.busy && !buffer.queue.length) {
        for (; row < buffer.transcript.length; row++, index = 0) {
          const message = buffer.transcript[row];
          const images = message.images;
          if (!images) continue;
          while (index < images.length) {
            const image = images[index++];
            if (image instanceof Blob || image.data.length < 64 * 1024) continue;
            const blob = compact(image);
            if (blob !== image) {
              const next = images.slice();
              next[index - 1] = blob;
              message.images = next;
            }
            schedule(step);
            return;
          }
        }
      }
      pending.delete(id);
    }
    schedule(step);
  };
}
