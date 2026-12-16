import assert from "node:assert/strict";
import { test } from "node:test";
import { analyzeEntries } from "../scripts/context-baseline/analyze.ts";
import { parseJsonlText, type RawEntry, type Row } from "../scripts/context-baseline/parse.ts";
import { buildReport, compare } from "../scripts/context-baseline/report.ts";
import { samples } from "../scripts/context-baseline/metrics.ts";

const base = Date.UTC(2026, 0, 1);
const time = (ms: number) => new Date(base + ms).toISOString();
function message(ms: number, role: string, attrs: Row = {}): RawEntry {
  return { type: "message", timestamp: time(ms), message: { role, ...attrs } };
}
const user = (ms = 0) => message(ms, "user");
const assistant = (ms: number, attrs: Row = {}) => message(ms, "assistant", { stopReason: "stop", ...attrs });
const call = (id: string, name: string, args: Row = {}) => ({ type: "toolCall", id, name, arguments: args });
const requests = (ms: number, ...content: Row[]) => assistant(ms, { stopReason: "toolUse", content });
const result = (ms: number, id: string, name: string, props: Row = {}) => message(ms, "toolResult", {
  toolCallId: id, toolName: name, isError: false, ...props,
});
const compact = (ms: number, summary: string): RawEntry => ({ type: "compaction", timestamp: time(ms), summary });
const session = (...entries: RawEntry[]) => analyzeEntries(entries, { source: "PRIVATE" });
const usage = { input: 5, cacheRead: 6, cacheWrite: 1, output: 9, totalTokens: 21, reasoning: 2 };

test("closed segments exclude idle time; missing generation timestamps do not become zero", () => {
  const s = session(user(), assistant(100), user(90000), assistant(90300, { timestamp: base + 90010 }));
  const { metrics: m } = buildReport([s]);
  assert.equal(m.elapsedMs.value, 400);
  assert.equal(m.medianMs.value, 200);
  assert.equal(m.p95Ms.value, null);
  assert.equal(m.generationMs.observed, 1);
  assert.equal(m.generationMs.value, 290);
  assert.equal(m.unattributedMs.value, 110);
  assert.equal(m.compactions.value, 0);
  assert.equal(m.compactionPct.value, 0);
  assert.equal(m.summaryMedian.value, null);
  assert.equal(samples(Array.from({ length: 20 }, (_, i) => i + 1), "ms", "test", "p95").value, 19);
});

test("overlapping tools are unioned, delegation nested, generation clipped and time conserved", () => {
  const s = session(user(), requests(100, call("a", "bash"), call("b", "run_agents")),
    result(600, "b", "run_agents", { durationMs: 400, content: [{ type: "text", text: "é" }] }),
    result(700, "a", "bash", { durationMs: 400 }), compact(800, "s"), assistant(1000, { timestamp: base + 500 }));
  const { metrics: m } = buildReport([s]);
  assert.equal(m.elapsedMs.value, 1000);
  assert.equal(m.toolMs.value, 500);
  assert.equal(m.delegationMs.value, 400);
  assert.equal(m.delegations.value, 1);
  assert.equal(m.delegationBytes.value, 2);
  assert.equal(m.generationMs.value, 200);
  assert.equal(m.unattributedMs.value, 200);
  assert.equal(m.compactionPct.value, 10);
  assert.equal(m.childTokens.value, null);
});

test("identical read, new range, edit, retry and repeated error are different signals", () => {
  const read = (offset: number) => call("same", "read", { path: "PRIVATE", offset });
  const s = session(user(), requests(1, read(1)), result(2, "same", "read", { isError: true }),
    requests(3, call("same", "read", { offset: 1, path: "PRIVATE" })), result(4, "same", "read", { isError: true }),
    requests(5, read(2), call("edit", "edit", { path: "PRIVATE" })), result(6, "same", "read"),
    requests(7, read(2)), result(8, "same", "read"), assistant(9));
  assert.deepEqual(s.segments[0].quality, {
    identicalCalls: 2, readsWithPath: 4, uniqueReadPaths: 1, repeatedPaths: 3,
    sameReadWithoutObservedEdit: 1, retriesAfterError: 1, repeatedFailures: 1,
  });
  assert.equal(s.tools.calls, 5);
  assert.equal(s.tools.paired, 4);
  assert.equal(s.segments[0].timing?.toolMs, null);
  assert.equal(JSON.stringify(s).includes("PRIVATE"), false);
});

