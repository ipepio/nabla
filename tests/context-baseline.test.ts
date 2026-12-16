import assert from "node:assert/strict";
import { test } from "node:test";
import { analyzeEntries } from "../scripts/context-baseline/analyze.ts";
import { parseJsonlText } from "../scripts/context-baseline/parse.ts";

// Synthetic session: user -> assistant tool call -> tool result -> compaction.
// Every content field is a sentinel so the redaction assertions are meaningful.
const SESSION = [
  '{"type":"session","id":"fixture","version":3,"timestamp":"2026-01-01T00:00:00Z"}',
  '{"type":"message","id":"u","parentId":null,"timestamp":"2026-01-01T00:00:01Z","message":{"role":"user","content":[{"type":"text","text":"PRIVATE"}]}}',
  '{"type":"message","id":"a","parentId":"u","timestamp":"2026-01-01T00:00:03Z","message":{"role":"assistant","provider":"demo","model":"m","stopReason":"toolUse","content":[{"type":"toolCall","id":"c","name":"read","arguments":{"path":"PRIVATE"}}]}}',
  '{"type":"message","id":"r","parentId":"a","timestamp":"2026-01-01T00:00:04Z","message":{"role":"toolResult","toolCallId":"c","toolName":"read","durationMs":300,"isError":false,"content":[{"type":"text","text":"PRIVATE"}]}}',
  '{"type":"compaction","id":"s","parentId":"r","timestamp":"2026-01-01T00:00:09Z","tokensBefore":1000,"firstKeptEntryId":"a","summary":"abc"}',
].join("\n");

const SECRET = "PRIVATE";

function stripRaw(report: unknown): string {
  // Nothing in the public report may contain raw session text.
  return JSON.stringify(report);
}

test("synthetic session: one read, one compaction, duration, summary length, redacted", () => {
  const parsed = parseJsonlText(SESSION);
  assert.equal(parsed.malformed, 0);
  assert.equal(parsed.entries.length, 5);

  const report = analyzeEntries(parsed.entries, { source: "PRIVATE.jsonl" });
  const toolStats = report.tools.tools.find((t) => t.name === "read");
  assert.ok(toolStats, "read tool is counted");
  assert.equal(toolStats.calls, 1);
  assert.equal(toolStats.results, 1);
  assert.equal(toolStats.measuredDurationMs.status, "measured");
  assert.equal(toolStats.measuredDurationMs.value, 300);

  assert.equal(report.compactions.count, 1);
  const compaction = report.compactions.items[0];
  assert.equal(compaction.summaryChars.value, 3, "summary length is reported, not the text");
  assert.equal(compaction.tokensBefore.value, 1000);
  assert.equal(compaction.gapMs.status, "estimated");
  assert.equal(compaction.gapMs.value, 5000);
  assert.equal(compaction.durationMs.value, null);
  assert.equal(report.segments[0].state, "open");

  // Nothing raw escapes into the report.
  const serialized = stripRaw(report);
  assert.equal(serialized.includes(SECRET), false, "no raw session text in report");
});
