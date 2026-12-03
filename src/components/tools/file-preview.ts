// Pure preview helpers for the Files drawer: file-kind classification, CSV/TSV
// parsing, JSON pretty-printing, archive/database summary decoding, and a
// lightweight zero-dependency syntax tokenizer rendered with semantic tokens.
import type { FsPreviewKind } from "../../contracts/types";

export type FileCategory =
  | "image"
  | "pdf"
  | "markdown"
  | "code"
  | "data"
  | "spreadsheet"
  | "audio"
  | "video"
  | "archive"
  | "database"
  | "document"
  | "file";

export type TextSubMode =
  | "markdown"
  | "csv"
  | "tsv"
  | "json"
  | "jsonl"
  | "html"
  | "code"
  | "plain";

export interface DelimitedTable {
  headers: string[];
  rows: string[][];
  totalRows: number;
  truncated: boolean;
}

export interface ArchiveEntryItem {
  name: string;
  sizeBytes: number;
  isDir: boolean;
}

export interface DatabaseColumnItem {
  name: string;
  type: string;
  pk: boolean;
}

export interface DatabaseTableItem {
  name: string;
  kind: string;
  rowCount: number | null;
  columns: DatabaseColumnItem[];
}

export type CodeTokenKind =
  | "plain"
  | "comment"
  | "string"
  | "keyword"
  | "number"
  | "property";

export interface CodeToken {
  kind: CodeTokenKind;
  text: string;
}

/** Lowercase extension without the leading dot, or `""` when none. */
export function extensionOf(path: string): string {
  const base = path.split(/[\\/]/).pop() ?? path;
  const dot = base.lastIndexOf(".");
  if (dot <= 0 || dot === base.length - 1) return "";
  return base.slice(dot + 1).toLowerCase();
}

/** Classifies a file name into an icon category for tree rows and attachment chips. */
export function fileCategoryOf(name: string): FileCategory {
  const lower = name.toLowerCase();
  if (lower.endsWith(".tar.gz") || lower.endsWith(".tar.bz2") || lower.endsWith(".tar.xz")) {
    return "archive";
  }
  const ext = extensionOf(name);
  switch (ext) {
    case "png":
    case "apng":
    case "jpg":
    case "jpeg":
    case "gif":
    case "webp":
    case "svg":
    case "bmp":
    case "ico":
    case "avif":
      return "image";
    case "pdf":
      return "pdf";
    case "md":
    case "markdown":
    case "mdx":
      return "markdown";
    case "csv":
    case "tsv":
    case "xlsx":
    case "xls":
    case "ods":
      return "spreadsheet";
    case "json":
    case "jsonl":
    case "ndjson":
    case "geojson":
    case "yaml":
    case "yml":
    case "toml":
    case "xml":
    case "plist":
      return "data";
    case "mp3":
    case "wav":
    case "ogg":
    case "oga":
    case "m4a":
    case "aac":
    case "flac":
    case "opus":
    case "weba":
      return "audio";
    case "mp4":
    case "m4v":
    case "webm":
    case "mov":
    case "ogv":
    case "mkv":
      return "video";
    case "zip":
    case "tar":
    case "gz":
    case "tgz":
    case "jar":
    case "whl":
    case "epub":
    case "7z":
    case "rar":
    case "zst":
      return "archive";
    case "db":
    case "sqlite":
    case "sqlite3":
      return "database";
    case "docx":
    case "doc":
    case "odt":
    case "rtf":
    case "pptx":
    case "odp":
      return "document";
    case "ts":
    case "mts":
    case "cts":
    case "tsx":
    case "js":
    case "mjs":
    case "cjs":
    case "jsx":
    case "vue":
    case "svelte":
    case "rs":
    case "py":
    case "pyi":
    case "go":
    case "java":
    case "kt":
    case "kts":
    case "c":
    case "h":
    case "cpp":
    case "cc":
    case "cxx":
    case "hpp":
    case "cs":
    case "rb":
    case "php":
    case "swift":
    case "sh":
    case "bash":
    case "zsh":
    case "fish":
    case "sql":
    case "html":
    case "htm":
    case "css":
    case "scss":
    case "sass":
    case "less":
    case "graphql":
    case "gql":
    case "lua":
    case "zig":
      return "code";
    default:
      if (lower === "dockerfile" || lower === "makefile" || lower === "justfile") {
        return "code";
      }
      return "file";
  }
}

