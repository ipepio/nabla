/** Task-only Pi preflight. The host checks for the marker command before the
 * first prompt. Ordinary chats never load this entry, nor do we modify their
 * profile. Tool selection is a second boundary, not a substitute for this hook.
 */
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { lstatSync, realpathSync } from "node:fs";
import { isAbsolute, relative, resolve, sep } from "node:path";
import { callsCredentialHelper, callsSudo, currentPolicy, graphicalSudo } from "./nabla-permissions.ts";

type Mode = "read" | "write" | "yolo";
type Grant = { mode: Mode; approval: "block" | "ask" | "always"; mcpTools: string[] };
const rank = { read: 0, write: 1, yolo: 2 };
const inspect = new Set(["read", "ls", "grep", "find"]);
const questions = new Set(["ask_input", "ask_confirm", "ask_select"]);
const search = "mcp__nabla_browser__web_search";

function grant(): Grant {
  const value = JSON.parse(process.env.NABLA_TASK_ACCESS ?? "null");
  if (!value || !["read", "write", "yolo"].includes(value.mode) ||
      !["block", "ask", "always"].includes(value.approval) || !Array.isArray(value.mcpTools) ||
      !value.mcpTools.every((s: unknown) => typeof s === "string" && /^mcp__\w+__\w+$/.test(s))) {
    throw new Error("Missing or invalid Task policy");
  }
  return value;
}

function effective(access: Grant): Mode {
  const profile = currentPolicy("read").mode;
  return rank[profile] < rank[access.mode] ? profile : access.mode;
}

// Native file tools use the session cwd. Revalidate each directory component,
// including the existing parent of a new output. This is not a shell sandbox.
function workspacePath(cwd: string, raw: unknown): string {
  if (typeof raw !== "string" || !raw.trim() || /[\0\r\n]/.test(raw)) throw new Error("Invalid file path");
  const value = raw.replace(/^@/, "");
  if (value.startsWith("~") || value.split(/[\\/]/).includes("..")) throw new Error("Path outside workspace");
  const root = realpathSync(cwd);
  const target = resolve(root, value);
  const rel = relative(root, target);
  if (isAbsolute(rel) || rel === ".." || rel.startsWith(`..${sep}`)) throw new Error("Path outside workspace");
  let path = root;
  for (const part of rel.split(sep).filter(Boolean)) {
    if (/^(?:\.git|\.pi|\.nabla|\.ssh|\.env(?:\..*)?|auth\.json)$/i.test(part)) throw new Error("Protected path");
    path = resolve(path, part);
    const info = lstatSync(path, { throwIfNoEntry: false });
    if (!info) break;
    if (info.isSymbolicLink() || (!info.isDirectory() && (!info.isFile() || info.nlink !== 1))) {
      throw new Error("Refusing a link or non-regular file");
    }
  }
  return target;
}

export default function registerTaskPermissions(pi: ExtensionAPI) {
  const access = grant();
  pi.on("tool_call", async (event, ctx) => {
    const deny = (detail: string) => ({ block: true as const, terminate: true, reason: `NABLA_TASK_BLOCKED: ${detail}` });
    try {
      const name = event.toolName;
      if (questions.has(name)) return undefined; // Only the attended argv includes these tools.
      const args = event.input as Record<string, unknown>;
      const file = name === "write" || name === "edit";
      const command = name === "bash";
      const mcp = access.mcpTools.includes(name);
      if (file || inspect.has(name)) {
        args.path = workspacePath(ctx.cwd, args.path ?? (file || name === "read" ? null : "."));
        if (!file) return undefined;
      } else if (mcp) {
        if (name === search) return undefined;
        if (name.startsWith("mcp__nabla_browser__")) return deny("Shared desktop tools are not available");
      } else if (!command) {
        return deny("Tool not granted to this task");
      }
      const mode = effective(access);
      if (mode === "read") return deny("Read-only access");
      if (command) {
        if (typeof args.command !== "string" || callsCredentialHelper(args.command)) {
          return deny("Credential helpers are not permitted");
        }
        if (callsSudo(args.command)) {
          if (access.approval === "block") return deny("Administrator approval is required");
          const result = await graphicalSudo(args as { command: string }, ctx);
          return result ? deny(result.reason) : undefined;
        }
      }
      const prompt = access.approval === "always" || (mode === "write" && (command || mcp));
      if (!prompt) return undefined;
      if (!ctx.hasUI || access.approval === "block") return deny("Human approval is required");
      const snapshot = JSON.stringify(args);
      if (snapshot.length > 32_768) return deny("Action is too large to review in full");
      const action = command ? String(args.command) : JSON.stringify(args, null, 2);
      const approved = await ctx.ui.confirm(`Nabla Task — ${name}`, `${ctx.cwd}\n\n${action}`);
      if (approved !== true || effective(access) === "read" || JSON.stringify(args) !== snapshot) {
        return deny("Approval declined, expired or changed");
      }
      if (file) workspacePath(ctx.cwd, args.path);
      return undefined;
    } catch {
      return deny("Invalid tool input, unsafe workspace path or unavailable approval");
    }
  });
  // Register last. The host's get_commands probe must fail if registration of
  // the actual permission hook failed, even when Pi itself reports ready.
  pi.registerCommand("nabla-task-gate", {
    description: "Internal: Task permission guard installed",
    handler: async () => {},
  });
}
