import assert from "node:assert/strict";
import { describe, it } from "node:test";
import type { AgentEvent } from "../src/contracts/agent-events.ts";
import {
  isIntermediateTurnEnd,
  nextBusyForEvent,
} from "../src/lib/turn-lifecycle.ts";

describe("isIntermediateTurnEnd", () => {
  it("treats toolUse stop reasons as intermediate steps", () => {
    assert.equal(
      isIntermediateTurnEnd({ stopReason: "toolUse", toolResults: [] }),
      true,
    );
    assert.equal(
      isIntermediateTurnEnd({
        stopReason: "toolUse",
        toolResults: [{ toolCallId: "1" }],
      }),
      true,
    );
    assert.equal(
      isIntermediateTurnEnd({ stopReason: "tool_use", toolResults: [] }),
      true,
    );
    assert.equal(
      isIntermediateTurnEnd({ stopReason: "tool_calls", toolResults: [] }),
      true,
    );
  });

  it("treats toolResults without a terminal stopReason as intermediate", () => {
    assert.equal(
      isIntermediateTurnEnd({
        stopReason: undefined,
        toolResults: [{ toolCallId: "1" }],
      }),
      true,
    );
  });

  it("treats terminal stop reasons and empty turn_end as final", () => {
    assert.equal(
      isIntermediateTurnEnd({ stopReason: "stop", toolResults: [] }),
      false,
    );
    assert.equal(
      isIntermediateTurnEnd({
        stopReason: "aborted",
        toolResults: [{ toolCallId: "1" }],
      }),
      false,
    );
    assert.equal(
      isIntermediateTurnEnd({
        stopReason: "error",
        toolResults: [{ toolCallId: "1" }],
      }),
      false,
    );
    assert.equal(
      isIntermediateTurnEnd({ stopReason: "length", toolResults: [] }),
      false,
    );
    assert.equal(
      isIntermediateTurnEnd({ stopReason: undefined, toolResults: [] }),
      false,
    );
  });
});

describe("nextBusyForEvent", () => {
  it("keeps busy true continuously across a multi-step tool loop until final turn_end/agent_end", () => {
    const stream: AgentEvent[] = [
      { type: "agent_start" },
      { type: "turn_start" },
      {
        type: "message_update",
        message: {},
        assistantMessageEvent: { type: "thinking_delta", delta: "checking..." },
      },
      {
        type: "tool_execution_start",
        toolCallId: "c1",
        toolName: "bash",
        args: { command: "git status" },
      },
      {
        type: "tool_execution_update",
        toolCallId: "c1",
        toolName: "bash",
        args: { command: "git status" },
        partialResult: { content: [{ type: "text", text: "On branch main" }] },
      },
      {
        type: "tool_execution_end",
        toolCallId: "c1",
        toolName: "bash",
        result: { content: [{ type: "text", text: "On branch main" }] },
        isError: false,
      },
      // Intermediate turn_end after step 1 — must NOT drop busy to false!
      {
        type: "turn_end",
        message: { role: "assistant", stopReason: "toolUse" },
        toolResults: [{ toolCallId: "c1" }],
        stopReason: "toolUse",
      },
      // Next step begins after model pause
      { type: "turn_start" },
      {
        type: "message_update",
        message: {},
        assistantMessageEvent: { type: "text_delta", delta: "All clean." },
      },
      // Final step completes
      {
        type: "turn_end",
        message: { role: "assistant", stopReason: "stop" },
        toolResults: [],
        stopReason: "stop",
      },
      { type: "agent_end", messages: [] },
    ];

    let busy = false;
    const states: boolean[] = [];
    for (const ev of stream) {
      const next = nextBusyForEvent(ev);
      if (next !== null) busy = next;
      states.push(busy);
    }

    // Busy stays true through every single event up to and including the
    // intermediate turn_end and the second step's streaming, only dropping
    // on the final stop turn_end and agent_end.
    assert.deepEqual(states, [
      true, // agent_start
      true, // turn_start
      true, // message_update
      true, // tool_execution_start
      true, // tool_execution_update
      true, // tool_execution_end (unchanged: stays true)
      true, // turn_end(toolUse) — stays true!
      true, // turn_start (step 2)
      true, // message_update (step 2)
      false, // turn_end(stop)
      false, // agent_end
    ]);
  });

  it("raises busy on auto-retry and compaction and lowers on abort, exit, or crash", () => {
    assert.equal(
      nextBusyForEvent({
        type: "other",
        kind: "auto_retry_start",
        payload: {},
      }),
      true,
    );
    assert.equal(
      nextBusyForEvent({
        type: "other",
        kind: "auto_compaction_start",
        payload: {},
      }),
      true,
    );
    assert.equal(
      nextBusyForEvent({
        type: "turn_end",
        message: {},
        toolResults: [],
        stopReason: "aborted",
      }),
      false,
    );
    assert.equal(nextBusyForEvent({ type: "process_exit", code: 0 }), false);
    assert.equal(
      nextBusyForEvent({ type: "process_status", status: "crashed" }),
      false,
    );
    assert.equal(
      nextBusyForEvent({ type: "process_status", status: "ready" }),
      null,
    );
  });
});