/** Human-readable language label for the preview badge, or `null` for plain files. */
export function languageLabelOf(path: string): string | null {
  const base = (path.split(/[\\/]/).pop() ?? path).toLowerCase();
  if (base === "dockerfile") return "Dockerfile";
  if (base === "makefile") return "Makefile";
  if (base === "justfile") return "Justfile";
  if (base.endsWith(".tar.gz")) return "TAR.GZ";

  const ext = extensionOf(path);
  const labels: Record<string, string> = {
    md: "Markdown",
    markdown: "Markdown",
    mdx: "MDX",
    ts: "TypeScript",
    mts: "TypeScript",
    cts: "TypeScript",
    tsx: "TSX",
    js: "JavaScript",
    mjs: "JavaScript",
    cjs: "JavaScript",
    jsx: "JSX",
    vue: "Vue",
    svelte: "Svelte",
    rs: "Rust",
    py: "Python",
    pyi: "Python",
    go: "Go",
    java: "Java",
    kt: "Kotlin",
    c: "C",
    h: "C",
    cpp: "C++",
    hpp: "C++",
    cs: "C#",
    rb: "Ruby",
    php: "PHP",
    swift: "Swift",
    sh: "Shell",
    bash: "Bash",
    zsh: "Zsh",
    sql: "SQL",
    html: "HTML",
    htm: "HTML",
    css: "CSS",
    scss: "SCSS",
    json: "JSON",
    geojson: "GeoJSON",
    jsonl: "JSONL",
    ndjson: "NDJSON",
    yaml: "YAML",
    yml: "YAML",
    toml: "TOML",
    xml: "XML",
    svg: "SVG",
    csv: "CSV",
    tsv: "TSV",
    pdf: "PDF",
    docx: "Word",
    xlsx: "Excel",
    pptx: "PowerPoint",
    odt: "ODT",
    rtf: "RTF",
    zip: "ZIP",
    tar: "TAR",
    tgz: "TAR.GZ",
    db: "SQLite",
    sqlite: "SQLite",
    sqlite3: "SQLite",
  };
  return labels[ext] ?? (ext ? ext.toUpperCase() : null);
}

/** Chooses the specialized renderer for a `kind: "text"` preview. */
export function detectTextSubMode(relPath: string, kind: FsPreviewKind): TextSubMode {
  if (kind !== "text") return "plain";
  const ext = extensionOf(relPath);
  if (ext === "md" || ext === "markdown" || ext === "mdx") return "markdown";
  if (ext === "csv") return "csv";
  if (ext === "tsv") return "tsv";
  if (ext === "json" || ext === "geojson") return "json";
  if (ext === "jsonl" || ext === "ndjson") return "jsonl";
  if (ext === "html" || ext === "htm") return "html";
  const category = fileCategoryOf(relPath);
  if (category === "code" || category === "data") return "code";
  return "plain";
}

/**
 * Parses CSV or TSV into headers + bounded rows, supporting quoted fields,
 * escaped double quotes (`""`), and embedded delimiters/newlines.
 */
