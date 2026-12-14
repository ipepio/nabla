// Pure helpers for rendering fenced code blocks in the chat transcript:
// fence info parsing (optional file path + language), short badge labels,
// tokenizer extension mapping, and unified diff line classification.
import { extensionOf, tokenizeCodeLine, type CodeToken } from "../tools/file-preview.ts";

export type DiffLineKind = "add" | "remove" | "hunk" | "meta" | "context";

export interface ParsedFenceInfo {
  /** First token of the fence info string (language tag), or `""`. */
  language: string;
  /** Optional file path carried after the language tag (e.g. ```ts src/app.ts). */
  filename: string | null;
}

const LANGUAGE_ALIASES: Record<string, { ext: string; badge: string }> = {
  ts: { ext: "ts", badge: "TS" },
  typescript: { ext: "ts", badge: "TS" },
  tsx: { ext: "tsx", badge: "TSX" },
  js: { ext: "js", badge: "JS" },
  javascript: { ext: "js", badge: "JS" },
  jsx: { ext: "jsx", badge: "JSX" },
  mjs: { ext: "mjs", badge: "JS" },
  cjs: { ext: "cjs", badge: "JS" },
  vue: { ext: "vue", badge: "VUE" },
  svelte: { ext: "svelte", badge: "SVELTE" },
  rs: { ext: "rs", badge: "RUST" },
  rust: { ext: "rs", badge: "RUST" },
  py: { ext: "py", badge: "PY" },
  python: { ext: "py", badge: "PY" },
  go: { ext: "go", badge: "GO" },
  golang: { ext: "go", badge: "GO" },
  sh: { ext: "sh", badge: "SH" },
  shell: { ext: "sh", badge: "SH" },
  bash: { ext: "bash", badge: "BASH" },
  zsh: { ext: "zsh", badge: "ZSH" },
  json: { ext: "json", badge: "JSON" },
  jsonc: { ext: "json", badge: "JSON" },
  jsonl: { ext: "jsonl", badge: "JSONL" },
  yaml: { ext: "yaml", badge: "YAML" },
  yml: { ext: "yml", badge: "YAML" },
  toml: { ext: "toml", badge: "TOML" },
  sql: { ext: "sql", badge: "SQL" },
  html: { ext: "html", badge: "HTML" },
  xml: { ext: "xml", badge: "XML" },
  svg: { ext: "xml", badge: "SVG" },
  css: { ext: "css", badge: "CSS" },
  scss: { ext: "scss", badge: "SCSS" },
  md: { ext: "md", badge: "MD" },
  markdown: { ext: "md", badge: "MD" },
  c: { ext: "c", badge: "C" },
  cpp: { ext: "cpp", badge: "C++" },
  "c++": { ext: "cpp", badge: "C++" },
  cs: { ext: "cs", badge: "C#" },
  java: { ext: "java", badge: "JAVA" },
  kt: { ext: "kt", badge: "KT" },
  kotlin: { ext: "kt", badge: "KT" },
  rb: { ext: "rb", badge: "RB" },
  ruby: { ext: "rb", badge: "RB" },
  php: { ext: "php", badge: "PHP" },
  swift: { ext: "swift", badge: "SWIFT" },
  lua: { ext: "lua", badge: "LUA" },
  zig: { ext: "zig", badge: "ZIG" },
  dockerfile: { ext: "dockerfile", badge: "DOCKER" },
  docker: { ext: "dockerfile", badge: "DOCKER" },
  diff: { ext: "diff", badge: "DIFF" },
  patch: { ext: "diff", badge: "DIFF" },
};

const SHELL_LANGS = new Set(["sh", "shell", "bash", "zsh", "fish", "console", "terminal"]);

/** Returns true when a fence tail token looks like a file path or filename. */
function looksLikeFilename(token: string): boolean {
  if (token === "" || token.length > 200) return false;
  if (/^[a-z]+=/i.test(token)) return false;
  return token.includes("/") || token.includes("\\") || /\.[a-z0-9]{1,10}$/i.test(token);
}

