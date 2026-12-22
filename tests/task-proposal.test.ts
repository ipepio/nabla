// Tests for Phase 5 conversational Task proposals: EN/ES schedule parsing,
// ambiguity rejection, single-message selection and secret redaction.
import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { buildTaskProposal, extractSelectableMessages, parseSchedulePhrase, redactSecrets } from "../src/components/tasks/proposal.ts";
import type { TranscriptMessage } from "../src/contracts/types.ts";

// Tuesday 2026-12-22 16:34 Europe/Madrid (UTC+1)
const TUE_MADRID = Date.parse("2026-12-22T15:34:00Z");
const DEFAULTS = { provider: "anthropic", model: "claude-sonnet-4", effort: "medium" };

describe("EN/ES schedule parsing and ambiguity", () => {
  it("resolves English and Spanish weekly Monday schedules with zone and automatic off", () => {
    const en = buildTaskProposal({ request: "Do this every Monday at 09:00", selectedMessage: null, defaults: DEFAULTS, nowMs: TUE_MADRID, zone: "Europe/Madrid" });
    const es = buildTaskProposal({ request: "Haz esto todos los lunes a las 9", selectedMessage: null, defaults: DEFAULTS, nowMs: TUE_MADRID, zone: "Europe/Madrid" });
    const expected = { kind: "weekly", zone: "Europe/Madrid", start: "2026-12-28T09:00", every: 60, missed: "latest" };
    assert.equal(en.canReview, true);
    assert.equal(en.draft.automatic, false);
    assert.equal(en.draft.provider, "anthropic");
    assert.deepEqual(en.draft.schedule, expected);
    assert.deepEqual(es.draft.schedule, expected);
    assert.equal(es.draft.automatic, false);
  });

  it("supports once, daily, weekdays and same-day times in EN/ES", () => {
    const wd = parseSchedulePhrase("Check PRs de lunes a viernes a las 8:30", TUE_MADRID, "Europe/Madrid");
    assert.equal(wd.schedule?.kind, "weekdays");
    assert.equal(wd.schedule?.start, "2026-12-23T08:30");

    const daily = parseSchedulePhrase("Summarize inbox daily at 18:00", TUE_MADRID, "Europe/Madrid");
    assert.equal(daily.schedule?.kind, "daily");
    assert.equal(daily.schedule?.start, "2026-12-22T18:00");

    const once = parseSchedulePhrase("Revisar despliegue mañana a las 9 de la mañana", TUE_MADRID, "Europe/Madrid");
    assert.equal(once.schedule?.kind, "once");
    assert.equal(once.schedule?.start, "2026-12-23T09:00");
  });

  it("refuses to invent ambiguous schedules and blocks review", () => {
    for (const [text, expected] of [
      ["Every Monday morning", "missing_time"],
      ["Todos los lunes por la mañana", "missing_time"],
      ["Every week at 09:00", "missing_weekday"],
      ["Check logs at 09:00", "missing_cadence"],
      ["Run every Monday and Wednesday at 09:00", "unsupported_multi_day"],
      ["Run today at 08:00", "past_occurrence"],
      ["Haz esto luego", "vague_schedule"],
    ] as const) {
      const res = buildTaskProposal({ request: text, selectedMessage: null, nowMs: TUE_MADRID, zone: "Europe/Madrid" });
      assert.equal(res.draft.schedule, null, text);
      assert.equal(res.ambiguous, true, text);
      assert.equal(res.canReview, false, text);
      assert.ok(res.warnings.includes(expected), `${text}: ${res.warnings}`);
    }
  });
});

describe("single-message selection and secret redaction", () => {
  it("excludes tool, thinking, system and approval turns and uses one selected message", () => {
    const history: TranscriptMessage[] = [
      { role: "tool", text: "stdout: secret dump", at: null },
      { role: "user", text: "Approved", at: null },
      { role: "user", text: "Allow once", at: null },
      { role: "assistant", text: "<thinking>internal</thinking>\n[system] hidden\nAudit open issues.", at: null },
      { role: "user", text: "Check release notes with api_key=sk-proj-abc1234567890xyz", at: null },
    ];
    const items = extractSelectableMessages(history);
    assert.equal(items.length, 2);
    assert.equal(items[0].text, "Check release notes with api_key=[REDACTED]");
    assert.equal(items[0].redacted, true);
    assert.equal(items[1].text, "Audit open issues.");

    const proposed = buildTaskProposal({ request: "Do this every Monday at 09:00", selectedMessage: items[1], nowMs: TUE_MADRID, zone: "Europe/Madrid" });
    assert.equal(proposed.draft.instructions, "Audit open issues.");
    assert.equal(proposed.draft.automatic, false);
  });

  it("redacts bearer tokens, URL credentials and PEM private keys", () => {
    const sample = "Bearer eyJhbGciOiJIUzI1NiJ9.payload12345.sig12345678 https://u:pass123@host/api\n-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----";
    const res = redactSecrets(sample);
    assert.equal(res.redacted, true);
    assert.ok(!res.text.includes("eyJhbGciOi") && !res.text.includes("pass123") && !res.text.includes("BEGIN PRIVATE KEY"));
  });
});
