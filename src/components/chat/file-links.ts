// Pure file-path recognition for agent replies (Cmd/Ctrl+click to open in Files).
//
// Keeps path detection deterministic and testable without mounting Vue or calling
// Rust. The webview uses this only to decide which inline code spans deserve a
// click handler and hint; Rust (`fs_resolve_entry`) remains the sole authority on
// whether a path actually exists inside the workspace.

const KNOWN_EXTENSIONS = new Set([
  "ts",
  "tsx",
  "mts",
  "cts",
  "js",
  "jsx",
  "mjs",
  "cjs",
  "vue",
  "svelte",
  "astro",
  "html",
  "htm",
  "css",
  "scss",
  "sass",
  "less",
  "json",
  "jsonl",
  "jsonc",
  "md",
  "markdown",
  "mdx",
  "txt",
  "log",
  "csv",
  "tsv",
  "xml",
  "svg",
  "yaml",
  "yml",
  "toml",
  "ini",
  "cfg",
  "conf",
  "env",
  "rs",
  "py",
  "pyi",
  "go",
  "rb",
  "php",
  "java",
  "kt",
  "kts",
  "swift",
  "c",
  "h",
  "cc",
  "cpp",
  "cxx",
  "hpp",
  "cs",
  "sh",
  "bash",
  "zsh",
  "fish",
  "ps1",
  "sql",
  "graphql",
  "gql",
  "prisma",
  "proto",
  "lock",
  "png",
  "jpg",
  "jpeg",
  "gif",
  "webp",
  "bmp",
  "ico",
  "avif",
  "pdf",
  "mp3",
  "wav",
  "ogg",
  "m4a",
  "flac",
  "mp4",
  "webm",
  "mov",
  "mkv",
  "zip",
  "tar",
  "gz",
  "tgz",
  "docx",
  "xlsx",
  "pptx",
  "odt",
  "rtf",
  "db",
  "sqlite",
  "sqlite3",
  "wasm",
]);

const KNOWN_BASENAMES = new Set([
  "Makefile",
  "Dockerfile",
  "Containerfile",
  "Procfile",
  "LICENSE",
  "README",
  "CHANGELOG",
  ".gitignore",
  ".gitattributes",
  ".dockerignore",
  ".env",
  ".env.local",
  ".env.example",
  ".editorconfig",
  ".npmrc",
  ".nvmrc",
]);

/**
 * Extracts a clean file or folder path candidate from an inline code span (or
 * `file://` href), stripping trailing `:line[:col]` or `#L...` anchors.
 * Returns `null` for commands, URLs, globs, flags, version numbers or prose.
 */
export function extractFilePathCandidate(raw: string): string | null {
  let text = raw.trim();
  if (text === "") return null;

  // Strip surrounding single/double quotes when an agent quotes a path.
  if (
    (text.startsWith('"') && text.endsWith('"')) ||
    (text.startsWith("'") && text.endsWith("'"))
  ) {
    text = text.slice(1, -1).trim();
  }
  if (text === "") return null;

  // Unwrap `file://` links, reject all other URI schemes (http, https, mailto, etc.).
  if (/^file:\/\//i.test(text)) {
    text = text.replace(/^file:\/\/(?:localhost)?/i, "");
    try {
      text = decodeURIComponent(text);
    } catch {
      // Keep raw text if percent-encoding is malformed.
    }
    // Normalize Windows drive URI `/C:/foo` -> `C:/foo`.
    if (/^\/[a-zA-Z]:\//.test(text)) {
      text = text.slice(1);
    }
  } else if (/^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.test(text) || /^mailto:/i.test(text)) {
    return null;
  }

  // Strip GitHub-style `#L12` / `#L12-L34` and editor-style `:12` / `:12:4` suffixes.
  text = text.replace(/#L\d+(?:-L?\d+)?$/i, "");
  text = text.replace(/(?::\d+){1,2}$/, "");
  // Strip a trailing slash on directories (`src/components/` -> `src/components`).
  if (text.length > 1 && text.endsWith("/")) {
    text = text.slice(0, -1);
  }
  if (text === "" || text === "/" || text === "." || text === "..") return null;

  // Reject newlines, shell globs, flags, template/code punctuation and control chars.
  if (/[\r\n\t*?<>|"'`$;{}=!]/.test(text)) return null;
  if (text.startsWith("-")) return null;
  // Reject bare numeric ratios/dates like `1920/1080` or `2026/12/06`.
  if (/^\d+(?:\/\d+)+$/.test(text)) return null;

  const hasSlash = text.includes("/") || text.includes("\\");
  const dot = text.lastIndexOf(".");
  const lastSlash = Math.max(text.lastIndexOf("/"), text.lastIndexOf("\\"));
  const hasKnownExt =
    dot > lastSlash + 1 &&
    dot < text.length - 1 &&
    KNOWN_EXTENSIONS.has(text.slice(dot + 1).toLowerCase());

  if (text.includes(" ")) {
    // Allow spaces only when it clearly ends in a known file extension (e.g.
    // `my report.pdf`, `docs/file (1).png`) so commands like `npm run render`
    // or prose snippets are still rejected.
    if (!hasKnownExt) return null;
    return text;
  }

  if (hasSlash) {
    if (!/[a-zA-Z0-9]/.test(text)) return null;
    return text;
  }

  if (KNOWN_BASENAMES.has(text)) return text;
  if (!hasKnownExt) return null;
  return text;
}

/**
 * Whether a pointer click carries the Cmd or Ctrl modifier for opening a file
 * link in the Files drawer.
 */
export function isOpenFileModifier(event: {
  metaKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
}): boolean {
  return (event.metaKey || event.ctrlKey) && !event.altKey;
}
