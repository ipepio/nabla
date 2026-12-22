// Pure domain tests for workspace Tasks form validation, autorun review gate,
// live-chat entry rules and deleted-definition history handling.
import { describe, it } from "node:test";
import assert from "node:assert/strict";

import {
  canEnterLiveRun,
  cloneTaskDraft,
  defaultSchedule,
  defaultTaskDraft,
  formatEpochSeconds,
  formatRunDuration,
  isDefinitionDeleted,
  isRunActive,
  isSafeRelativePath,
  latestRunByTask,
  normalizeTaskDraft,
  requiresAutorunReview,
  shouldEnterOnStart,
  sortRunsNewestFirst,
  validateTaskDraft,
} from "../src/components/tasks/task-form.ts";
import type { TaskDefinition, TaskDraft, TaskRun } from "../src/contracts/types.ts";

function validDraft(overrides: Partial<TaskDraft> = {}): TaskDraft {
  return {
    ...defaultTaskDraft({ provider: "anthropic", model: "claude-sonnet-4", effort: "medium" }),
    name: "Weekly report",
    instructions: "Summarize project status into the report file.",
    ...overrides,
  };
}

function makeDefinition(id: string, draft: TaskDraft = validDraft()): TaskDefinition {
  return {
    id,
    workspaceId: 7,
    workspacePath: "/work/finance",
    revision: 1,
    draft,
    paused: false,
  };
}

function makeRun(overrides: Partial<TaskRun> = {}): TaskRun {
  return {
    id: "run-1",
    requestId: "req-1",
    task: makeDefinition("task-1"),
    sessionId: 101,
    status: "running",
    reason: null,
    startedAt: 1_700_000_000,
    endedAt: null,
    dueAt: null,
    ...overrides,
  };
}

describe("defaultTaskDraft & normalizeTaskDraft", () => {
  it("defaults to interactive manual mode with bounded timeout and inherited settings", () => {
    const draft = defaultTaskDraft({ provider: "openai", model: "gpt-5", effort: "high" });
    assert.equal(draft.mode, "interactive");
    assert.equal(draft.automatic, false);
    assert.equal(draft.schedule, null);
    assert.equal(draft.timeoutMinutes, 15);
    assert.equal(draft.waitTimeoutMinutes, 1440);
    assert.equal(draft.requiredFile, null);
    assert.equal(draft.provider, "openai");
    assert.equal(draft.model, "gpt-5");
    assert.equal(draft.effort, "high");
  });

  it("clones schedules independently and drops automatic when unscheduled", () => {
    const schedule = defaultSchedule(1_700_000_000_000, "UTC");
    const original = validDraft({ schedule, automatic: true, requiredFile: "  ", effort: " " });
    const copy = cloneTaskDraft(original);
    assert.notEqual(copy.schedule, original.schedule);

    const normalized = normalizeTaskDraft({ ...original, schedule: null });
    assert.equal(normalized.automatic, false);
    assert.equal(normalized.requiredFile, null);
    assert.equal(normalized.effort, null);
  });
});

