// Keep transcripts local to the current file. A bad record is a hard boundary,
// not permission to infer an interval across the missing data.
import { createHash } from "node:crypto";
import { open, readdir, stat } from "node:fs/promises";
import { join } from "node:path";

export type Row = Record<string, unknown>;
export type RawEntry = Row & { type: string };

export function record(value: unknown): Row {
  return value && typeof value === "object" && !Array.isArray(value) ? value as Row : {};
}

export function opaque(value: string): string {
  return createHash("sha256").update(value).digest("hex").slice(0, 16);
}

export function instant(value: unknown): number | null {
  if (typeof value !== "string" || !/(Z|[+-]\d\d:\d\d)$/.test(value)) return null;
  const time = Date.parse(value);
  return Number.isFinite(time) ? time : null;
}

export function isAcp(row: Row): boolean {
  return row.api === "acp" || (typeof row.provider === "string" && row.provider.startsWith("acp:"));
}

function parser() {
  const entries: RawEntry[] = [];
  const result = { entries, malformed: 0, lines: 0 };
  function push(line: string) {
    result.lines++;
    if (!line.trim()) return;
    try {
      const entry = record(JSON.parse(line));
      if (typeof entry.type === "string" && entry.type &&
          (entry.type !== "message" || typeof record(entry.message).role === "string")) {
        entries.push({ ...entry, type: entry.type });
        return;
      }
    } catch { /* Never log the input or the parser's excerpt. */ }
    result.malformed++;
    entries.push({ type: "invalid" });
  }
  return { push, result };
}

export function parseJsonlText(text: string) {
  const reader = parser();
  for (const line of text.split(/\n/)) reader.push(line);
  return reader.result;
}

export async function* inputFiles(path: string) {
  const info = await stat(path);
  if (info.isFile() && path.endsWith(".jsonl")) {
    yield path;
  } else if (info.isDirectory()) {
    const files = await readdir(path, { withFileTypes: true });
    for (const name of files.filter(f => f.isFile() && f.name.endsWith(".jsonl")).map(f => f.name).sort()) {
      yield join(path, name);
    }
  } else throw new Error("Expected JSONL input");
}

export async function loadJsonlFile(path: string) {
  const file = await open(path, "r");
  try {
    const { size } = await file.stat();
    const reader = parser();
    // Freeze the read boundary even when Pi is appending new events.
    if (size) {
      for await (const line of file.readLines({ end: size - 1, autoClose: false })) reader.push(line);
    }
    return reader.result;
  } finally {
    await file.close();
  }
}
