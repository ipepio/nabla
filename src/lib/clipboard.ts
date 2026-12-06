/**
 * Clipboard helpers for the drawer's preview (S6 of
 * `odd/tasks/chat-artifact-previews.md`).
 *
 * Three primitives, in the order the UI falls back through them:
 *
 *  1. `copyTextToClipboard` — the async Clipboard API, then a hidden selection
 *     plus `execCommand("copy")` for the WKWebView contexts where the API is
 *     missing or permission-denied.
 *  2. `copyImageFromUrl` — rasterize whatever the preview is already showing (a
 *     blob URL) into a PNG on the pasteboard. This is the only route for SVG, and
 *     the fallback for raster images when the native path is unavailable.
 *  3. `copyWorkspaceImageToClipboard` — Rust first (`fsCopyImageToClipboard`,
 *     macOS `NSPasteboard`), then (2) on ANY failure.
 *
 * Nothing here throws: an unavailable clipboard is `false`, because a preview is
 * a convenience and a pasteboard problem must never surface as a broken pane.
 * The error string of the command is never inspected — "not macOS", "sandboxed",
 * "the file moved" all mean the same thing to the caller: fall back.
 */
import { fsCopyImageToClipboard } from "@/contracts/commands";

/** Copies text, falling back to a temporary selection. Never rejects. */
export async function copyTextToClipboard(text: string): Promise<boolean> {
  if (text === "") return false;
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return copyTextWithSelection(text);
  }
}

/**
 * The `execCommand` fallback: a read-only textarea off screen, selected, copied,
 * and removed in `finally` whatever the result. It is deprecated, which is
 * exactly why it is second and not first.
 */
function copyTextWithSelection(text: string): boolean {
  if (typeof document === "undefined") return false;
  const area = document.createElement("textarea");
  area.value = text;
  area.readOnly = true;
  area.setAttribute("aria-hidden", "true");
  // Off screen but still selectable: `display: none` would not be.
  area.style.position = "fixed";
  area.style.top = "-1000px";
  area.style.left = "-1000px";
  area.style.opacity = "0";
  document.body.appendChild(area);
  try {
    area.select();
    area.setSelectionRange(0, text.length);
    return document.execCommand("copy");
  } catch {
    return false;
  } finally {
    document.body.removeChild(area);
  }
}

/** Rasterizes `url` (a blob URL or any same-origin image) to a PNG and copies it. */
export async function copyImageFromUrl(url: string): Promise<boolean> {
  if (url === "") return false;
  if (
    typeof ClipboardItem === "undefined" ||
    typeof navigator.clipboard?.write !== "function"
  ) {
    return false;
  }
  try {
    // The ClipboardItem is built SYNCHRONOUSLY, inside the user gesture, with the
    // promise the decoder resolves later. WKWebView (and Safari) reject a write
    // whose item is constructed after an await, because the gesture is gone by
    // then.
    const png = rasterizeToPngBlob(url);
    const item = new ClipboardItem({ "image/png": png });
    await navigator.clipboard.write([item]);
    return true;
  } catch {
    return false;
  }
}

/** Draws `url` on an offscreen canvas and encodes it as a PNG blob. */
function rasterizeToPngBlob(url: string): Promise<Blob> {
  return new Promise<Blob>((resolve, reject) => {
    const image = new Image();
    image.onload = () => {
      const width = image.naturalWidth;
      const height = image.naturalHeight;
      if (width === 0 || height === 0) {
        reject(new Error("image has no size"));
        return;
      }
      const canvas = document.createElement("canvas");
      canvas.width = width;
      canvas.height = height;
      const context = canvas.getContext("2d");
      if (context === null) {
        reject(new Error("no 2d context"));
        return;
      }
      // A transparent PNG keeps its alpha; an SVG without a background is
      // pasted as-is instead of on an invented surface.
      context.drawImage(image, 0, 0, width, height);
      canvas.toBlob((blob) => {
        if (blob === null) {
          reject(new Error("cannot encode png"));
          return;
        }
        resolve(blob);
      }, "image/png");
    };
    image.onerror = () => reject(new Error("cannot decode image"));
    image.src = url;
  });
}

/**
 * Copies one workspace image, preferring the native pasteboard write.
 *
 * `fallbackUrl` is the blob URL the preview already holds, or `null` when there
 * is none (nothing to fall back to, so the answer is simply `false`).
 */
export async function copyWorkspaceImageToClipboard(
  workspace: string,
  relPath: string,
  fallbackUrl: string | null,
): Promise<boolean> {
  try {
    await fsCopyImageToClipboard(workspace, relPath);
    return true;
  } catch {
    if (fallbackUrl === null) return false;
    return copyImageFromUrl(fallbackUrl);
  }
}
