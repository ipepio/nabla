// Pure rules for universal composer file attachments (text, code, office docs,
// archives, media, and any other binary file), kept out of Vue components so
// `tests/composer-files.test.ts` can pin them directly.
//
// Images (`composer-images.ts`) and text-bearing PDFs (`composer-pdfs.ts`) stay
// on their dedicated channels; every other file — or a PDF/image that falls back
// to a path reference — lives here. Nothing here persists anything: pending
// files live in memory inside `src/lib/composer-attachments.ts` for as long as
// the draft does.

/** How many general files one turn can carry alongside images and PDFs. */
export const COMPOSER_FILE_LIMIT = 10;

/** Largest inline text payload kept per file (256 KiB). */
export const COMPOSER_FILE_MAX_CHARS = 262_144;

/** One general attached file as the composer holds it. */
export interface ComposerFile {
  /** Stable id inside the draft, so a chip can be removed by identity. */
  id: string;
  /** File name shown on the chip and in the transcript label. */
  name: string;
  /** Absolute path on disk when picked/dropped, or `null` for clipboard blobs. */
  path: string | null;
  /** Detected media type. */
  mimeType: string;
  /** File size in bytes. */
  byteLength: number;
  /** Whether `content` holds inline text or the file travels as a path reference. */
  kind: "text" | "binary";
  /** Inline text content when `kind === "text"`, else `null`. */
  content: string | null;
  /** True when `content` is a leading slice of a larger file. */
  truncated: boolean;
  /** Optional note explaining extraction or why content was not inlined. */
  note: string | null;
}

/** Input candidate before rules normalize and accept it. */
export interface FileCandidate {
  name: string;
  path: string | null;
  mimeType: string;
  byteLength: number;
  kind: "text" | "binary";
  content: string | null;
  truncated: boolean;
  note: string | null;
}

/** Why a file was not attached; the caller turns this into a message. */
export type FileRejection = "too-many";

export interface FileLimits {
  count: number;
  maxChars: number;
}

export const DEFAULT_FILE_LIMITS: FileLimits = {
  count: COMPOSER_FILE_LIMIT,
  maxChars: COMPOSER_FILE_MAX_CHARS,
};

let fileSequence = 0;

function nextComposerFileId(): string {
  fileSequence += 1;
  return `file-${fileSequence}`;
}

/**
 * Applies the rules to one candidate file. A rejection returns the existing
 * list unchanged so nothing is half-attached.
 */
export function addComposerFile(
  list: readonly ComposerFile[],
  candidate: FileCandidate,
  limits: FileLimits = DEFAULT_FILE_LIMITS,
): { files: ComposerFile[]; rejection: FileRejection | null } {
  if (list.length >= limits.count) {
    return { files: [...list], rejection: "too-many" };
  }
  const name = candidate.name.trim() === "" ? "file" : candidate.name.trim();
  const mimeType =
    candidate.mimeType.trim() === ""
      ? "application/octet-stream"
      : candidate.mimeType.trim();
  const path =
    candidate.path !== null && candidate.path.trim() !== ""
      ? candidate.path.trim()
      : null;
  const note =
    candidate.note !== null && candidate.note.trim() !== ""
      ? candidate.note.trim()
      : null;

  let content: string | null = null;
  let truncated = candidate.truncated;
  if (candidate.kind === "text" && candidate.content !== null) {
    if (candidate.content.length > limits.maxChars) {
      content = candidate.content.slice(0, limits.maxChars);
      truncated = true;
    } else {
      content = candidate.content;
    }
  }

  return {
    files: [
      ...list,
      {
        id: nextComposerFileId(),
        name,
        path,
        mimeType,
        byteLength: Math.max(0, candidate.byteLength),
        kind: candidate.kind,
        content,
        truncated,
        note,
      },
    ],
    rejection: null,
  };
}

/** The list without one file; an unknown id is a no-op. */
export function removeComposerFile(
  list: readonly ComposerFile[],
  id: string,
): ComposerFile[] {
  return list.filter((file) => file.id !== id);
}

/** Formats bytes concisely for prompt headers without importing UI helpers. */
function formatPromptBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/**
 * The block one attached file becomes inside the turn's wire prompt.
 *
 * Text files inline their content (with a clear truncation footer when sliced)
 * and still include their disk path when known; binary files pass their path,
 * MIME type, and size so the agent can inspect or process them with its tools.
 */
export function filePromptBlock(file: ComposerFile): string {
  const meta = [file.mimeType, formatPromptBytes(file.byteLength)];
  if (file.path !== null) meta.push(`path: ${file.path}`);

  if (file.kind === "text" && file.content !== null) {
    const lines = [`--- File: ${file.name} (${meta.join(", ")}) ---`];
    if (file.note !== null) lines.push(`[note: ${file.note}]`);
    lines.push(file.content);
    if (file.truncated) {
      lines.push(
        file.path !== null
          ? `[... truncated; full file is at ${file.path} ...]`
          : "[... truncated ...]",
      );
    }
    lines.push(`--- end File: ${file.name} ---`);
    return lines.join("\n");
  }

  const lines = [`--- Attached file: ${file.name} (${meta.join(", ")}) ---`];
  if (file.path !== null) {
    lines.push(`Path: ${file.path}`);
  }
  lines.push(
    file.note !== null
      ? `Note: ${file.note}`
      : "Note: Binary file (contents not inlined). Use your tools to inspect or process this file at the path above.",
  );
  lines.push(`--- end Attached file: ${file.name} ---`);
  return lines.join("\n");
}

/** The blocks of every attached file, in attachment order; `""` for none. */
export function filesPromptBlock(files: readonly ComposerFile[]): string {
  return files.map(filePromptBlock).join("\n\n");
}
