// Pure conversational Task proposal module (phase 5): redacts secrets, selects
// one sanitized chat message, parses EN/ES schedules with zone-local next runs,
// and refuses to invent ambiguous schedules. Always produces `automatic: false`.
import type { TaskDraft, TaskSchedule, TranscriptMessage } from "@/contracts/types";
import {
  DEFAULT_INTERVAL_MINUTES,
  defaultTaskDraft,
  detectLocalZone,
  type TaskDefaultsInput,
} from "./task-form.ts";

export type ProposalWarning =
  | "missing_time"
  | "missing_cadence"
  | "missing_weekday"
  | "vague_schedule"
  | "unsupported_multi_day"
  | "past_occurrence"
  | "invalid_time"
  | "secrets_redacted";

export interface SelectableMessage {
  id: string;
  role: "user" | "assistant";
  text: string;
  preview: string;
  at: string | null;
  redacted: boolean;
}

export interface ScheduleParseResult {
  schedule: TaskSchedule | null;
  warning: Exclude<ProposalWarning, "secrets_redacted"> | null;
  strippedText: string;
}

export interface TaskProposalInput {
  request: string;
  selectedMessage: SelectableMessage | null;
  defaults?: TaskDefaultsInput;
  nowMs?: number;
  zone?: string;
}

export interface TaskProposalResult {
  draft: TaskDraft;
  warnings: ProposalWarning[];
  canReview: boolean;
  ambiguous: boolean;
  secretsRedacted: boolean;
}

const SECRET_RULES: ReadonlyArray<[RegExp, string]> = [
  [/-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----/g, "[REDACTED]"],
  [/\b(?:sk-(?:proj-|ant-|live-|test-)?[A-Za-z0-9_-]{12,}|pk_(?:live|test)_[A-Za-z0-9]{12,}|gh[pousr]_[A-Za-z0-9]{16,}|github_pat_[A-Za-z0-9_]{20,}|xox[baprs]-[A-Za-z0-9-]{10,}|AIza[0-9A-Za-z_-]{20,}|AKIA[0-9A-Z]{16})\b/g, "[REDACTED]"],
  [/\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b/g, "[REDACTED]"],
  [/(\b(?:Authorization\s*:\s*)?(?:Bearer|Basic)\s+)((?!\[REDACTED\])[A-Za-z0-9._~+/=-]{8,})/gi, "$1[REDACTED]"],
  [/(\bhttps?:\/\/)([^:@\s/]+):([^@\s/]+)@/gi, "$1[REDACTED]@"],
  [/(\b[A-Z0-9_]*(?:api[_-]?key|secret|token|password|passwd|pwd|private[_-]?key|access[_-]?key|client[_-]?secret|auth[_-]?token|cookie)\b\s*[:=]\s*["']?)((?!\[REDACTED\])[^\s"',;}{]{4,})(["']?)/gi, "$1[REDACTED]$3"],
];

const HIDDEN_BLOCK_RE =
  /<(thinking|think|reasoning|system|system-reminder|tool_call|tool_use|tool_result|approval|permission)\b[^>]*>[\s\S]*?<\/\1>/gi;
const CONTROL_LINE_RE =
  /^\s*(?:\[(?:system|tool|thinking|reasoning|approval|permission|request)\]|(?:system|tool|thinking|approval|permission)\s*:)/i;
const APPROVAL_JSON_RE = /"(?:extension_ui_request|requestId|confirmed)"\s*:/i;
const APPROVAL_ONLY_RE =
  /^(?:approve[ds]?|allow(?:\s+once|\s+this)?|permit(?:ir)?(?:\s+una\s+vez)?|confirm(?:ed|ado)?|den(?:y|ied)|denegado|cancel(?:led|ed|ado)?|grant(?:ed)?|permission\s+granted|ok(?:ay)?(?:,?\s*(?:run|proceed|go\s+ahead|do\s+it|allow))?|yes(?:,?\s*(?:run|proceed|go\s+ahead|allow|approve|confirm))?|s[ií](?:,?\s*(?:ejecuta|contin[uú]a|permite|aprueba|confirma))?|go\s+ahead|proceed|adelante)[.!?\s]*$/i;
