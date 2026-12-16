// Count the append history once, including abandoned work. Never follow a
// parent link backwards to manufacture elapsed time across a branch switch.
import { count, metric, samples } from "./metrics.ts";
import { instant, isAcp, opaque, record, type RawEntry } from "./parse.ts";
import { timeline } from "./timing.ts";
import { inspectTools, toolStats } from "./tools.ts";
import { usageOf } from "./usage.ts";

interface Group {
  entries: RawEntry[];
  user: boolean;
  state: string;
  chain: number;
}

function split(entries: RawEntry[]) {
  const groups: Group[] = [];
  let group: Group | undefined;
  let last: unknown = null;
  let chain = 0, malformed = 0, breaks = 0;
  const boundaries = new Set(["session", "invalid"]);
  for (const e of entries) {
    const role = record(e.message).role;
    if (boundaries.has(e.type) || ("parentId" in e && e.parentId !== last)) {
      if (group?.user) group.state = "interrupted";
      if (e.type === "invalid") malformed++;
      if (e.type !== "session") breaks++;
      group = undefined;
      last = null;
      chain++;
      if (boundaries.has(e.type)) continue;
    }
    last = e.id;
    if (role === "user" || !group) {
      if (group?.user) group.state = "interrupted";
      const user = role === "user";
      group = { entries: [], user, state: user ? "open" : "unscoped", chain };
      groups.push(group);
    }
    group.entries.push(e);
    const stop = record(e.message).stopReason;
    if (role === "assistant" && (stop === "stop" || stop === "length" || stop === "error" || stop === "aborted")) {
      if (group.user) group.state = stop;
      group = undefined;
    }
  }
  return { groups, malformed, breaks };
}

function compaction(e: RawEntry, previous: RawEntry | undefined, previousSize: number | null) {
  const chars = typeof e.summary === "string" ? Array.from(e.summary).length : null;
  const time = instant(e.timestamp), before = instant(previous?.timestamp);
  const reason = e.reason === "manual" || e.reason === "threshold" || e.reason === "overflow" || e.reason === "preventive"
    ? e.reason : null;
  return {
    timestampMs: time, reason, outcome: chars ? "recorded-summary" : null,
    fallback: typeof e.fallback === "boolean" ? e.fallback : null,
    durationMs: metric(count(e.durationMs), "ms", "explicit compaction.durationMs"),
    gapMs: metric(before !== null && time !== null && time >= before ? time - before : null,
      "ms", "previous active entry to compaction; not measured latency", true),
    summaryChars: metric(chars, "chars", "Unicode code points"),
    deltaChars: metric(chars === null || previousSize === null ? null : chars - previousSize, "chars", "vs previous on chain"),
    summaryTokens: metric(chars === null ? null : Math.ceil(chars / 4), "tokens", "4 chars/token heuristic", true),
    tokensBefore: metric(count(e.tokensBefore), "tokens", "compaction.tokensBefore"),
    tokensAfter: metric(count(e.tokensAfter), "tokens", "explicit compaction.tokensAfter"),
    nextPrompt: metric(null, "tokens", "next chat prompt in segment", true),
    usage: usageOf(e),
  };
}

type Compaction = ReturnType<typeof compaction>;

function segment(group: Group, index: number, items: Compaction[], prior: number | null) {
  const { entries, state, user } = group;
  const start = instant(entries[0].timestamp), end = instant(entries[entries.length - 1].timestamp);
  const closed = user && state !== "open" && state !== "interrupted";
  const timing = closed && start !== null && end !== null ? timeline(entries, start, end) : null;
  const usage = [];
  const compactionIndices: number[] = [];
  let pending: Compaction | undefined;
  for (const [i, e] of entries.entries()) {
    if (e.type === "compaction") {
      pending = compaction(e, user ? entries[i - 1] : undefined, prior);
      prior = pending.summaryChars.value;
      compactionIndices.push(items.length);
      items.push(pending);
    } else if (record(e.message).role === "assistant") {
      const sample = usageOf(e);
      usage.push(sample);
      if (pending) {
        pending.nextPrompt = metric(sample.prompt, "tokens", "next chat prompt in segment", true);
        pending = undefined;
      }
    }
  }
  const prompts = usage.map(u => u.prompt);
  const last = usage.at(-1);
  const context = {
    start: metric(prompts[0] ?? null, "tokens", "first recorded prompt", true),
    end: metric(last?.prompt && last.output !== null ? last.prompt + last.output : null,
      "tokens", "last prompt plus output; not live context", true),
    peakPrompt: samples(prompts, "tokens", "recorded prompt", "max", true),
  };
  return { index, user, state, start, end, timing, context, usage, compactionIndices, ...inspectTools(entries) };
}

export function analyzeEntries(entries: RawEntry[], options: { source: string }) {
  const { groups, malformed, breaks } = split(entries);
  const segments = [];
  const items: Compaction[] = [];
  const assistants = entries.map(e => record(e.message)).filter(m => m.role === "assistant");
  const acpOnly = assistants.length > 0 && assistants.every(isAcp) && !entries.some(e => e.type === "compaction");
  let chain = -1, excludedAcpGroups = 0, unclassified = 0;
  let lastSize: number | null = null;
  for (const group of groups) {
    if (acpOnly || group.entries.some(e => isAcp(e) || isAcp(record(e.message)))) {
      excludedAcpGroups++;
      lastSize = null;
      continue;
    }
    if (chain !== group.chain) lastSize = null;
    chain = group.chain;
    if (!group.entries.some(e => {
      const role = record(e.message).role;
      return e.type === "compaction" || role === "user" || role === "assistant" || role === "toolResult";
    })) continue;
    if (!group.entries.some(e => e.type === "compaction" || typeof record(e.message).provider === "string")) unclassified++;
    const result = segment(group, segments.length, items, lastSize);
    if (result.compactionIndices.length) lastSize = items.at(-1)?.summaryChars.value ?? null;
    segments.push(result);
  }
  return {
    source: opaque(options.source), malformed, breaks, acpOnly, excludedAcpGroups, unclassified, segments,
    tools: toolStats(segments.flatMap(s => s.observations)),
    compactions: { count: items.length, items },
  };
}

export type Session = ReturnType<typeof analyzeEntries>;
