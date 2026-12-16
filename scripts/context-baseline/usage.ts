// One sample per recorded request/summary, not one per token category. Keep
// summary traffic separate from chat and never use a rolling sum as context.
import { count, ratio, samples } from "./metrics.ts";
import { instant, opaque, record, type RawEntry } from "./parse.ts";

function identity(value: unknown) {
  return typeof value === "string" && value ? opaque(value) : null;
}

export function usageOf(entry: RawEntry) {
  const summary = entry.type === "compaction";
  const row = summary ? entry : record(entry.message);
  const u = record(row.usage), cost = record(u.cost);
  const input = count(u.input), output = count(u.output);
  const cacheRead = count(u.cacheRead), cacheWrite = count(u.cacheWrite);
  const total = count(u.totalTokens);
  const complete = input !== null && output !== null && cacheRead !== null && cacheWrite !== null;
  const inconsistent = complete && total !== null && input + output + cacheRead + cacheWrite !== total;
  const failed = row.stopReason === "error" || row.stopReason === "aborted";
  const prompt = !summary && !failed && complete && !inconsistent && input + cacheRead + cacheWrite > 0
    ? input + cacheRead + cacheWrite : null;
  const window = count(row.contextWindow) || null;
  return {
    kind: summary ? "compaction" : "chat", timestampMs: instant(entry.timestamp),
    provider: identity(row.provider), model: identity(row.model),
    input, output, cacheRead, cacheWrite, total, reasoning: count(u.reasoning),
    providerCost: cost.totalFromProvider === true ? count(cost.total) : null,
    inconsistent, prompt, window, occupancyPct: ratio(prompt, window),
    overWindow: prompt !== null && window !== null ? prompt > window : null,
  };
}

export type Usage = ReturnType<typeof usageOf>;

export function usageTotals(rows: Usage[]) {
  const keys = ["input", "output", "cacheRead", "cacheWrite", "reasoning", "total", "providerCost"] as const;
  return Object.fromEntries(keys.map(k => {
    const source = k === "total" ? "usage.totalTokens" : `usage.${k}`;
    return [k, samples(rows.map(r => r[k]), k === "providerCost" ? "USD" : "tokens",
      k === "providerCost" ? "confirmed provider cost" : source)];
  }));
}

export function byModel(rows: Usage[]) {
  const groups = Map.groupBy(rows, r => `${r.kind}:${r.provider}:${r.model}`);
  return [...groups.values()].map(group => {
    const { kind, provider, model } = group[0];
    return { kind, provider, model, records: group.length, usage: usageTotals(group) };
  });
}