const DEICTIC_ONLY_RE =
  /^(?:please\s+|por\s+favor\s+)?(?:do|run|repeat|schedule|execute|haz|hacer|ejecuta|programa|repite)(?:\s+(?:this|that|it|esto|eso|lo))?[,.\s]*$/i;

const WEEKDAY_SHORT: Record<string, number> = {
  Sun: 0, Mon: 1, Tue: 2, Wed: 3, Thu: 4, Fri: 5, Sat: 6,
};

const WEEKDAY_PATTERNS: ReadonlyArray<[RegExp, number]> = [
  [/\b(?:sundays?|domingos?|(?:every|each|on|next|this)\s+sun)\b/gi, 0],
  [/\b(?:mondays?|lunes|(?:every|each|on|next|this)\s+mon)\b/gi, 1],
  [/\b(?:tuesdays?|martes|(?:every|each|on|next|this)\s+tues?)\b/gi, 2],
  [/\b(?:wednesdays?|mi[eé]rcoles|(?:every|each|on|next|this)\s+wed)\b/gi, 3],
  [/\b(?:thursdays?|jueves|(?:every|each|on|next|this)\s+thur?s?)\b/gi, 4],
  [/\b(?:fridays?|viernes|(?:every|each|on|next|this)\s+fri)\b/gi, 5],
  [/\b(?:saturdays?|s[aá]bados?|(?:every|each|on|next|this)\s+sat)\b/gi, 6],
];

const PERIOD_SRC =
  "(a\\.?m\\.?|p\\.?m\\.?|de\\s+la\\s+ma[nñ]ana|de\\s+la\\s+madrugada|de\\s+la\\s+tarde|de\\s+la\\s+noche|del\\s+mediod[ií]a)";
const TIME_WITH_PREP_RE = new RegExp(
  `\\b(?:at|a\\s+las?)\\s+(\\d{1,2})(?::(\\d{2}))?(?:\\s*h(?:rs?)?)?(?:\\s*${PERIOD_SRC})?(?=\\s|$|[,.;)!?])`,
  "i",
);
const TIME_COLON_RE = new RegExp(`\\b(\\d{1,2}):(\\d{2})(?:\\s*${PERIOD_SRC})?(?=\\s|$|[,.;)!?])`, "i");
const TIME_PERIOD_RE = new RegExp(`\\b(\\d{1,2})\\s*${PERIOD_SRC}(?=\\s|$|[,.;)!?])`, "i");

const WEEKDAYS_RE =
  /\b(?:every\s+weekday|on\s+weekdays|weekdays|workdays|mon(?:day)?\s*(?:to|through|-|–)\s*fri(?:day)?|(?:todos\s+los\s+)?d[ií]as\s+(?:laborables|h[aá]biles)|entre\s+semana|(?:de\s+)?lunes\s+a\s+viernes)\b/i;
const DAILY_RE =
  /\b(?:every\s*day|each\s+day|daily|todos\s+los\s+d[ií]as|cada\s+d[ií]a|diariamente|a\s+diario)\b/i;
const WEEKLY_NO_DAY_RE =
  /\b(?:every\s+week|each\s+week|weekly|cada\s+semana|todas\s+las\s+semanas|semanalmente)\b/i;
const RECURRING_DAY_RE =
  /\b(?:every|each|todos\s+los|cada|los|sundays|mondays|tuesdays|wednesdays|thursdays|fridays|saturdays)\b/i;
const ONCE_DAY_RE =
  /\b(?:once|una\s+vez|(?:next|this|el\s+pr[oó]ximo|este)\s+(?:sun|mon|tue|wed|thu|fri|sat|domingo|lunes|martes|mi[eé]rcoles|jueves|viernes|s[aá]bado))\b/i;
const VAGUE_SCHEDULE_RE =
  /\b(?:morning|afternoon|evening|night|later|soon|sometime|periodically|regularly|frequently|every\s+now\s+and\s+then|(?:por|en)\s+la\s+(?:ma[nñ]ana|tarde|noche)|luego|m[aá]s\s+tarde|pronto|peri[oó]dicamente|regularmente|de\s+vez\s+en\s+cuando)\b/i;