describe("validateTaskDraft", () => {
  it("accepts a valid manual interactive draft and valid schedule", () => {
    assert.deepEqual(validateTaskDraft(validDraft()), []);
    const scheduled = validDraft({
      schedule: {
        kind: "interval",
        zone: "Europe/Madrid",
        start: "2026-12-22T09:00",
        every: 30,
        missed: "latest",
      },
      requiredFile: "reports/weekly.md",
      timeoutMinutes: 120,
    });
    assert.deepEqual(validateTaskDraft(scheduled), []);
  });

  it("enforces required fields and timeout 1..120 bounds", () => {
    const empty = defaultTaskDraft();
    const errors = validateTaskDraft({ ...empty, timeoutMinutes: 0 });
    assert.ok(errors.includes("name_required"));
    assert.ok(errors.includes("instructions_required"));
    assert.ok(errors.includes("model_required"));
    assert.ok(errors.includes("timeout_range"));

    assert.deepEqual(validateTaskDraft(validDraft({ timeoutMinutes: 1 })), []);
    assert.deepEqual(validateTaskDraft(validDraft({ waitTimeoutMinutes: 10080 })), []);
    for (const waitTimeoutMinutes of [0, 0.4, 10081]) {
      assert.ok(validateTaskDraft(validDraft({ waitTimeoutMinutes })).includes("wait_timeout_range"));
    }
    assert.deepEqual(validateTaskDraft(validDraft({ timeoutMinutes: 120 })), []);
    assert.ok(validateTaskDraft(validDraft({ timeoutMinutes: 121 })).includes("timeout_range"));
    assert.ok(validateTaskDraft(validDraft({ timeoutMinutes: 10.5 })).includes("timeout_range"));
  });

  it("rejects unsafe or non-relative requiredFile paths", () => {
    for (const bad of ["/etc/passwd", "../secret.txt", "a/../b.md", "./report.md", "a\\b.md", "C:\\x.txt"]) {
      assert.equal(isSafeRelativePath(bad), false, bad);
      assert.ok(validateTaskDraft(validDraft({ requiredFile: bad })).includes("required_file_invalid"));
    }
    assert.equal(isSafeRelativePath("reports/2026/weekly.md"), true);
    assert.equal(isSafeRelativePath("summary.json"), true);
  });

  it("validates schedule fields and prevents automatic without schedule", () => {
    const autoNoSched = validateTaskDraft(validDraft({ automatic: true, schedule: null }));
    assert.ok(autoNoSched.includes("automatic_requires_schedule"));

    const badSched = validateTaskDraft(
      validDraft({
        schedule: {
          kind: "interval",
          zone: "   ",
          start: "not-a-date",
          every: 0,
          missed: "skip",
        },
      }),
    );
    assert.ok(badSched.includes("schedule_start_invalid"));
    assert.ok(badSched.includes("schedule_zone_required"));
    assert.ok(badSched.includes("schedule_every_invalid"));
  });
});

describe("requiresAutorunReview", () => {
  const sched = {
    kind: "daily" as const,
    zone: "UTC",
    start: "2026-12-22T10:00",
    every: 60,
    missed: "latest" as const,
  };

  it("is false when automatic is off", () => {
    assert.equal(requiresAutorunReview(validDraft({ schedule: sched, automatic: false }), null), false);
  });

  it("manual tools require review, and a cloned MCP list cannot change the approved draft", () => {
    const task = validDraft({ access: { mode: "write", approval: "ask", mcpTools: [] } });
    assert.equal(requiresAutorunReview(task, null), true);
    const copy = cloneTaskDraft(task);
    assert.equal(requiresAutorunReview(copy, task), false);
    copy.access?.mcpTools.push("mcp__demo__list");
    assert.deepEqual(task.access?.mcpTools, []);
    assert.equal(requiresAutorunReview(copy, task), true);
    const modified = cloneTaskDraft(task);
    if (modified.access) modified.access.approval = "always";
    assert.equal(requiresAutorunReview(modified, task), true);
  });

  it("requires explicit review when creating or enabling an automatic task", () => {
    const autoDraft = validDraft({ schedule: sched, automatic: true, mode: "autonomous" });
    assert.equal(requiresAutorunReview(autoDraft, null), true);
    assert.equal(
      requiresAutorunReview(autoDraft, validDraft({ schedule: sched, automatic: false, mode: "autonomous" })),
      true,
    );
  });

  it("re-requires review when execution or schedule fields change, not when unchanged", () => {
    const prior = validDraft({ schedule: sched, automatic: true, mode: "autonomous" });
    assert.equal(requiresAutorunReview(cloneTaskDraft(prior), prior), false);
    // The host includes the name in the actual prompt; it is not presentation-only.
    assert.equal(requiresAutorunReview({ ...prior, name: "Renamed only" }, prior), true);
    const automation = { previous: false, inputFile: "notes.txt", memory: null, watchFile: null, afterTaskId: null };
    assert.equal(requiresAutorunReview({ ...prior, automation }, prior), true);
    const watched = { ...prior, schedule: null, automation: { ...automation, watchFile: "notes.txt" } };
    assert.equal(normalizeTaskDraft(watched).automatic, true);
    assert.deepEqual(validateTaskDraft(watched), []);
    assert.equal(requiresAutorunReview({ ...prior, instructions: "Different prompt" }, prior), true);
    assert.equal(requiresAutorunReview({ ...prior, timeoutMinutes: 45 }, prior), true);
    assert.equal(requiresAutorunReview({ ...prior, waitTimeoutMinutes: 30 }, prior), true);
    assert.equal(requiresAutorunReview({ ...prior, requiredFile: "out.md" }, prior), true);
    assert.equal(requiresAutorunReview({ ...prior, schedule: { ...sched, missed: "onStartup" } }, prior), true);
  });
});

