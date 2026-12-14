// The artifacts an answer mentions, as workspace-relative paths (S4 of
// `odd/tasks/chat-artifact-previews.md`).
//
// WHAT IS SCANNED — the answer's prose, with fenced code blocks removed. A fence
// holds code the model is showing, not files it produced: the install command in a
// `sh` block names paths that are not artifacts of this workspace, so the whole
// block is skipped. Inline code spans are the opposite case and stay: an agent
// writes "saved to `./plots/chart.png`", and dropping the span would drop the
// mention. The span is read like any other token, backticks trimmed off.
//
// SAFETY — this is the boundary between model output and the filesystem, so it is
// a whitelist, never a normalizer. Only `.png`, `.jpg`, `.jpeg`, `.gif`, `.webp`
// and `.pdf` (the extensions `workspace.rs` previews as images/PDF; `.svg` is
// excluded on purpose — it is a document that can carry script). Every candidate
// is decoded ONCE (`decodeURIComponent`), then refused if it carries a backslash,
// a control character, a URL scheme, a `//`, a `..` segment or a dotfile segment.
// Nothing here touches the disk: the caller asks Rust, which is the only thing
// that can say whether the file exists.
//
// WINDOWS SEPARATORS ARE NOT SUPPORTED (the explicit decision of S4): a `\` makes
// the path ambiguous between "one segment with a backslash in the name" and "two
// segments", and guessing is how a path escapes the workspace. Rejecting is the
// honest answer, and the drawer's own `openArtifact` applies the same rule.
//
// ORDER — candidates are collected with the index where they appear and sorted by
// it, so the cards follow the answer's text. Concatenating "all links, then all
// bare paths" would reorder the transcript's mentions for no reason.
//
// DOTFILES — the check runs on the RELATIVE path, after the workspace root was
// stripped. A workspace that itself lives under a dotted directory
// (`/Users/x/.config/demo`) is normal; a dotfile the model wants to open inside it
// is not.

/** The extensions Rust previews as an image or a PDF in the chat (S4). */
const ALLOWED_EXTENSIONS = new Set([
  ".png",
  ".jpg",
  ".jpeg",
  ".gif",
  ".webp",
  ".pdf",
]);

/**
 * The largest input this parser accepts, in characters. An answer longer than
 * this is not prose with mentions in it; scanning it would be work nothing asked
 * for, so the list is simply empty.
 */
const MAX_INPUT = 100_000;

/** The most paths one answer may contribute, so a pathological text stays bounded. */
const MAX_RESULTS = 500;

/** One candidate plus where it appeared, so the result keeps the answer's order. */
interface Candidate {
  /** Character offset of the mention in the scanned text. */
  index: number;
  /** The raw token, before any cleanup (quotes, backticks, URL decoding). */
  raw: string;
}

/** The state of an open fenced code block. */
interface Fence {
  char: "`" | "~";
  length: number;
}

/**
 * The next run of at least three fence characters, at or after `from`.
 *
 * It finds runs anywhere in the line, which is why the two callers decide what a
 * run means: at the start of a line it opens a block (`lineStartFenceAt`), and
 * inside one it only counts when it closes on that same line.
 */
function openingFenceAt(
  line: string,
  from: number,
): (Fence & { index: number; end: number }) | null {
  for (let i = from; i < line.length; i += 1) {
    const char = line[i];
    if (char !== "`" && char !== "~") continue;
    let end = i;
    while (end < line.length && line[end] === char) end += 1;
    if (end - i >= 3) return { char, length: end - i, index: i, end };
    i = end - 1;
  }
  return null;
}

/**
 * The run that closes `open`, at or after `from`: the SAME character, at least as
 * long. A backtick fence is never closed by a tilde run (or the other way round):
 * the two markers exist precisely so a fence can hold the other verbatim.
 */
function closingFenceAt(
  line: string,
  from: number,
  open: Fence,
): { index: number; end: number } | null {
  for (let i = from; i < line.length; i += 1) {
    if (line[i] !== open.char) continue;
    let end = i;
    while (end < line.length && line[end] === open.char) end += 1;
    if (end - i >= open.length) return { index: i, end };
    i = end - 1;
  }
  return null;
}