export function parseDelimitedTable(
  text: string,
  delimiter: "," | "\t" = ",",
  maxRows = 200,
): DelimitedTable {
  const records: string[][] = [];
  let row: string[] = [];
  let field = "";
  let inQuotes = false;

  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i];
    if (inQuotes) {
      if (ch === '"') {
        if (text[i + 1] === '"') {
          field += '"';
          i += 1;
        } else {
          inQuotes = false;
        }
      } else {
        field += ch;
      }
      continue;
    }

    if (ch === '"' && field === "") {
      inQuotes = true;
    } else if (ch === delimiter) {
      row.push(field);
      field = "";
    } else if (ch === "\r" || ch === "\n") {
      if (ch === "\r" && text[i + 1] === "\n") i += 1;
      row.push(field);
      field = "";
      if (row.length > 1 || (row[0] ?? "") !== "") {
        records.push(row);
      }
      row = [];
    } else {
      field += ch;
    }
  }

  if (field !== "" || row.length > 0) {
    row.push(field);
    if (row.length > 1 || (row[0] ?? "") !== "") {
      records.push(row);
    }
  }

  if (records.length === 0) {
    return { headers: [], rows: [], totalRows: 0, truncated: false };
  }

  const headers = records[0] ?? [];
  const dataRows = records.slice(1);
  const colCount = Math.max(
    headers.length,
    ...dataRows.slice(0, maxRows).map((r) => r.length),
  );
  const pad = (cells: string[]): string[] =>
    cells.length >= colCount
      ? cells.slice(0, colCount)
      : [...cells, ...Array<string>(colCount - cells.length).fill("")];

  return {
    headers: pad(headers),
    rows: dataRows.slice(0, maxRows).map(pad),
    totalRows: dataRows.length,
    truncated: dataRows.length > maxRows,
  };
}

/** Pretty-prints valid JSON or JSONL; falls back to the raw input on parse errors. */
export function formatJsonPreview(
  text: string,
  jsonl = false,
): { formatted: string; valid: boolean } {
  const trimmed = text.trim();
  if (trimmed === "") return { formatted: text, valid: false };
  if (!jsonl) {
    try {
      return { formatted: JSON.stringify(JSON.parse(trimmed), null, 2), valid: true };
    } catch {
      return { formatted: text, valid: false };
    }
  }
  const lines = trimmed.split(/\r?\n/).filter((l) => l.trim() !== "");
  const out: string[] = [];
  let anyValid = false;
  for (const line of lines) {
    try {
      out.push(JSON.stringify(JSON.parse(line), null, 2));
      anyValid = true;
    } catch {
      out.push(line);
    }
  }
  return { formatted: out.join("\n"), valid: anyValid };
}

/** Decodes Rust's archive preview JSON payload safely. */
export function parseArchiveSummary(content: string | null): ArchiveEntryItem[] {
  if (!content) return [];
  try {
    const parsed = JSON.parse(content) as { entries?: unknown };
    if (!Array.isArray(parsed.entries)) return [];
    return parsed.entries
      .filter((item): item is ArchiveEntryItem => {
        if (typeof item !== "object" || item === null) return false;
        const candidate = item as Record<string, unknown>;
        return typeof candidate.name === "string";
      })
      .map((item) => ({
        name: item.name,
        sizeBytes: typeof item.sizeBytes === "number" ? item.sizeBytes : 0,
        isDir: Boolean(item.isDir),
      }));
  } catch {
    return [];
  }
}

/** Decodes Rust's SQLite database preview JSON payload safely. */
export function parseDatabaseSummary(content: string | null): DatabaseTableItem[] {
  if (!content) return [];
  try {
    const parsed = JSON.parse(content) as { tables?: unknown };
    if (!Array.isArray(parsed.tables)) return [];
    return parsed.tables
      .filter((item): item is Record<string, unknown> => typeof item === "object" && item !== null)
      .map((item) => ({
        name: typeof item.name === "string" ? item.name : "",
        kind: typeof item.kind === "string" ? item.kind : "table",
        rowCount: typeof item.rowCount === "number" ? item.rowCount : null,
        columns: Array.isArray(item.columns)
          ? item.columns
              .filter((c): c is Record<string, unknown> => typeof c === "object" && c !== null)
              .map((c) => ({
                name: typeof c.name === "string" ? c.name : "",
                type: typeof c.type === "string" ? c.type : "",
                pk: Boolean(c.pk),
              }))
          : [],
      }))
      .filter((t) => t.name !== "");
  } catch {
    return [];
  }
}