describe("run entry, activity, history and formatting", () => {
  it("enters on start only for interactive runs with a sessionId, never autonomous", () => {
    const interactive = makeRun({ task: makeDefinition("t1", validDraft({ mode: "interactive" })), sessionId: 5 });
    const interactivePending = makeRun({ task: makeDefinition("t1", validDraft({ mode: "interactive" })), sessionId: null });
    const autonomous = makeRun({ task: makeDefinition("t2", validDraft({ mode: "autonomous" })), sessionId: 6 });
    const assisted = makeRun({ task: makeDefinition("t3", validDraft({ mode: "assisted" })), sessionId: 7 });

    assert.equal(shouldEnterOnStart(interactive), true);
    assert.equal(shouldEnterOnStart(interactivePending), false);
    assert.equal(shouldEnterOnStart(autonomous), false);
    assert.equal(canEnterLiveRun(autonomous), false);
    autonomous.status = "waitingForUser";
    assert.equal(canEnterLiveRun(autonomous), false);
    autonomous.task.draft.access = { mode: "write", approval: "ask", mcpTools: [] };
    assert.equal(canEnterLiveRun(autonomous), true);
    autonomous.status = "running";
    assert.equal(canEnterLiveRun(autonomous), false);
    assert.equal(shouldEnterOnStart(assisted), false);
  });

  it("allows entering live assisted waitingForUser runs but not closed runs", () => {
    const waiting = makeRun({
      task: makeDefinition("t3", validDraft({ mode: "assisted" })),
      status: "waitingForUser",
      sessionId: 9,
    });
    const closed = makeRun({ status: "completed", sessionId: 9, endedAt: 1_700_000_090 });

    assert.equal(isRunActive(waiting.status), true);
    assert.equal(canEnterLiveRun(waiting), true);
    assert.equal(isRunActive(closed.status), false);
    assert.equal(canEnterLiveRun(closed), false);
  });

  it("identifies deleted definitions and orders history newest-first", () => {
    const activeDef = makeDefinition("alive");
    const rOld = makeRun({ id: "r1", task: activeDef, startedAt: 100 });
    const rNew = makeRun({ id: "r2", task: activeDef, startedAt: 200 });
    const rDeleted = makeRun({ id: "r3", task: makeDefinition("gone"), startedAt: 150 });

    const sorted = sortRunsNewestFirst([rOld, rNew, rDeleted]);
    assert.deepEqual(sorted.map((r) => r.id), ["r2", "r3", "r1"]);
    assert.equal(latestRunByTask([rOld, rNew, rDeleted]).get("alive")?.id, "r2");
    assert.equal(isDefinitionDeleted(rDeleted, [activeDef]), true);
    assert.equal(isDefinitionDeleted(rNew, [activeDef]), false);
  });

  it("formats epoch seconds and durations cleanly", () => {
    assert.equal(formatRunDuration(100, 145), "45s");
    assert.equal(formatRunDuration(100, 225), "2m 05s");
    assert.equal(formatRunDuration(0, 3665), "1h 01m");
    assert.ok(formatEpochSeconds(1_700_000_000, "en", "UTC").includes("2023"));
    assert.ok(formatEpochSeconds(1_700_000_000, "en", "Invalid/Zone").includes("2023"));
  });
});