/**
 * The fence that opens a block at the START of a line: optional indentation, then
 * a run of at least three backticks or tildes.
 *
 * The line-start requirement is what separates a fence from prose. A model that
 * explains Markdown writes “usa ``` para código” in the middle of a sentence; the
 * run is a sequence of characters there, not a delimiter, and treating it as one
 * would swallow the rest of the answer (including the paths after it).
 */
function lineStartFenceAt(
  line: string,
  from: number,
): (Fence & { index: number; end: number }) | null {
  const match = /^[ \t]*(`{3,}|~{3,})/.exec(line.slice(from));
  if (match === null) return null;
  const run = match[1];
  const index = from + match[0].length - run.length;
  return {
    char: run[0] as "`" | "~",
    length: run.length,
    index,
    end: index + run.length,
  };
}

/** One line through the fence stripper, carrying the open-fence state. */
function stripFenceLine(
  raw: string,
  fence: Fence | null,
): { open: Fence | null; out: string } {
  let open = fence;
  let cursor = 0;
  let atLineStart = true;

  if (open !== null) {
    const close = closingFenceAt(raw, 0, open);
    if (close === null) return { open, out: "" }; // still inside the block: the whole line is code
    open = null;
    cursor = close.end;
    atLineStart = false;
  }

  let out = "";
  for (;;) {
    const head = atLineStart ? lineStartFenceAt(raw, cursor) : null;
    const start = head ?? openingFenceAt(raw, cursor);
    if (start === null) {
      out += raw.slice(cursor);
      break;
    }

    out += raw.slice(cursor, start.index);
    const close = closingFenceAt(raw, start.end, start);
    if (close === null) {
      if (head === null) {
        // A run in the middle of a sentence that closes nothing is just text.
        out += raw.slice(start.index);
        break;
      }
      // Opened at the start of a line: the block runs on, dropping what follows.
      open = { char: start.char, length: start.length };
      break;
    }
    cursor = close.end;
    atLineStart = false;
  }
  return { open, out };
}

/**
 * The text with every fenced code block removed.
 *
 * Two shapes of fence are recognised, and they are not the same thing:
 *
 *  - a fence that OPENS A LINE (` ```mermaid `, `  ~~~ `) may run for several
 *    lines; what it holds is code, so it is dropped, and an unclosed one swallows
 *    the rest of the answer because nothing after it is prose any more;
 *  - a fence IN THE MIDDLE of a line only counts when it CLOSES on that same line
 *    (` ```foo``` `). A bare run inside a sentence is text the model wrote about
 *    Markdown, and it must not turn into a fence that eats the paragraph.
 *
 * The character of the opening run is the only thing that can close it, and an
 * info string (` ```mermaid `) is content like any other.
 */
function stripFences(text: string): string {
  const kept: string[] = [];
  let open: Fence | null = null;

  for (const raw of text.split("\n")) {
    const line = stripFenceLine(raw, open);
    open = line.open;
    if (line.out.trim() !== "") kept.push(line.out);
  }

  return kept.join("\n");
}

/**
 * Drops the punctuation that wraps or trails a path in prose: quotes, backticks,
 * angle brackets, and the sentence punctuation an English answer puts right after
 * it. The leading `.` and `/` survive on purpose — they are the path.
 */
function trimToken(raw: string): string {
  let start = 0;
  let end = raw.length;
  while (start < end && "\"'`<(".includes(raw[start])) start += 1;
  while (end > start && "\"'`<>,.;:!?)]}".includes(raw[end - 1])) end -= 1;
  return raw.slice(start, end);
}

/**
 * The target of a Markdown link: `[alt](target "title")`, `[alt](<./a.png>)`.
 *
 * The optional title is separated from the target by whitespace, so the target is
 * the first word (or everything inside `<…>`); the angle brackets are a Markdown
 * escaping device, never part of a file name.
 */
function linkTarget(inner: string): string {
  const trimmed = inner.trim();
  if (trimmed.startsWith("<")) {
    const close = trimmed.indexOf(">");
    if (close !== -1) return trimmed.slice(1, close).trim();
  }
  const space = trimmed.search(/\s/);
  return (space === -1 ? trimmed : trimmed.slice(0, space)).trim();
}