test("summary growth follows continuity; post prompt is a proxy, not the exact post count", () => {
  const s = session(user(), compact(2, "ab"), assistant(3, { usage }), user(10),
    { ...compact(13, "abc🌱"), fromHook: true, usage, tokensBefore: 99 }, assistant(15, { usage }));
  const second = s.compactions.items[1];
  assert.equal(second.deltaChars.value, 2);
  assert.equal(second.tokensAfter.value, null);
  assert.equal(second.nextPrompt.value, 12);
  assert.equal(second.nextPrompt.status, "estimated");
  assert.equal(second.reason, null);
  assert.equal(second.fallback, null);
  assert.equal(second.usage.model, null);
  const report = buildReport([s]);
  assert.equal(report.chat.total.value, 42);
  assert.equal(report.compaction.total.value, 21);
  assert.equal(report.metrics.peakPrompt.value, 12);
  assert.equal(report.metrics.compactionMs.value, 5);
});

test("provider changes, explicit window, unconfirmed price, error and cancellation", () => {
  const s = session(user(), assistant(1, { provider: "PRIVATE", model: "m", contextWindow: 10,
    usage: { ...usage, cost: { total: 0.4, totalFromProvider: true } } }),
    user(2), assistant(3, { provider: "other", model: "m", usage: { ...usage, cost: { total: 7, totalFromProvider: false } } }),
    user(4), assistant(5, { stopReason: "error" }), user(6), assistant(7, { stopReason: "aborted" }));
  const report = buildReport([s]);
  assert.equal(report.byModel.length, 3);
  assert.equal(report.metrics.peakOccupancy.value, 120);
  assert.equal(report.coverage.chatOverWindow, 1);
  assert.equal(report.chat.providerCost.value, 0.4);
  assert.equal(report.chat.providerCost.observed, 1);
  assert.equal(report.chat.input.observed, 2);
  assert.equal(report.metrics.failed.value, 1);
  assert.equal(report.metrics.aborted.value, 1);
  assert.equal(JSON.stringify(report).includes("PRIVATE"), false);
});

test("missing parents, invalid lines, truncation and resumed work do not bridge timing", () => {
  const head = [{ ...user(), id: "u", parentId: null }, { ...compact(1, "abc"), id: "c", parentId: "u" },
    { ...compact(9, "abcd"), id: "d", parentId: "u" }, assistant(10), user(11)];
  const text = head.map(e => JSON.stringify(e)).join("\n") + '\n[]\n{"type":"message","message":{}}\n{"PRIVATE"';
  const parsed = parseJsonlText(text);
  const s = session(...parsed.entries);
  assert.equal(parsed.malformed, 3);
  assert.equal(s.malformed, 3);
  assert.equal(s.compactions.count, 2);
  assert.equal(s.compactions.items[1].deltaChars.value, null);
  assert.equal(s.segments[0].state, "interrupted");
  assert.equal(buildReport([s]).metrics.elapsedMs.value, null);
  assert.equal(session(user(), assistant(2), user(10)).segments.at(-1)?.state, "open");
  assert.equal(session(user(5), assistant(1)).segments[0].timing, null);
});

test("aggregate uses individual samples, excludes ACP and distinguishes unknown from zero in comparisons", () => {
  const acp = session(user(), assistant(1, { api: "acp", usage }));
  const mixed = session(user(), assistant(1, { provider: "acp:PRIVATE", usage }), user(2), assistant(42));
  const a = buildReport([acp, session(user(), assistant(10), user(20), assistant(40))]);
  const b = buildReport([mixed, session(user(), assistant(10), user(20), assistant(40))]);
  assert.equal(a.coverage.acpOnly, 1);
  assert.equal(b.metrics.userSegments.value, 3);
  assert.equal(b.metrics.medianMs.value, 20);
  assert.equal(b.chat.total.value, null);
  const changes = compare(a, b).changes;
  assert.equal(changes.find(c => c.name === "userSegments")?.percent, 50);
  assert.equal(changes.find(c => c.name === "compactions")?.percent, null);
  assert.equal(changes.find(c => c.name === "input")?.delta, null);
  assert.throws(() => compare(a, { ...b, version: "other" }));
});
