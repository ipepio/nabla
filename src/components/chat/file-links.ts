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
    text = text.replace(/^file:\/\//i, "");
    try {
      text = decodeURIComponent(text);
    } catch {
      // Keep raw decoded text if percent-encoding is malformed.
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

  // Reject whitespace, shell globs, flags, template/code tokens, and control chars.
  if (/[\s*?<>|"'`$;()[\]{}!=]/.test(text)) return null;
  if (text.startsWith("-")) return null;
  // Reject bare numeric ratios/dates like `1920/1080` or `2026/12/06`.
  if (/^\d+(?:\/\d+)+$/.test(text)) return null;

  const hasSlash = text.includes("/") || text.includes("\\");
  if (hasSlash) {
    // Must contain at least one alphanumeric segment character.
    if (!/[a-zA-Z0-9]/.test(text)) return null;
    // Reject obvious CLI subcommand pairs like `foo/bar`? No — `out/poster.png`,
    // `nabla-lauch/src`, `docs/brief.md` all have slashes and are valid paths.
    return text;
  }

  if (KNOWN_BASENAMES.has(text)) return text;

  const dot = text.lastIndexOf(".");
  if (dot <= 0 || dot === text.length - 1) return null;
  const ext = text.slice(dot + 1).toLowerCase();
  if (!KNOWN_EXTENSIONS.has(ext)) return null;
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
