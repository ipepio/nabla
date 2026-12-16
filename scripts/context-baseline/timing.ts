// Wall-clock attribution is an estimate, even when individual tool durations
// are recorded. Each millisecond belongs to at most one top-level category.
import { count } from "./metrics.ts";
import { instant, record, type RawEntry } from "./parse.ts";

type Span = [number, number];
function union(spans: Span[]) {
  let end = -Infinity;
  let total = 0;
  for (const [a, b] of [...spans].sort(([x], [y]) => x - y)) {
    total += Math.max(0, b - Math.max(a, end));
    end = Math.max(end, b);
  }
  return total;
}

export function delegation(name: unknown) {
  return name === "run_agent" || name === "run_agents";
}

export function timeline(entries: RawEntry[], start: number, end: number) {
  const tools: Span[] = [], agents: Span[] = [], generation: Span[] = [], compaction: Span[] = [];
  let previous: number | null = null;
  let hasTools = false, hasDelegation = false, responses = 0, summaries = 0;
  const names = new Map<string, unknown>();
  for (const e of entries) {
    const t = instant(e.timestamp);
    if (t === null || t < start || t > end || (previous !== null && t < previous)) return null;
    const m = record(e.message);
    if (m.role === "toolResult") {
      hasTools = true;
      const name = typeof m.toolCallId === "string" ? names.get(m.toolCallId) ?? m.toolName : m.toolName;
      hasDelegation ||= delegation(name);
      const duration = count(m.durationMs);
      if (duration !== null) {
        const span: Span = [Math.max(start, t - duration), t];
        tools.push(span);
        if (delegation(name)) agents.push(span);
      }
    } else if (m.role === "assistant") {
      responses++;
      if (Array.isArray(m.content)) {
        for (const block of m.content.map(record)) {
          if (block.type !== "toolCall") continue;
          if (typeof block.id === "string") names.set(block.id, block.name);
          hasTools = true;
          hasDelegation ||= delegation(block.name);
        }
      }
      const origin = count(m.timestamp);
      // Inner Pi timestamp is a start proxy only when it fits this segment.
      if (origin !== null && origin >= start && origin < t) generation.push([origin, t]);
    } else if (e.type === "compaction") {
      summaries++;
      const duration = count(e.durationMs);
      const from = duration === null ? previous : Math.max(start, t - duration);
      if (from !== null) compaction.push([from, t]);
    }
    previous = t;
  }
  const toolMs = union(tools);
  const withCompaction = union([...tools, ...compaction]);
  const accounted = union([...tools, ...compaction, ...generation]);
  return {
    elapsedMs: end - start,
    toolMs: hasTools && !tools.length ? null : toolMs,
    delegationMs: hasDelegation && !agents.length ? null : union(agents),
    compactionMs: summaries && !compaction.length ? null : withCompaction - toolMs,
    generationMs: responses && !generation.length ? null : accounted - withCompaction,
    unattributedMs: end - start - accounted,
    timedResults: tools.length, timedResponses: generation.length, timedSummaries: compaction.length,
  };
}