/** `true` for any `..` segment, the one shape a relative path cannot have. */
function hasParentSegment(path: string): boolean {
  return path.split("/").some((segment) => segment === "..");
}

/** `true` for a control character, which no file name needs and a shell fears. */
function hasControlChar(value: string): boolean {
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    if (code < 32 && code !== 9) return true;
    if (code === 127) return true;
  }
  return false;
}

/** `true` for anything a POSIX relative path may not contain (see the module note). */
function isUnsafe(value: string): boolean {
  if (value.includes("\\")) return true;
  if (hasControlChar(value)) return true;
  if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(value)) return true;
  if (value.startsWith("//")) return true;
  if (hasParentSegment(value)) return true;
  return false;
}

/**
 * Decodes a candidate once and answers the decoded form, or `null` when it is not
 * a path this app will touch.
 *
 * Both the raw and the decoded text are validated: `%2e%2e` is a `..` only after
 * decoding, and a `\` can hide behind `%5c`. A malformed escape (`%E0%A4%A`) is a
 * refusal, not a fallback — guessing what the model meant is how a malformed
 * string becomes a file read.
 */
function decodeCandidate(raw: string): string | null {
  const token = trimToken(raw);
  if (token === "") return null;
  if (isUnsafe(token)) return null;
  let decoded: string;
  try {
    decoded = decodeURIComponent(token);
  } catch {
    return null;
  }
  if (isUnsafe(decoded)) return null;
  return decoded;
}

/** The workspace root as a prefix without a trailing separator, or `""`. */
function normalizeRoot(root: string): string {
  let value = root.replace(/\\/g, "/");
  while (value.length > 1 && value.endsWith("/")) value = value.slice(0, -1);
  return value;
}

/** The dot-separated extension of the last segment, lowercased. */
function extensionOf(path: string): string {
  const base = path.split("/").pop() ?? "";
  const dot = base.lastIndexOf(".");
  return dot >= 0 ? base.slice(dot).toLowerCase() : "";
}

/**
 * Markdown links and images, with the range each one occupies.
 *
 * The range matters because the target is usually a bare path too: scanning it
 * again would produce the same mention twice and, worse, could pair the link's
 * target with the punctuation that follows the link.
 */
function collectLinks(text: string): { candidates: Candidate[]; ranges: [number, number][] } {
  const candidates: Candidate[] = [];
  const ranges: [number, number][] = [];
  const re = /!?\[[^\]]*\]\(([^)]*)\)/g;
  let match: RegExpExecArray | null;
  while ((match = re.exec(text)) !== null) {
    ranges.push([match.index, match.index + match[0].length]);
    const target = linkTarget(match[1]);
    if (target !== "") candidates.push({ index: match.index, raw: target });
  }
  return { candidates, ranges };
}

/**
 * Inline code spans, with the range each one occupies. A span is one mention even
 * when its content holds a space, which is why it is read as a whole instead of
 * letting the bare-path scan cut it at the first blank.
 */
