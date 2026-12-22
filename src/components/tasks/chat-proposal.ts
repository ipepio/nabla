// An ordinary assistant answer can offer work for review. It can never set a
// workspace, model, trigger authority, tool access or automatic-start flag.
import type { TaskDraft, TaskSchedule } from "../../contracts/types.ts";
import { defaultTaskDraft, detectLocalZone } from "./task-form.ts";
import { isApprovalOrControlMessage, sanitizeConversationText } from "./proposal.ts";

type Changes = Pick<Partial<TaskDraft>, "instructions" | "mode" | "schedule">;
export interface ChatProposal {
  action: "create" | "edit" | "pause" | "resume" | "delete";
  name: string;
  body: string;
  draft: TaskDraft | null;
  changes: Changes;
}

function record(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function timed(value: unknown): TaskSchedule | null {
  if (!record(value) || Object.keys(value).some(k => !["kind", "start", "zone", "every", "missed"].includes(k))) return null;
  const { kind, start, every = 1, missed = "latest" } = value;
  if (kind !== "once" && kind !== "interval" && kind !== "daily" && kind !== "weekdays" && kind !== "weekly" && kind !== "monthly") return null;
  if (missed !== "skip" && missed !== "latest" && missed !== "onStartup") return null;
  if (typeof every !== "number" || !Number.isInteger(every) || every < 1 || every > 527040 ||
    (kind === "interval" && value.every === undefined)) return null;
  if (typeof start !== "string" || !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$/.test(start)) return null;
  const parsed = new Date(`${start}:00Z`);
  if (!Number.isFinite(parsed.valueOf()) || parsed.toISOString().slice(0, 16) !== start) return null;
  const zone = value.zone === "local" || value.zone === undefined ? detectLocalZone() : value.zone;
  if (typeof zone !== "string" || !zone || zone.length > 128) return null;
  try { new Intl.DateTimeFormat("en", { timeZone: zone }); } catch { return null; }
  return { kind, start, every, missed, zone };
}

export function chatProposal(message: string): ChatProposal | null {
  if (message.length > 32768 || !message.includes("```nabla-task")) return null;
  const marker = /(?:^|\n)```nabla-task[ \t]*\r?\n([\s\S]*?)\r?\n```\s*$/.exec(message);
  if (!marker || marker[1].includes("```")) return null;
  let value: unknown;
  try { value = JSON.parse(marker[1]); } catch { return null; }
  if (!record(value)) return null;
  const { action = "create", name } = value;
  if (action !== "create" && action !== "edit" && action !== "pause" && action !== "resume" && action !== "delete") return null;
  const allowed = action === "create" || action === "edit"
    ? ["action", "name", "instructions", "mode", "schedule"] : ["action", "name"];
  if (Object.keys(value).some(k => !allowed.includes(k))) return null;
  if (typeof name !== "string" || !name.trim() || name.length > 160 || /[\r\n\0]/.test(name)) return null;
  if (sanitizeConversationText(name).text !== name.trim()) return null;
  const changes: Changes = {};
  if (value.instructions !== undefined) {
    if (typeof value.instructions !== "string") return null;
    const clean = sanitizeConversationText(value.instructions);
    if (clean.redacted || isApprovalOrControlMessage(clean.text)) return null;
    changes.instructions = clean.text;
  }
  if (value.mode !== undefined) {
    if (value.mode !== "interactive" && value.mode !== "assisted" && value.mode !== "autonomous") return null;
    changes.mode = value.mode;
  }
  if (value.schedule !== undefined) {
    changes.schedule = timed(value.schedule);
    if (value.schedule !== null && !changes.schedule) return null;
  }
  if (action === "create" && !changes.instructions) return null;
  const draft = action === "create" ? { ...defaultTaskDraft(), name: name.trim(), ...changes } : null;
  return { action, name: name.trim(), body: message.slice(0, marker.index).trim(), draft, changes };
}
