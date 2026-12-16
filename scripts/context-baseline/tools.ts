// Arguments, paths and result text never enter the exported observations.
import { count, samples } from "./metrics.ts";
import { opaque, record, type RawEntry } from "./parse.ts";
import { delegation } from "./timing.ts";

const publicNames = new Set(["read", "write", "edit", "bash", "grep", "find", "ls", "run_agent", "run_agents"]);
function label(name: unknown) {
  if (typeof name !== "string" || !name) return "unknown";
  return publicNames.has(name) ? name : `tool-${opaque(name)}`;
}

function signature(name: string, args: unknown) {
  if (!args || typeof args !== "object") return null;
  try {
    return opaque(JSON.stringify([name, args], (_, v: unknown) =>
      v && typeof v === "object" && !Array.isArray(v)
        ? Object.fromEntries(Object.entries(v).sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0)) : v));
  } catch { return null; }
}

function textBytes(content: unknown) {
  if (typeof content === "string") return Buffer.byteLength(content);
  if (!Array.isArray(content)) return null;
  let bytes = 0;
  for (const block of content.map(record)) {
    if (block.type !== "text") continue;
    if (typeof block.text !== "string") return null;
    bytes += Buffer.byteLength(block.text);
  }
  return bytes;
}

interface Observation {
  name: string;
  call: boolean;
  result: boolean;
  durationMs: number | null;
  bytes: number | null;
  failed: boolean | null;
}

function observation(name: string, call: boolean): Observation {
  return { name, call, result: false, durationMs: null, bytes: null, failed: null };
}

export function inspectTools(entries: RawEntry[]) {
  const observations: Observation[] = [];
  const pending = new Map<string, { event: Observation; key: string | null }[]>();
  const seen = new Set<string>(), failed = new Set<string>();
  const reads = new Map<string, { firstRead: number; count: number; ranges: Set<string> }>();
  const quality = { identicalCalls: 0, retriesAfterError: 0, repeatedFailures: 0,
    readsWithPath: 0, repeatedPaths: 0, sameReadWithoutObservedEdit: 0 };

  function call(block: Record<string, unknown>) {
    const name = label(block.name);
    const event = observation(name, true);
    observations.push(event);
    const key = signature(name, block.arguments);
    if (key) {
      if (seen.has(key)) quality.identicalCalls++;
      if (failed.has(key)) quality.retriesAfterError++;
      seen.add(key);
    }
    const path = record(block.arguments).path;
    if (typeof path === "string" && path) {
      if (name === "edit" || name === "write") reads.get(path)?.ranges.clear();
      if (name === "read") {
        const file = reads.get(path) ?? { firstRead: quality.readsWithPath, count: 0, ranges: new Set<string>() };
        quality.readsWithPath++;
        if (file.count > 0) quality.repeatedPaths++;
        file.count++;
        if (key && file.ranges.has(key)) quality.sameReadWithoutObservedEdit++;
        if (key) file.ranges.add(key);
        reads.set(path, file);
      }
    }
    if (typeof block.id === "string" && block.id) {
      const queue = pending.get(block.id) ?? [];
      queue.push({ event, key });
      pending.set(block.id, queue);
    }
  }

  for (const entry of entries) {
    const m = record(entry.message);
    if (m.role === "assistant" && Array.isArray(m.content)) {
      for (const block of m.content.map(record)) if (block.type === "toolCall") call(block);
    } else if (m.role === "toolResult") {
      const match = typeof m.toolCallId === "string" ? pending.get(m.toolCallId)?.shift() : undefined;
      const result = match?.event ?? observation(label(m.toolName), false);
      if (!match) observations.push(result);
      result.result = true;
      result.durationMs = count(m.durationMs);
      result.bytes = textBytes(m.content);
      result.failed = typeof m.isError === "boolean" ? m.isError : null;
      if (match?.key && result.failed !== null) {
        if (result.failed) {
          if (failed.has(match.key)) quality.repeatedFailures++;
          failed.add(match.key);
        } else failed.delete(match.key);
      }
    }
  }
  const rereadFiles = [...reads.values()].filter(f => f.count > 1)
    .map(({ firstRead, count }) => ({ firstRead, count })).sort((a, b) => b.count - a.count);
  return { observations, rereadFiles, quality: { ...quality, uniqueReadPaths: reads.size } };
}

export function toolStats(events: Observation[]) {
  const results = events.filter(e => e.result);
  const groups = Map.groupBy(events, e => e.name);
  const tools = [...groups].sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0).map(([name, group]) => {
    const completed = group.filter(e => e.result);
    return {
      name, calls: group.filter(e => e.call).length, results: completed.length,
      errors: completed.filter(e => e.failed).length,
      measuredDurationMs: samples(completed.map(e => e.durationMs), "ms", "toolResult.durationMs"),
      bytes: samples(completed.map(e => e.bytes), "bytes", "stored UTF-8 text"),
    };
  });
  return {
    calls: events.filter(e => e.call).length, results: results.length,
    paired: results.filter(e => e.call).length, knownOutcomes: results.filter(e => e.failed !== null).length,
    delegations: events.filter(e => e.call && delegation(e.name)).length,
    largest: results.flatMap((e, index) => e.bytes === null ? [] : [{ index, name: e.name, bytes: e.bytes }])
      .sort((a, b) => b.bytes - a.bytes).slice(0, 10), tools,
  };
}
