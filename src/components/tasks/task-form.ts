// Pure domain model, validation, autorun review gate and display helpers for
// workspace Tasks (phases 1–3). Keeps policy testable without Vue or Tauri.
import type {
  TaskDefinition,
  TaskDraft,
  TaskRun,
  TaskSchedule,
} from "@/contracts/types";

export const TASK_MODES = ["interactive", "assisted", "autonomous"] as const;
export type TaskMode = (typeof TASK_MODES)[number];

export const SCHEDULE_KINDS = [
  "once",
  "interval",
  "daily",
  "weekdays",
  "weekly",
  "monthly",
] as const;
export type ScheduleKind = (typeof SCHEDULE_KINDS)[number];

export const MISSED_POLICIES = ["latest", "skip", "onStartup"] as const;
export type MissedPolicy = (typeof MISSED_POLICIES)[number];

export const MIN_TIMEOUT_MINUTES = 1;
export const MAX_TIMEOUT_MINUTES = 120;
export const DEFAULT_TIMEOUT_MINUTES = 15;
export const DEFAULT_WAIT_MINUTES = 24 * 60;
export const MAX_WAIT_MINUTES = 7 * DEFAULT_WAIT_MINUTES;
export const DEFAULT_INTERVAL_MINUTES = 60;

export type TaskValidationError =
  | "name_required"
  | "instructions_required"
  | "model_required"
  | "timeout_range"
  | "wait_timeout_range"
  | "required_file_invalid"
  | "automatic_requires_schedule"
  | "schedule_start_invalid"
  | "schedule_zone_required"
  | "schedule_every_invalid";

export interface TaskDefaultsInput {
  provider?: string | null;
  model?: string | null;
  effort?: string | null;
}

const LOCAL_START_RE = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$/;

/** Resolves the browser's IANA time zone with a safe UTC fallback. */
export function detectLocalZone(): string {
  try {
    const tz = Intl.DateTimeFormat().resolvedOptions().timeZone;
    return tz && tz.trim() !== "" ? tz : "UTC";
  } catch {
    return "UTC";
  }
}