const CODE_KEYWORDS = new Set([
  "async",
  "await",
  "break",
  "case",
  "catch",
  "class",
  "const",
  "continue",
  "def",
  "default",
  "delete",
  "do",
  "elif",
  "else",
  "enum",
  "export",
  "extends",
  "false",
  "finally",
  "fn",
  "for",
  "from",
  "func",
  "function",
  "if",
  "impl",
  "import",
  "in",
  "interface",
  "let",
  "loop",
  "match",
  "mod",
  "mut",
  "new",
  "nil",
  "none",
  "null",
  "package",
  "private",
  "protected",
  "pub",
  "public",
  "raise",
  "readonly",
  "ref",
  "return",
  "select",
  "self",
  "static",
  "struct",
  "super",
  "switch",
  "this",
  "throw",
  "trait",
  "true",
  "try",
  "type",
  "typeof",
  "undefined",
  "unsafe",
  "use",
  "var",
  "void",
  "where",
  "while",
  "with",
  "yield",
  "SELECT",
  "FROM",
  "WHERE",
  "INSERT",
  "INTO",
  "UPDATE",
  "DELETE",
  "CREATE",
  "TABLE",
  "JOIN",
  "LEFT",
  "RIGHT",
  "INNER",
  "ORDER",
  "BY",
  "GROUP",
  "LIMIT",
  "AND",
  "OR",
  "NOT",
  "AS",
]);

/**
 * Splits a single line of code/config into safe semantic token spans.
 * Zero HTML generation — callers render `token.text` via Vue text interpolation.
 */
export function tokenizeCodeLine(line: string, ext: string): CodeToken[] {
  if (line === "") return [];
  const tokens: CodeToken[] = [];
  const hashComment =
    ext === "py" ||
    ext === "sh" ||
    ext === "bash" ||
    ext === "zsh" ||
    ext === "yaml" ||
    ext === "yml" ||
    ext === "toml" ||
    ext === "rb" ||
    ext === "env" ||
    ext === "dockerfile";
  const dashComment = ext === "sql" || ext === "lua";
  const slashComment = !hashComment && ext !== "json" && ext !== "jsonl";
  const isJsonLike = ext === "json" || ext === "jsonl" || ext === "geojson";

  let i = 0;
  let plainStart = 0;
  const flushPlain = (end: number): void => {
    if (end > plainStart) {
      tokens.push({ kind: "plain", text: line.slice(plainStart, end) });
    }
  };

  while (i < line.length) {
    const ch = line[i];
    const next = line[i + 1] ?? "";

    // Line comments
    if (
      (slashComment && ch === "/" && next === "/") ||
      (hashComment && ch === "#") ||
      (dashComment && ch === "-" && next === "-")
    ) {
      flushPlain(i);
      tokens.push({ kind: "comment", text: line.slice(i) });
      return tokens;
    }

    // Quoted strings (single, double, backtick)
    if (ch === '"' || ch === "'" || ch === "`") {
      flushPlain(i);
      const quote = ch;
      let j = i + 1;
      while (j < line.length) {
        if (line[j] === "\\") {
          j += 2;
          continue;
        }
        if (line[j] === quote) {
          j += 1;
          break;
        }
        j += 1;
      }
      const after = line.slice(j).trimStart();
      const kind: CodeTokenKind =
        isJsonLike && quote === '"' && after.startsWith(":")
          ? "property"
          : "string";
      tokens.push({ kind, text: line.slice(i, j) });
      i = j;
      plainStart = j;
      continue;
    }

    // Numbers
    if (
      ch >= "0" &&
      ch <= "9" &&
      (i === 0 || !/[A-Za-z0-9_$]/.test(line[i - 1] ?? ""))
    ) {
      flushPlain(i);
      let j = i + 1;
      while (j < line.length && /[0-9a-fA-FxXoObB._]/.test(line[j] ?? "")) {
        j += 1;
      }
      tokens.push({ kind: "number", text: line.slice(i, j) });
      i = j;
      plainStart = j;
      continue;
    }

    // Identifiers & keywords
    if (/[A-Za-z_$]/.test(ch)) {
      let j = i + 1;
      while (j < line.length && /[A-Za-z0-9_$]/.test(line[j] ?? "")) {
        j += 1;
      }
      const word = line.slice(i, j);
      if (CODE_KEYWORDS.has(word)) {
        flushPlain(i);
        tokens.push({ kind: "keyword", text: word });
        plainStart = j;
      }
      i = j;
      continue;
    }

    i += 1;
  }

  flushPlain(line.length);
  return tokens;
}