const ISO_DATE_RE = /\b(?:on\s+|el\s+)?(\d{4})-(\d{2})-(\d{2})\b/i;
const ZONE_TOKEN_RE = /\b(?:(?:in|en)\s+)?(UTC|[A-Z][A-Za-z_]+(?:\/[A-Za-z0-9_+-]+){1,2})\b/g;

/** Redacts common API keys, tokens, credentials and private keys from text. */
export function redactSecrets(text: string): { text: string; redacted: boolean } {
  let out = text;
  let redacted = false;
  for (const [pattern, replacement] of SECRET_RULES) {
    const next = out.replace(pattern, replacement);
    if (next !== out) {
      redacted = true;
      out = next;
    }
  }
  return { text: out, redacted };
}

/** Strips hidden thinking/system/tool blocks and redacts secrets. */
export function sanitizeConversationText(raw: string): { text: string; redacted: boolean } {
  const filtered = raw
    .replace(HIDDEN_BLOCK_RE, "")
    .split(/\r?\n/)
    .filter((line) => !CONTROL_LINE_RE.test(line))
    .join("\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
  return redactSecrets(filtered);
}

/** Rejects one-time approval, confirmation or UI-request turns. */
export function isApprovalOrControlMessage(text: string): boolean {
  const trimmed = text.trim();
  return trimmed === "" || APPROVAL_JSON_RE.test(trimmed) || APPROVAL_ONLY_RE.test(trimmed);
}

/** Extracts bounded selectable user/assistant messages (newest first). */
export function extractSelectableMessages(
  messages: readonly TranscriptMessage[],
  limit = 12,
): SelectableMessage[] {
  const out: SelectableMessage[] = [];
  for (let i = messages.length - 1; i >= 0 && out.length < limit; i -= 1) {
    const msg = messages[i];
    if (msg.role !== "user" && msg.role !== "assistant") continue;
    const { text, redacted } = sanitizeConversationText(msg.text);
    if (isApprovalOrControlMessage(text)) continue;
    const flat = text.replace(/\s+/g, " ").trim();
    const preview = flat.length > 100 ? `${flat.slice(0, 99)}…` : flat;
    out.push({ id: `msg-${i}`, role: msg.role, text, preview, at: msg.at, redacted });
  }
  return out;
}

function isValidZone(zone: string): boolean {
  try {
    new Intl.DateTimeFormat("en-US", { timeZone: zone });
    return true;
  } catch {
    return false;
  }
}

function resolveZone(text: string, fallbackZone?: string): { zone: string; cleaned: string } {
  for (const m of text.matchAll(ZONE_TOKEN_RE)) {
    const candidate = m[1];
    if (candidate && isValidZone(candidate)) {
      return { zone: candidate, cleaned: text.replace(m[0], " ") };
    }
  }
  if (fallbackZone && isValidZone(fallbackZone)) return { zone: fallbackZone, cleaned: text };
  return { zone: detectLocalZone(), cleaned: text };
}

function localPartsInZone(nowMs: number, zone: string) {
  const parts = new Intl.DateTimeFormat("en-US", {
    timeZone: zone,
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
    weekday: "short",
  }).formatToParts(new Date(nowMs));
  const get = (type: string) => parts.find((p) => p.type === type)?.value ?? "";
  const rawHour = Number(get("hour"));
  return {
    year: Number(get("year")),
    month: Number(get("month")),
    day: Number(get("day")),
    hour: rawHour === 24 ? 0 : rawHour,
    minute: Number(get("minute")),
    weekday: WEEKDAY_SHORT[get("weekday")] ?? 0,
  };
}

function formatStart(y: number, m: number, d: number, hh: number, mm: number): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${y}-${pad(m)}-${pad(d)}T${pad(hh)}:${pad(mm)}`;
}

function addDays(y: number, m: number, d: number, delta: number) {
  const dt = new Date(Date.UTC(y, m - 1, d + delta));
  return { year: dt.getUTCFullYear(), month: dt.getUTCMonth() + 1, day: dt.getUTCDate() };
}

function isRealDate(y: number, m: number, d: number): boolean {
  const dt = new Date(Date.UTC(y, m - 1, d));
  return dt.getUTCFullYear() === y && dt.getUTCMonth() + 1 === m && dt.getUTCDate() === d;
}

function makeSchedule(kind: TaskSchedule["kind"], zone: string, start: string): TaskSchedule {
  return { kind, zone, start, every: DEFAULT_INTERVAL_MINUTES, missed: "latest" };
}

function parseClock(
  text: string,
): { hour: number; minute: number; cleaned: string; invalid?: false } | { invalid: true } | null {
  const m = TIME_WITH_PREP_RE.exec(text) ?? TIME_COLON_RE.exec(text) ?? TIME_PERIOD_RE.exec(text);
  if (!m) return null;
  let hour = Number(m[1]);
  const minute = m.length === 4 && m[2] !== undefined && /^\d{2}$/.test(m[2]) ? Number(m[2]) : 0;
  const period = (m[m.length - 1] ?? "").toLowerCase().replace(/\./g, "").trim();
  if (!Number.isInteger(hour) || !Number.isInteger(minute) || minute < 0 || minute > 59) {
    return { invalid: true };
  }
  if (period) {
    if (hour < 1 || hour > 12) return { invalid: true };
    if (period === "pm" || period.includes("tarde") || period.includes("noche")) {
      hour = hour === 12 ? 12 : hour + 12;
    } else if (
      period === "am" ||
      period.includes("mañana") ||
      period.includes("manana") ||
      period.includes("madrugada")
    ) {
      hour = hour === 12 ? 0 : hour;
    }
  } else if (hour < 0 || hour > 23) {
    return { invalid: true };
  }
  return { hour, minute, cleaned: text.replace(m[0], " ") };
}

function findWeekdays(text: string): { days: number[]; cleaned: string } {
  const days = new Set<number>();
  let cleaned = text;
  for (const [re, day] of WEEKDAY_PATTERNS) {
    if (cleaned.match(re)) {
      days.add(day);
      cleaned = cleaned.replace(re, " ");
    }
  }
  cleaned = cleaned.replace(
    /\b(?:every|each|on|todos\s+los|cada|los|el\s+pr[oó]ximo|next|this|este)\s*(?=$|[,.])/gi,
    " ",
  );
  return { days: [...days], cleaned };
}

/** Parses EN/ES schedule text into a concrete zone-local TaskSchedule, or warns on ambiguity. */
export function parseSchedulePhrase(
  request: string,
  nowMs = Date.now(),
  preferredZone?: string,
): ScheduleParseResult {
  const { zone, cleaned: noZone } = resolveZone(request, preferredZone);
  const clock = parseClock(noZone);
  if (clock && clock.invalid) {
    return { schedule: null, warning: "invalid_time", strippedText: request.trim() };
  }
  let rest = clock ? clock.cleaned : noZone;
  const now = localPartsInZone(nowMs, zone);
  const nowMins = now.hour * 60 + now.minute;
  const targetMins = clock ? clock.hour * 60 + clock.minute : -1;

  const iso = ISO_DATE_RE.exec(rest);
  if (iso) {
    const [y, m, d] = [Number(iso[1]), Number(iso[2]), Number(iso[3])];
    rest = rest.replace(iso[0], " ").trim();
    if (!isRealDate(y, m, d)) return { schedule: null, warning: "invalid_time", strippedText: rest };
    if (!clock) return { schedule: null, warning: "missing_time", strippedText: rest };
    const start = formatStart(y, m, d, clock.hour, clock.minute);
    if (start <= formatStart(now.year, now.month, now.day, now.hour, now.minute)) {
      return { schedule: null, warning: "past_occurrence", strippedText: rest };
    }
    return { schedule: makeSchedule("once", zone, start), warning: null, strippedText: rest };
  }

  if (WEEKDAYS_RE.test(rest)) {
    rest = rest.replace(WEEKDAYS_RE, " ").trim();
    if (!clock) return { schedule: null, warning: "missing_time", strippedText: rest };
    let delta = targetMins > nowMins ? 0 : 1;
    while ((now.weekday + delta) % 7 === 0 || (now.weekday + delta) % 7 === 6) delta += 1;
    const next = addDays(now.year, now.month, now.day, delta);
    return {
      schedule: makeSchedule("weekdays", zone, formatStart(next.year, next.month, next.day, clock.hour, clock.minute)),
      warning: null,
      strippedText: rest,
    };
  }

  if (DAILY_RE.test(rest)) {
    rest = rest.replace(DAILY_RE, " ").trim();
    if (!clock) return { schedule: null, warning: "missing_time", strippedText: rest };
    const next = addDays(now.year, now.month, now.day, targetMins > nowMins ? 0 : 1);
    return {
      schedule: makeSchedule("daily", zone, formatStart(next.year, next.month, next.day, clock.hour, clock.minute)),
      warning: null,
      strippedText: rest,
    };
  }

  const recurringCue = RECURRING_DAY_RE.test(rest);
  const onceDayCue = ONCE_DAY_RE.test(rest);
  const foundDays = findWeekdays(rest);
  if (foundDays.days.length > 1) {
    return { schedule: null, warning: "unsupported_multi_day", strippedText: foundDays.cleaned.trim() };
  }
  if (foundDays.days.length === 1) {
    rest = foundDays.cleaned.trim();
    if (!clock) return { schedule: null, warning: "missing_time", strippedText: rest };
    let delta = (foundDays.days[0] - now.weekday + 7) % 7;
    if (delta === 0 && targetMins <= nowMins) delta = 7;
    const next = addDays(now.year, now.month, now.day, delta);
    const kind: TaskSchedule["kind"] = onceDayCue && !recurringCue ? "once" : "weekly";
    return {
      schedule: makeSchedule(kind, zone, formatStart(next.year, next.month, next.day, clock.hour, clock.minute)),
      warning: null,
      strippedText: rest,
    };
  }

  const hasVagueTime = VAGUE_SCHEDULE_RE.test(rest);
  const tomorrowRe = /\b(?:tomorrow|ma[nñ]ana)\b/i;
  const todayRe = /\b(?:today|hoy)\b/i;
  const onceRe = /\b(?:once|una\s+vez)\b/i;
  const cleanRest = rest.replace(/(?:por|en)\s+la\s+(?:ma[nñ]ana|tarde|noche)/gi, " ");
  if (tomorrowRe.test(cleanRest) || todayRe.test(cleanRest) || onceRe.test(cleanRest)) {
    const isTomorrow = tomorrowRe.test(cleanRest);
    const isToday = todayRe.test(cleanRest);
    rest = cleanRest.replace(tomorrowRe, " ").replace(todayRe, " ").replace(onceRe, " ").trim();
    if (!clock) return { schedule: null, warning: "missing_time", strippedText: rest };
    if (isToday && targetMins <= nowMins) {
      return { schedule: null, warning: "past_occurrence", strippedText: rest };
    }
    const delta = isTomorrow ? 1 : isToday ? 0 : targetMins > nowMins ? 0 : 1;
    const next = addDays(now.year, now.month, now.day, delta);
    return {
      schedule: makeSchedule("once", zone, formatStart(next.year, next.month, next.day, clock.hour, clock.minute)),
      warning: null,
      strippedText: rest,
    };
  }

  if (WEEKLY_NO_DAY_RE.test(rest)) return { schedule: null, warning: "missing_weekday", strippedText: rest.trim() };
  if (clock) return { schedule: null, warning: "missing_cadence", strippedText: rest.trim() };
  if (hasVagueTime) return { schedule: null, warning: "vague_schedule", strippedText: rest.trim() };
  return { schedule: null, warning: null, strippedText: rest.trim() };
}

function cleanLabel(raw: string): string {
  return raw
    .replace(/\b(?:every|each|todos\s+los|cada|once|una\s+vez)\s*$/i, "")
    .replace(/\s+/g, " ")
    .replace(/^[\s,.:;-]+|[\s,.:;-]+$/g, "")
    .trim();
}

function deriveTitle(text: string): string {
  const compact = (text.split(/\r?\n/)[0] ?? "").replace(/\s+/g, " ").trim();
  return compact.length > 60 ? `${compact.slice(0, 59)}…` : compact;
}

/** Builds a safe, editable TaskDraft from a request and optional selected message. */
export function buildTaskProposal(input: TaskProposalInput): TaskProposalResult {
  const reqRedacted = redactSecrets(input.request.trim());
  const parsed = parseSchedulePhrase(reqRedacted.text, input.nowMs, input.zone);
  const stripped = cleanLabel(parsed.strippedText);
  const selected = input.selectedMessage;
  const secretsRedacted = reqRedacted.redacted || Boolean(selected?.redacted);

  const warnings: ProposalWarning[] = [];
  if (parsed.warning) warnings.push(parsed.warning);
  if (secretsRedacted) warnings.push("secrets_redacted");

  const hasLabel = stripped !== "" && !DEICTIC_ONLY_RE.test(stripped);
  const instructions = selected ? selected.text : hasLabel ? stripped : reqRedacted.text;
  const titleSource = hasLabel ? stripped : selected?.text ?? reqRedacted.text;

  const draft: TaskDraft = {
    ...defaultTaskDraft(input.defaults),
    name: deriveTitle(titleSource),
    instructions,
    schedule: parsed.schedule,
    automatic: false,
  };

  const hasContent = reqRedacted.text !== "" || selected !== null;
  const ambiguous = parsed.warning !== null;
  return { draft, warnings, canReview: hasContent && !ambiguous, ambiguous, secretsRedacted };
}

export const PROPOSAL_COPY = {
  en: {
    title: "Propose a task",
    close: "Close task proposal",
    manage: "Manage tasks",
    placeholder: "e.g. Do this every Monday at 09:00",
    pickBtn: "Use one chat message",
    hidePicker: "Hide messages",
    loadingChat: "Loading messages…",
    noMessages: "No reusable messages found in this chat.",
    selectedNote: "Using 1 selected message as instructions.",
    clearPick: "Clear",
    reviewBtn: "Review in editor",
    autoOff: "Automatic starts stay off until reviewed and saved.",
    warn_missing_time: "Specify an exact clock time (e.g. 09:00) so no time is guessed.",
    warn_missing_cadence: "Specify when it repeats (once, daily, weekdays, or a weekday).",
    warn_missing_weekday: "Specify which weekday (e.g. Monday) for a weekly schedule.",
    warn_vague_schedule: "Schedule is ambiguous. Give an explicit cadence and clock time.",
    warn_unsupported_multi_day: "Pick a single weekday, weekdays, or daily cadence.",
    warn_past_occurrence: "That date and time has already passed. Pick a future time.",
    warn_invalid_time: "Clock time or date is not valid.",
    warn_secrets_redacted: "Sensitive values were redacted from the draft.",
  },
  es: {
    title: "Proponer una tarea",
    close: "Cerrar propuesta",
    manage: "Gestionar tareas",
    placeholder: "ej. Haz esto todos los lunes a las 9",
    pickBtn: "Usar un mensaje del chat",
    hidePicker: "Ocultar mensajes",
    loadingChat: "Cargando mensajes…",
    noMessages: "No hay mensajes reutilizables en este chat.",
    selectedNote: "Usando 1 mensaje seleccionado como instrucciones.",
    clearPick: "Quitar",
    reviewBtn: "Revisar en el editor",
    autoOff: "El inicio automático queda apagado hasta revisarlo y guardarlo.",
    warn_missing_time: "Indica una hora exacta (ej. 09:00) para no inventar horarios.",
    warn_missing_cadence: "Indica la frecuencia (una vez, diaria, laborables o un día).",
    warn_missing_weekday: "Indica qué día de la semana (ej. lunes) para repetir semanalmente.",
    warn_vague_schedule: "El horario es ambiguo. Indica frecuencia y hora exactas.",
    warn_unsupported_multi_day: "Elige un solo día, días laborables o frecuencia diaria.",
    warn_past_occurrence: "Esa fecha y hora ya pasó. Indica una hora futura.",
    warn_invalid_time: "La hora o fecha indicada no es válida.",
    warn_secrets_redacted: "Se ocultaron datos sensibles en el borrador.",
  },
} as const;

export type ProposalCopyKey = keyof typeof PROPOSAL_COPY.en;
export type ProposalWarningKey = `warn_${ProposalWarning}`;