/** Formats a local `YYYY-MM-DDTHH:MM` string rounded up to the next 5 minutes. */
export function defaultStartInput(nowMs = Date.now()): string {
  const stepMs = 5 * 60 * 1000;
  const rounded = new Date(Math.ceil((nowMs + 60_000) / stepMs) * stepMs);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${rounded.getFullYear()}-${pad(rounded.getMonth() + 1)}-${pad(rounded.getDate())}T${pad(rounded.getHours())}:${pad(rounded.getMinutes())}`;
}

export function defaultSchedule(nowMs = Date.now(), zone = detectLocalZone()): TaskSchedule {
  return {
    kind: "daily",
    zone,
    start: defaultStartInput(nowMs),
    every: DEFAULT_INTERVAL_MINUTES,
    missed: "latest",
  };
}

/** Phase 1–3 safe default: interactive, manual, bounded timeout, no auto-start. */
export function defaultTaskDraft(defaults: TaskDefaultsInput = {}): TaskDraft {
  const effort = defaults.effort?.trim() ?? "";
  return {
    name: "",
    instructions: "",
    provider: defaults.provider?.trim() ?? "",
    model: defaults.model?.trim() ?? "",
    effort: effort === "" ? null : effort,
    mode: "interactive",
    access: null,
    schedule: null,
    automatic: false,
    timeoutMinutes: DEFAULT_TIMEOUT_MINUTES,
    waitTimeoutMinutes: DEFAULT_WAIT_MINUTES,
    requiredFile: null,
    automation: null,
  };
}

export function cloneTaskDraft(draft: TaskDraft): TaskDraft {
  return {
    ...draft,
    access: draft.access ? { ...draft.access, mcpTools: [...draft.access.mcpTools] } : null,
    schedule: draft.schedule ? { ...draft.schedule } : null,
    automation: draft.automation ? { ...draft.automation } : null,
  };
}

/** Strict workspace-relative POSIX path check matching Nabla's path boundary. */
export function isSafeRelativePath(path: string): boolean {
  const trimmed = path.trim();
  if (trimmed === "" || trimmed.includes("\0") || trimmed.includes("\\")) return false;
  if (trimmed.startsWith("/") || /^[A-Za-z]:/.test(trimmed)) return false;
  const segments = trimmed.split("/");
  return segments.every((segment) => segment !== "" && segment !== "." && segment !== "..");
}

export function hasTrigger(draft: TaskDraft): boolean {
  return Boolean(draft.schedule || draft.automation?.watchFile || draft.automation?.afterTaskId);
}

/** Canonicalizes form strings before validation and submission. */
export function normalizeTaskDraft(draft: TaskDraft): TaskDraft {
  const effort = draft.effort?.trim() ?? "";
  const requiredFile = draft.requiredFile?.trim() ?? "";
  const schedule: TaskSchedule | null = draft.schedule
    ? {
        kind: draft.schedule.kind,
        zone: draft.schedule.zone.trim(),
        start: draft.schedule.start.trim().slice(0, 16),
        every: draft.schedule.every,
        missed: draft.schedule.missed,
      }
    : null;
  return {
    name: draft.name.trim(),
    instructions: draft.instructions.trim(),
    provider: draft.provider.trim(),
    model: draft.model.trim(),
    effort: effort === "" ? null : effort,
    mode: draft.mode,
    access: draft.access ? { ...draft.access, mcpTools: [...draft.access.mcpTools] } : null,
    schedule,
    automatic: hasTrigger(draft) && draft.automatic,
    automation: draft.automation ? { ...draft.automation } : null,
    timeoutMinutes: draft.timeoutMinutes,
    waitTimeoutMinutes: draft.waitTimeoutMinutes,
    requiredFile: requiredFile === "" ? null : requiredFile,
  };
}

export function validateTaskDraft(draft: TaskDraft): TaskValidationError[] {
  const errors: TaskValidationError[] = [];
  if (draft.name.trim() === "") errors.push("name_required");
  if (draft.instructions.trim() === "") errors.push("instructions_required");
  if (draft.provider.trim() === "" || draft.model.trim() === "") {
    errors.push("model_required");
  }
  if (
    !Number.isInteger(draft.timeoutMinutes) ||
    draft.timeoutMinutes < MIN_TIMEOUT_MINUTES ||
    draft.timeoutMinutes > MAX_TIMEOUT_MINUTES
  ) {
    errors.push("timeout_range");
  }
  if (!Number.isInteger(draft.waitTimeoutMinutes) || draft.waitTimeoutMinutes < 1 || draft.waitTimeoutMinutes > MAX_WAIT_MINUTES) {
    errors.push("wait_timeout_range");
  }
  const reqFile = draft.requiredFile?.trim() ?? "";
  if (reqFile !== "" && !isSafeRelativePath(reqFile)) {
    errors.push("required_file_invalid");
  }
  if (draft.automatic && !hasTrigger(draft)) {
    errors.push("automatic_requires_schedule");
  }
  if (draft.schedule !== null) {
    if (!LOCAL_START_RE.test(draft.schedule.start.trim().slice(0, 16))) {
      errors.push("schedule_start_invalid");
    }
    if (draft.schedule.zone.trim() === "") {
      errors.push("schedule_zone_required");
    }
    if (
      draft.schedule.kind === "interval" &&
      (!Number.isInteger(draft.schedule.every) || draft.schedule.every < 1)
    ) {
      errors.push("schedule_every_invalid");
    }
  }
  return errors;
}

function sameSchedule(a: TaskSchedule | null, b: TaskSchedule | null): boolean {
  if (a === null && b === null) return true;
  if (a === null || b === null) return false;
  return (
    a.kind === b.kind &&
    a.zone === b.zone &&
    a.start === b.start &&
    a.every === b.every &&
    a.missed === b.missed
  );
}

/**
 * Automatic scheduling must be explicitly reviewed before saving whenever it is
 * enabled on a new or manual task, or when execution-defining fields change.
 */
export function requiresAutorunReview(
  next: TaskDraft,
  prior: TaskDraft | null,
): boolean {
  const a = normalizeTaskDraft(next);
  if (!a.automatic && !a.access) return false;
  if (prior === null) return true;
  const b = normalizeTaskDraft(prior);
  if (a.automatic !== b.automatic || JSON.stringify(a.access) !== JSON.stringify(b.access)) return true;
  return (
    a.name !== b.name ||
    JSON.stringify(a.automation) !== JSON.stringify(b.automation) ||
    a.instructions !== b.instructions ||
    a.mode !== b.mode ||
    a.provider !== b.provider ||
    a.model !== b.model ||
    a.effort !== b.effort ||
    a.timeoutMinutes !== b.timeoutMinutes ||
    a.waitTimeoutMinutes !== b.waitTimeoutMinutes ||
    a.requiredFile !== b.requiredFile ||
    !sameSchedule(a.schedule, b.schedule)
  );
}

export function isRunActive(status: TaskRun["status"]): boolean {
  return status === "queued" || status === "running" || status === "waitingForUser";
}

/** Semantic Tailwind token classes for a run status badge. */
export function runStatusToneClass(status: TaskRun["status"]): string {
  switch (status) {
    case "completed":
      return "border-success/40 bg-success/10 text-success";
    case "waitingForUser":
    case "blocked":
      return "border-warning/40 bg-warning/10 text-warning";
    case "failed":
    case "cancelled":
    case "interrupted":
      return "border-destructive/40 bg-destructive/10 text-destructive";
    default:
      return "border-primary/40 bg-primary/10 text-primary";
  }
}

/** Only interactive runs with an allocated session auto-enter on start. */
export function shouldEnterOnStart(run: TaskRun): boolean {
  return run.task.draft.mode === "interactive" && run.sessionId !== null;
}

/** A live run with a session (interactive or waiting assisted) can be entered. */
export function canEnterLiveRun(run: TaskRun): boolean {
  if (!isRunActive(run.status) || run.sessionId === null) return false;
  if (run.task.draft.mode !== "autonomous") return true;
  const approval = run.task.draft.access?.approval;
  return run.status === "waitingForUser" && (approval === "ask" || approval === "always");
}

export function sortRunsNewestFirst(runs: readonly TaskRun[]): TaskRun[] {
  return [...runs].sort((a, b) => b.startedAt - a.startedAt || b.id.localeCompare(a.id));
}

export function latestRunByTask(runs: readonly TaskRun[]): Map<string, TaskRun> {
  const latest = new Map<string, TaskRun>();
  for (const run of sortRunsNewestFirst(runs)) {
    if (!latest.has(run.task.id)) latest.set(run.task.id, run);
  }
  return latest;
}

export function isDefinitionDeleted(
  run: TaskRun,
  definitions: readonly TaskDefinition[],
): boolean {
  return !definitions.some((def) => def.id === run.task.id);
}

/** Formats Unix epoch seconds cleanly, falling back if `zone` is invalid. */
export function formatEpochSeconds(
  seconds: number,
  lang: string,
  zone?: string,
): string {
  const date = new Date(seconds * 1000);
  if (Number.isNaN(date.getTime())) return String(seconds);
  const options: Intl.DateTimeFormatOptions = {
    dateStyle: "medium",
    timeStyle: "short",
  };
  if (zone && zone.trim() !== "") {
    try {
      return new Intl.DateTimeFormat(lang, { ...options, timeZone: zone.trim() }).format(date);
    } catch {
      // Invalid or unrecognized IANA zone: fall through to local formatting.
    }
  }
  return new Intl.DateTimeFormat(lang, options).format(date);
}

export function formatRunDuration(
  startedAt: number,
  endedAt: number | null,
  nowSeconds = Math.floor(Date.now() / 1000),
): string {
  const end = endedAt ?? nowSeconds;
  const elapsed = Math.max(0, Math.floor(end - startedAt));
  const hours = Math.floor(elapsed / 3600);
  const minutes = Math.floor((elapsed % 3600) / 60);
  const seconds = elapsed % 60;
  if (hours > 0) return `${hours}h ${String(minutes).padStart(2, "0")}m`;
  if (minutes > 0) return `${minutes}m ${String(seconds).padStart(2, "0")}s`;
  return `${seconds}s`;
}

export function newRequestId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  return `req-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
}