/**
 * Parses the info string after opening backticks:
 * - `ts` -> `{ language: "ts", filename: null }`
 * - `ts src/middleware/rate-limit.ts` -> `{ language: "ts", filename: "src/middleware/rate-limit.ts" }`
 * - `ts title="src/app.ts"` -> `{ language: "ts", filename: "src/app.ts" }`
 * - `src/app.ts` -> `{ language: "ts", filename: "src/app.ts" }`
 */
export function parseFenceInfo(info: string): ParsedFenceInfo {
  const trimmed = info.trim();
  if (trimmed === "") return { language: "", filename: null };

  const tokens = trimmed.split(/\s+/);
  const first = tokens[0] ?? "";
  let filename: string | null = null;

  for (let i = 1; i < tokens.length; i += 1) {
    const raw = tokens[i] ?? "";
    const titled = /^(?:title|file|path)=(?:"([^"]+)"|'([^']+)'|(\S+))$/i.exec(raw);
    if (titled) {
      const candidate = (titled[1] ?? titled[2] ?? titled[3] ?? "").trim();
      if (candidate !== "") {
        filename = candidate;
        break;
      }
    }
    const clean = raw.replace(/^["']|["']$/g, "");
    if (looksLikeFilename(clean)) {
      filename = clean;
      break;
    }
  }

  return { language: first, filename };
}

/** Resolves a fence language + optional filename into a tokenizer extension and short badge. */
export function resolveCodeMeta(
  language: string,
  filename?: string | null,
): { ext: string; badge: string; isShell: boolean } {
  const lower = language.trim().toLowerCase();
  const mapped = LANGUAGE_ALIASES[lower];
  if (mapped) {
    return {
      ext: mapped.ext,
      badge: mapped.badge,
      isShell: SHELL_LANGS.has(lower),
    };
  }
  if (filename) {
    const fromFile = extensionOf(filename);
    const fileMapped = LANGUAGE_ALIASES[fromFile];
    if (fileMapped) {
      return {
        ext: fileMapped.ext,
        badge: fileMapped.badge,
        isShell: SHELL_LANGS.has(fromFile),
      };
    }
  }
  return {
    ext: lower,
    badge: language.trim().toUpperCase(),
    isShell: SHELL_LANGS.has(lower),
  };
}

/**
 * Decides whether a code block should render with unified diff line styling.
 * Explicit `diff`/`patch` fences always qualify; other fences qualify only when
 * they carry unmistakable unified diff structure (`@@` hunk header or multiple
 * leading `+`/`-` diff lines).
 */
export function isDiffBlock(language: string, lines: string[]): boolean {
  const lower = language.trim().toLowerCase();
  if (lower === "diff" || lower === "patch") return true;

  let diffLines = 0;
  for (const line of lines) {
    if (line.startsWith("@@ ") && line.includes(" @@")) return true;
    if (
      (line.startsWith("+ ") || line.startsWith("- ")) &&
      !line.startsWith("++") &&
      !line.startsWith("--")
    ) {
      diffLines += 1;
    }
  }
  return diffLines >= 2;
}

export interface CodeRow {
  line: string;
  ext: string;
  diffKind: DiffLineKind;
  tokens: CodeToken[];
}

/** Retain only the current rows, not every partial prefix of a growing line.
 * The row identity covers all inputs to tokenization and diff styling. */
export function renderCodeRows(
  lines: string[],
  ext: string,
  diffMode: boolean,
  previous: CodeRow[] = [],
): CodeRow[] {
  return lines.map((line, index) => {
    const diffKind = classifyDiffLine(line, diffMode);
    const old = previous[index];
    if (old && old.line === line && old.ext === ext && old.diffKind === diffKind) return old;
    const tokens = diffKind === "context" ? tokenizeCodeLine(line, ext) : [];
    return { line, ext, diffKind, tokens };
  });
}

/** Classifies a single line inside a diff block. */
export function classifyDiffLine(line: string, isDiff: boolean): DiffLineKind {
  if (!isDiff) return "context";
  if (
    line.startsWith("diff --git ") ||
    line.startsWith("index ") ||
    line.startsWith("--- ") ||
    line.startsWith("+++ ")
  ) {
    return "meta";
  }
  if (line.startsWith("@@")) return "hunk";
  if (line.startsWith("+") && !line.startsWith("+++")) return "add";
  if (line.startsWith("-") && !line.startsWith("---")) return "remove";
  return "context";
}
