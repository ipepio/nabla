/**
 * Pure formatting and extraction helpers for live tool execution details
 * (shared by both Pi and ACP `tool_execution_*` events).
 *
 * Kept dependency-free so Node tests exercise every branch without Vue or Tauri.
 */

/** Maximum tail characters kept for a single tool's live or final output. */
export const MAX_TOOL_OUTPUT_CHARS = 8_000;

/** Maximum characters kept for a single tool's input/command summary line. */
export const MAX_TOOL_INPUT_CHARS = 400;

const SHELL_TOOL_NAMES = new Set([
  "bash",
  "powershell",
  "shell",
  "sh",
  "zsh",
  "run_command",
  "execute",
  "terminal",
]);

function asRecord(value: unknown): Record<string, unknown> | null {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    return null;
  }
  return value as Record<string, unknown>;
}

function firstString(
  obj: Record<string, unknown> | null,
  keys: readonly string[],
): string | null {
  if (!obj) return null;
  for (const key of keys) {
    const raw = obj[key];
    if (typeof raw === "string") {
      const trimmed = raw.trim();
      if (trimmed !== "") return trimmed;
    }
  }
  return null;
}

function truncateHead(text: string, limit: number): string {
  if (text.length <= limit) return text;
  return `${text.slice(0, limit - 1)}…`;
}

function truncateTail(text: string, limit: number): string {
  if (text.length <= limit) return text;
  return `…\n${text.slice(text.length - (limit - 2))}`;
}

/**
 * Resolves a tool's display name across `tool_call` -> `tool_call_update`
 * events so an update that omits `title` (empty string or generic `"tool"`)
 * never overwrites a real name learned on start.
 */
export function mergeToolName(existing: string, incoming: string): string {
  const next = incoming.trim();
  const prev = existing.trim();
  if (next === "" || next.toLowerCase() === "tool") {
    return prev !== "" ? prev : "tool";
  }
  if (prev === "" || prev.toLowerCase() === "tool") {
    return next;
  }
  return prev;
}

/**
 * Returns `true` when a tool call represents a shell/command execution in
 * either Pi (`bash`, `powershell`) or ACP (`execute`, `run_command`, or an
 * input object carrying a `command` / `CommandLine` / `cmd` string).
 */
export function isShellTool(toolName: string, args?: unknown): boolean {
  const lower = toolName.trim().toLowerCase();
  if (SHELL_TOOL_NAMES.has(lower)) return true;
  if (
    lower.startsWith("run ") ||
    lower.includes("bash") ||
    lower.includes("shell") ||
    lower.includes("command")
  ) {
    return true;
  }
  const rec = asRecord(args);
  return firstString(rec, ["command", "CommandLine", "cmd"]) !== null;
}

/**
 * Extracts a concise, human-readable input summary (e.g. the shell command,
 * file path, URL, or query) from a tool call's arguments.
 */
export function extractToolInputSummary(
  toolName: string,
  args: unknown,
): string | null {
  if (typeof args === "string") {
    const trimmed = args.trim();
    return trimmed === "" ? null : truncateHead(trimmed, MAX_TOOL_INPUT_CHARS);
  }
  const rec = asRecord(args);
  if (!rec) return null;

  const command = firstString(rec, ["command", "CommandLine", "cmd"]);
  if (command !== null) {
    return truncateHead(command, MAX_TOOL_INPUT_CHARS);
  }

  const direct = firstString(rec, [
    "path",
    "file_path",
    "filePath",
    "Path",
    "url",
    "expression",
    "code",
    "selector",
    "query",
    "pattern",
    "script",
    "task",
  ]);
  if (direct !== null) {
    return truncateHead(direct, MAX_TOOL_INPUT_CHARS);
  }

  const keys = Object.keys(rec);
  if (keys.length === 0) return null;

  // Compact JSON preview for other structured tool arguments.
  try {
    const serialized = JSON.stringify(rec);
    if (!serialized || serialized === "{}") return null;
    return truncateHead(serialized, MAX_TOOL_INPUT_CHARS);
  } catch {
    return toolName.trim() !== "" ? null : null;
  }
}

/**
 * Extracts readable stdout/stderr/text output from either Pi's tool result
 * shape (`{ content: [{ type: "text", text }], details }`) or ACP's `rawOutput`
 * / `content` shapes, tail-capped to `MAX_TOOL_OUTPUT_CHARS`.
 */
export function extractToolOutputText(payload: unknown): string | null {
  if (payload === null || payload === undefined) return null;
  if (typeof payload === "string") {
    const trimmed = payload.trimEnd();
    return trimmed === "" ? null : truncateTail(trimmed, MAX_TOOL_OUTPUT_CHARS);
  }

  const rec = asRecord(payload);
  if (!rec) return null;

  const parts: string[] = [];

  // Pi / MCP content blocks: `{ content: [{ type: "text", text: "..." }] }`
  const content = rec.content;
  if (Array.isArray(content)) {
    for (const block of content) {
      const b = asRecord(block);
      if (!b) continue;
      if (typeof b.text === "string" && b.text !== "") {
        parts.push(b.text);
      } else {
        const inner = asRecord(b.content);
        if (inner && typeof inner.text === "string" && inner.text !== "") {
          parts.push(inner.text);
        }
      }
    }
  } else if (typeof content === "string" && content !== "") {
    parts.push(content);
  }

  // ACP / shell rawOutput shapes: `{ stdout, stderr, output, text }`
  if (parts.length === 0) {
    const stdout = typeof rec.stdout === "string" ? rec.stdout : "";
    const stderr = typeof rec.stderr === "string" ? rec.stderr : "";
    if (stdout !== "") parts.push(stdout);
    if (stderr !== "") parts.push(stderr);
    if (parts.length === 0) {
      const direct = firstString(rec, ["output", "text", "message", "error"]);
      if (direct !== null) parts.push(direct);
    }
  }

  const joined = parts.join("\n").trimEnd();
  if (joined === "") return null;
  return truncateTail(joined, MAX_TOOL_OUTPUT_CHARS);
}
