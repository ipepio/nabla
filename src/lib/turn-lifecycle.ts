/**
 * Pure turn/agent lifecycle predicates shared by `session-store.ts` and tests.
 *
 * Kept dependency-free so Node tests exercise every transition without Vue or
 * Tauri.
 */
import type { AgentEvent } from "@/contracts/agent-events";

/**
 * Returns `true` when a `turn_end` event only closes an intermediate tool step
 * and the agent loop is about to invoke the model for the next step.
 *
 * In Pi's RPC stream, a multi-step agent run emits:
 *   agent_start -> turn_start -> ... -> turn_end(stopReason: "toolUse", toolResults: [...])
 *               -> turn_start -> ... -> turn_end(stopReason: "stop") -> agent_end
 *
 * Lowering `busy` or draining the prompt queue on an intermediate `turn_end`
 * makes the composer appear idle and causes the Stop button and live activity
 * indicator to flicker off between steps while waiting for the model.
 */
export function isIntermediateTurnEnd(
  event: Pick<
    Extract<AgentEvent, { type: "turn_end" }>,
    "stopReason" | "toolResults"
  >,
): boolean {
  const reason = event.stopReason;
  if (
    reason === "toolUse" ||
    reason === "tool_use" ||
    reason === "tool_calls"
  ) {
    return true;
  }
  if (
    Array.isArray(event.toolResults) &&
    event.toolResults.length > 0 &&
    reason !== "stop" &&
    reason !== "aborted" &&
    reason !== "error" &&
    reason !== "length"
  ) {
    return true;
  }
  return false;
}

/**
 * Computes the `busy` flag transition implied by one incoming `AgentEvent`.
 * Returns `true`/`false` when the event sets `busy`, or `null` when it leaves
 * `busy` unchanged.
 */
export function nextBusyForEvent(event: AgentEvent): boolean | null {
  switch (event.type) {
    case "agent_start":
    case "turn_start":
    case "message_update":
    case "tool_execution_start":
    case "tool_execution_update":
      return true;
    case "other":
      if (
        event.kind === "auto_retry_start" ||
        event.kind === "auto_compaction_start"
      ) {
        return true;
      }
      return null;
    case "turn_end":
      return isIntermediateTurnEnd(event) ? true : false;
    case "agent_end":
    case "process_exit":
      return false;
    case "process_status":
      if (event.status === "stopped" || event.status === "crashed") {
        return false;
      }
      return null;
    default:
      return null;
  }
}
