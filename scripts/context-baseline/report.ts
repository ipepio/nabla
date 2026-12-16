// Aggregate observations, not per-file averages. Timing uses the same cohort
// of closed, ordered user segments throughout. Event counts include orphan work.
import type { Session } from "./analyze.ts";
import { metric, ratio, samples, type Metric } from "./metrics.ts";
import { record } from "./parse.ts";
import { delegation } from "./timing.ts";
import { toolStats } from "./tools.ts";
import { byModel, usageTotals } from "./usage.ts";

const version = "nabla-context/v1";
const tally = (n: number, unit: string) => metric(n, unit, "recorded count");
type Segment = Session["segments"][number];

function times(users: Segment[]) {
  const elapsed = users.map(s => s.timing?.elapsedMs ?? null);
  const duration = (key: "generationMs" | "compactionMs" | "toolMs" | "delegationMs" | "unattributedMs") =>
    samples(users.map(s => s.timing?.[key] ?? null), "ms", `segment union: ${key}`, "sum", true);
  const elapsedMs = samples(elapsed, "ms", "closed user segments", "sum", true);
  const compactionMs = duration("compactionMs"), delegationMs = duration("delegationMs");
  function share(part: Metric) {
    const pct = part.observed === elapsedMs.observed ? ratio(part.value, elapsedMs.value) : null;
    return metric(pct, "%", `${part.provenance} / elapsed`, true);
  }
  return {
    elapsedMs, medianMs: samples(elapsed, "ms", "closed user segments", "median", true),
    p95Ms: samples(elapsed, "ms", "closed user segments", "p95", true),
    generationMs: duration("generationMs"), toolMs: duration("toolMs"),
    delegationMs, delegationPct: share(delegationMs), compactionMs, compactionPct: share(compactionMs),
    unattributedMs: duration("unattributedMs"),
    timedCompactions: tally(users.filter(s => s.timing).reduce((n, s) => n + s.compactionIndices.length, 0), "summaries"),
    compactedSegmentsPct: metric(ratio(users.filter(s => s.compactionIndices.length).length, users.length), "%", "users with summaries / all users"),
  };
}

function quality(segments: Segment[]) {
  const sum = (key: keyof Segment["quality"]) => tally(segments.reduce((n, s) => n + s.quality[key], 0), "calls");
  const users = segments.filter(s => s.user);
  return {
    readsWithPath: sum("readsWithPath"), repeatedPaths: sum("repeatedPaths"),
    distinctPathsPerSegmentSum: tally(segments.reduce((n, s) => n + s.quality.uniqueReadPaths, 0), "path-segments"),
    sameReadWithoutObservedEdit: sum("sameReadWithoutObservedEdit"),
    identicalCalls: sum("identicalCalls"), retriesAfterError: sum("retriesAfterError"), repeatedFailures: sum("repeatedFailures"),
    aborted: tally(users.filter(s => s.state === "aborted").length, "segments"),
    failed: tally(users.filter(s => s.state === "error").length, "segments"),
    interrupted: tally(users.filter(s => s.state === "interrupted").length, "segments"),
    userCorrections: metric(null, "interventions", "not identifiable from roles"),
  };
}

export function buildReport(files: Session[]) {
  const sessions = files.filter(s => s.segments.length);
  const segments = sessions.flatMap(s => s.segments);
  const users = segments.filter(s => s.user);
  const items = sessions.flatMap(s => s.compactions.items);
  const sizes = items.map(i => i.summaryChars.value);
  const chat = segments.flatMap(s => s.usage);
  const summaries = items.map(i => i.usage);
  const observations = segments.flatMap(s => s.observations);
  const results = observations.filter(o => o.result);
  const agents = results.filter(o => delegation(o.name));
  const tools = toolStats(observations);
  const usage = usageTotals([...chat, ...summaries]);
  const metrics = {
    sessions: tally(sessions.length, "sessions"), userSegments: tally(users.length, "segments"),
    unscoped: tally(segments.length - users.length, "groups"),
    ...times(users), ...quality(segments),
    compactions: tally(items.length, "summaries"),
    summaryMedian: samples(sizes, "chars", "summaries", "median"),
    summaryP95: samples(sizes, "chars", "summaries", "p95"),
    summaryMax: samples(sizes, "chars", "summaries", "max"),
    medianGrowth: samples(items.map(i => i.deltaChars.value), "chars", "adjacent summaries", "median"),
    calls: tally(tools.calls, "calls"), results: tally(tools.results, "results"),
    toolErrors: samples(results.map(o => o.failed === null ? null : Number(o.failed)), "errors", "isError"),
    toolBytes: samples(results.map(o => o.bytes), "bytes", "stored UTF-8 text"),
    delegations: tally(tools.delegations, "calls"),
    delegationBytes: samples(agents.map(o => o.bytes), "bytes", "stored agent results"),
    childTokens: metric(null, "tokens", "no linked child ledger"),
    peakPrompt: samples(chat.map(u => u.prompt), "tokens", "chat prompt", "max", true),
    peakOccupancy: samples(chat.map(u => u.occupancyPct), "%", "prompt / explicit window", "max", true),
    ...usage,
  };
  return {
    version, metrics,
    evidence: {
      measured: "event counts, stored bytes, recorded usage, outcomes and explicit durations",
      estimated: "segment timing and shares, prompt sizes, occupancy, summary token heuristic",
      unavailable: "null; absence of a retained record does not imply absence of an attempt",
    },
    coverage: {
      files: files.length, acpOnly: files.filter(s => s.acpOnly).length,
      excludedAcpGroups: files.reduce((n, s) => n + s.excludedAcpGroups, 0),
      unclassified: files.reduce((n, s) => n + s.unclassified, 0),
      malformed: files.reduce((n, s) => n + s.malformed, 0), breaks: files.reduce((n, s) => n + s.breaks, 0),
      chatRecords: chat.length, inconsistentChatUsage: chat.filter(c => c.inconsistent).length,
      chatOverWindow: chat.filter(c => c.overWindow).length,
    },
    tools, chat: usageTotals(chat), compaction: usageTotals(summaries),
    byModel: byModel([...chat, ...summaries]),
    sessions: sessions.map(s => ({ ...s, timing: times(s.segments.filter(z => z.user)) })),
  };
}

export type Report = ReturnType<typeof buildReport>;

// Comparison reads saved reports as untrusted input. Never echo foreign keys,
// labels, text, provenance or paths even if the file claims our schema version.
export function compare(before: unknown, after: unknown) {
  const reference: Record<string, Metric> = buildReport([]).metrics;
  function extract(report: unknown, key: string, unit: string) {
    const row = record(record(record(report).metrics)[key]);
    if (record(report).version !== version || row.unit !== unit ||
        (row.value !== null && (typeof row.value !== "number" || !Number.isFinite(row.value)))) {
      throw new Error("Incompatible report");
    }
    const observed = typeof row.observed === "number" ? row.observed : null;
    const total = typeof row.total === "number" ? row.total : null;
    const status = row.status;
    if (status !== "measured" && status !== "estimated" && status !== "unavailable") {
      throw new Error("Unknown metric status");
    }
    if ((row.value === null) !== (status === "unavailable")) throw new Error("Inconsistent metric");
    return { value: row.value, observed, total, status };
  }
  const changes = Object.entries(reference).map(([name, { unit }]) => {
    const a = extract(before, name, unit), b = extract(after, name, unit);
    const delta = a.value === null || b.value === null ? null : b.value - a.value;
    return { name, unit, before: a, after: b, delta, percent: ratio(delta, a.value) };
  });
  return { version, changes };
}