function collectCodeSpans(text: string): { candidates: Candidate[]; ranges: [number, number][] } {
  const candidates: Candidate[] = [];
  const ranges: [number, number][] = [];
  const re = /`([^`\n]*)`/g;
  let match: RegExpExecArray | null;
  while ((match = re.exec(text)) !== null) {
    ranges.push([match.index, match.index + match[0].length]);
    const raw = match[1].trim();
    if (raw !== "") candidates.push({ index: match.index, raw });
  }
  return { candidates, ranges };
}

/**
 * A path written as itself: `./plots/chart.png` anywhere in the answer, or a
 * workspace-absolute `/work/demo/reports/a.pdf`.
 *
 * The leading character is consumed but not captured, so the match can only start
 * a token — `x./a.png` and `a/b/./c.png` are not mentions — and the candidate's
 * index is where the path itself begins.
 */
function collectBarePaths(text: string, taken: [number, number][]): Candidate[] {
  const candidates: Candidate[] = [];
  const re = /(?:^|[^a-zA-Z0-9._/])((?:\.\/|\/)[^\s]*)/g;
  let match: RegExpExecArray | null;
  while ((match = re.exec(text)) !== null) {
    const start = match.index + match[0].length - match[1].length;
    const end = match.index + match[0].length;
    if (taken.some(([from, to]) => start < to && end > from)) continue;
    candidates.push({ index: start, raw: match[1] });
  }
  return candidates;
}

/**
 * The workspace-relative path for one decoded mention, or `null` when it is not
 * one: not relative to this workspace, not an allowed extension, or a dotfile.
 */
function toRelativePath(decoded: string, root: string): string | null {
  let relative: string;
  if (decoded.startsWith("./")) {
    relative = decoded.slice(2);
  } else if (decoded.startsWith("/") && root !== "" && decoded.startsWith(root + "/")) {
    relative = decoded.slice(root.length + 1);
  } else {
    return null;
  }
  if (relative === "") return null;
  if (!ALLOWED_EXTENSIONS.has(extensionOf(relative))) return null;
  // Dotfiles are refused on the RELATIVE path, i.e. after the workspace root was
  // stripped: a workspace inside `~/.config` is fine, a `.env` inside it is not.
  if (relative.split("/").some((segment) => segment.startsWith("."))) return null;
  return relative;
}

/**
 * The paths in one already fence-stripped run of scanned text, in document
 * order. Mutates `seen` with the accepted paths and stops at `limit`.
 */
function pathsInScanned(
  scanned: string,
  normRoot: string,
  seen: Set<string>,
  limit: number,
): string[] {
  if (scanned === "" || limit <= 0) return [];

  const links = collectLinks(scanned);
  const spans = collectCodeSpans(scanned);
  const bare = collectBarePaths(scanned, [...links.ranges, ...spans.ranges]);

  const candidates = [...links.candidates, ...spans.candidates, ...bare].sort(
    (left, right) => left.index - right.index,
  );

  const results: string[] = [];
  for (const candidate of candidates) {
    if (results.length >= limit) break;
    const decoded = decodeCandidate(candidate.raw);
    if (decoded === null) continue;
    const relative = toRelativePath(decoded, normRoot);
    if (relative === null) continue;
    if (seen.has(relative)) continue;
    seen.add(relative);
    results.push(relative);
  }

  return results;
}

/**
 * Every artifact the text mentions, as workspace-relative paths, in the order
 * they appear and without duplicates.
 *
 * `root` is the workspace the paths are resolved against: a relative mention
 * needs it only for the workspace-absolute case, and an empty root still accepts
 * `./…` (the drawer resolves those against the active workspace).
 */
export function artifactPaths(text: string, root: string): string[] {
  if (text === "" || text.length > MAX_INPUT) return [];

  const scanned = stripFences(text);
  const normRoot = normalizeRoot(root);
  return pathsInScanned(scanned, normRoot, new Set<string>(), MAX_RESULTS);
}

/**
 * The earliest `[` in `text` that can still become a Markdown link when more
 * lines are appended, or `-1` when no match can reach past the end.
 *
 * A link regex is allowed to span newlines (`[alt\nmore](target)`), so a line
 * ending inside a half-written link is not a safe reuse boundary. Complete
 * matches are skipped first: the regex would consume them left to right before
 * ever starting inside their target, so only the suffix after the last complete
 * match can hold a live partial.
 */
function partialLinkStart(text: string): number {
  const complete = /!?\[[^\]]*\]\(([^)]*)\)/g;
  let from = 0;
  let match: RegExpExecArray | null;
  while ((match = complete.exec(text)) !== null) {
    from = match.index + match[0].length;
  }
  if (from >= text.length) return -1;

  const tail = text.slice(from);
  const lastParen = tail.lastIndexOf(")");
  let firstOpen = -1;
  let targetPartial = -1;
  for (let i = 0; i < tail.length; i += 1) {
    const char = tail[i];
    if (char === "[") {
      if (firstOpen === -1) firstOpen = i;
      continue;
    }
    if (char !== "]") continue;
    if (
      tail[i + 1] === "(" &&
      i + 1 > lastParen &&
      firstOpen !== -1 &&
      targetPartial === -1
    ) {
      targetPartial = firstOpen;
    }
    firstOpen = -1;
  }
  if (targetPartial !== -1) return from + targetPartial;
  return firstOpen !== -1 ? from + firstOpen : -1;
}

/**
 * A parser for one streaming answer. `pathsFor` returns exactly what
 * `artifactPaths` returns for the same text and root, but an append-only delta
 * only reads the lines that arrived since the previous call: fence state is
 * carried forward and a safe prefix of the scanned lines is parsed once and
 * kept. A replacement, truncation or workspace change restarts from scratch.
 *
 * The reuse boundary is a line where no Markdown link can still reach into the
 * new text (see `partialLinkStart`). Code spans and bare paths cannot cross a
 * newline, so those are always line-local. Ambiguous cases (an unclosed `[` or
 * `](` after the last complete link) simply stay in the tail and are re-parsed
 * with it — the fallback is slower, never different.
 */
export interface ArtifactPathCache {
  pathsFor(text: string, root: string): string[];
}

export function createArtifactPathCache(): ArtifactPathCache {
  let previousText: string | null = null;
  let previousRoot: string | null = null;
  let previousAnswer: string[] = [];

  let rawAt = 0;
  let fence: Fence | null = null;
  let pendingScanned = "";
  let settledResults: string[] = [];
  let settledSeen = new Set<string>();

  function resetState(): void {
    rawAt = 0;
    fence = null;
    pendingScanned = "";
    settledResults = [];
    settledSeen = new Set<string>();
  }

  return {
    pathsFor(text: string, root: string): string[] {
      const normRoot = normalizeRoot(root);
      if (text === "" || text.length > MAX_INPUT) {
        resetState();
        previousText = text;
        previousRoot = normRoot;
        previousAnswer = [];
        return previousAnswer;
      }

      if (previousText === text && previousRoot === normRoot) {
        return previousAnswer;
      }

      const canAppend =
        previousText !== null &&
        previousRoot === normRoot &&
        previousText.length <= MAX_INPUT &&
        text.startsWith(previousText);
      if (!canAppend) resetState();

      for (;;) {
        const newline = text.indexOf("\n", rawAt);
        if (newline === -1) break;
        const rawLine = text.slice(rawAt, newline);
        const line = stripFenceLine(rawLine, fence);
        fence = line.open;
        if (line.out.trim() !== "") {
          pendingScanned =
            pendingScanned === "" ? line.out : `${pendingScanned}\n${line.out}`;
        }
        rawAt = newline + 1;
      }

      let keepFrom = pendingScanned.length;
      const partial = partialLinkStart(pendingScanned);
      if (partial !== -1) {
        const lineStart =
          partial === 0
            ? 0
            : pendingScanned.lastIndexOf("\n", partial - 1) + 1;
        keepFrom = lineStart;
      }
      const cut = keepFrom > 0 && partial !== -1 ? keepFrom - 1 : keepFrom;
      if (cut > 0) {
        const piece = pendingScanned.slice(0, cut);
        const added = pathsInScanned(
          piece,
          normRoot,
          settledSeen,
          MAX_RESULTS - settledResults.length,
        );
        settledResults.push(...added);
      }
      pendingScanned =
        keepFrom >= pendingScanned.length ? "" : pendingScanned.slice(keepFrom);

      const rawTail = text.slice(rawAt);
      const tailLine = stripFenceLine(rawTail, fence);
      let tailScanned = pendingScanned;
      if (tailLine.out.trim() !== "") {
        tailScanned =
          tailScanned === ""
            ? tailLine.out
            : `${tailScanned}\n${tailLine.out}`;
      }

      const remaining = MAX_RESULTS - settledResults.length;
      const tailPaths =
        remaining > 0
          ? pathsInScanned(
              tailScanned,
              normRoot,
              new Set(settledSeen),
              remaining,
            )
          : [];
      const answer =
        tailPaths.length === 0
          ? settledResults.slice()
          : settledResults.concat(tailPaths);

      previousText = text;
      previousRoot = normRoot;
      previousAnswer = answer;
      return answer;
    },
  };
}
