import type { AgentEvent } from "../../contracts/agent-events";
import { extractToolInputSummary, extractToolOutputText, isShellTool, mergeToolName } from "../tool-details";
import { indexedTool } from "../tool-index";
import { type ToolEntry, type SubagentCall, type SessionBuffer } from "./types";
import { ensureLiveMessageId } from "./messages";

function findTool(buffer: SessionBuffer, toolCallId: string) {
  return indexedTool(buffer.tools, toolCallId);
}

/**
 * The one tool of the subagent extension that spawns a child (`run_agent`, H2 of
 * `odd/tasks/subagent-helpers.md`). The other three — status, cancel, steer — are
 * control calls on children that already exist, so they stay compact chips.
 */
const SUBAGENT_RUN_TOOL = "run_agent";

/** One string field of a wire payload this build only partly models. */
function stringField(source: unknown, key: string): string | null {
  if (source === null || typeof source !== "object") return null;
  const value = (source as Record<string, unknown>)[key];
  return typeof value === "string" && value !== "" ? value : null;
}

/**
 * H4: the child a `run_agent` call names, read from the call's own arguments.
 * Every other tool answers `null`, and so does a call whose arguments this build
 * does not recognize — a card without an agent name is then the honest chip.
 */
function subagentCallOf(toolName: string, args: unknown): SubagentCall | null {
  if (toolName !== SUBAGENT_RUN_TOOL) return null;
  const agent = stringField(args, "agent");
  const name = stringField(args, "name");
  if (agent === null && name === null) return null;
  return { agent, name, sessionPath: null, outcome: null };
}

/**
 * H4: what `run_agent` answered — the child's session file and the extension's own
 * status word — read from the tool result's `details`. `null` for every other tool
 * and for a result that carried none.
 */
function subagentOutcomeOf(
  toolName: string,
  result: unknown,
): { sessionPath: string | null; outcome: string | null } | null {
  if (toolName !== SUBAGENT_RUN_TOOL) return null;
  const details =
    result !== null && typeof result === "object"
      ? (result as Record<string, unknown>).details
      : null;
  const sessionPath = stringField(details, "sessionPath");
  const outcome = stringField(details, "status");
  if (sessionPath === null && outcome === null) return null;
  return { sessionPath, outcome };
}

/**
 * H4: folds one half of a `run_agent` link into what the chip already carries, so
 * a call that started before its result arrived is completed rather than replaced.
 */
function mergeSubagentCall(
  existing: SubagentCall | undefined,
  patch: { sessionPath: string | null; outcome: string | null } | null,
): SubagentCall | undefined {
  if (patch === null) return existing;
  const base: SubagentCall = existing ?? {
    agent: null,
    name: null,
    sessionPath: null,
    outcome: null,
  };
  return {
    ...base,
    sessionPath: patch.sessionPath ?? base.sessionPath,
    outcome: patch.outcome ?? base.outcome,
  };
}

/**
 * Appends one tool chip: the only writer of `buffer.tools`.
 *
 * A chip carries two attributions, and both are stamped here so neither can
 * drift (S5): the *step* it ran in (`ensureLiveMessageId`, the id the step's
 * message flushes into) and the *human turn* it was made for (`buffer.turnId`,
 * minted by `pushUserTurn`). A tool that starts before its step streamed any
 * text mints the step id here and the message reuses it (`flushStreaming`), so a
 * chip is never unattributed.
 */
interface ToolDetailsPatch {
  input?: string | null;
  output?: string | null;
  isShell?: boolean;
}

function pushTool(
  sessionId: string,
  buffer: SessionBuffer,
  toolCallId: string,
  toolName: string,
  state: ToolEntry["state"],
  subagent: SubagentCall | null = null,
  details: ToolDetailsPatch = {},
): void {
  const stepId = ensureLiveMessageId(sessionId, buffer);
  const resolvedName = mergeToolName("", toolName);
  buffer.tools.push({
    toolCallId,
    toolName: resolvedName,
    state,
    // Falls back to the step when no human turn opened the exchange: the panel
    // then keeps the chip in the turn it is rendered under instead of dropping it.
    turnId: buffer.turnId ?? stepId,
    stepId,
    // H4: only a delegation carries this, and only once its arguments are read.
    ...(subagent === null ? {} : { subagent }),
    ...(details.input !== undefined ? { input: details.input } : {}),
    ...(details.output !== undefined ? { output: details.output } : {}),
    ...(details.isShell !== undefined ? { isShell: details.isShell } : {}),
  });
}

export function applyToolEvent(
  sessionId: string,
  buffer: SessionBuffer,
  event: Extract<AgentEvent, { type: "tool_execution_start" | "tool_execution_update" | "tool_execution_end" }>,
): void {
  switch (event.type) {
    case "tool_execution_start": {
      const existing = findTool(buffer, event.toolCallId);
      const input = extractToolInputSummary(event.toolName, event.args);
      const shell = isShellTool(event.toolName, event.args);
      if (existing === undefined) {
        pushTool(
          sessionId,
          buffer,
          event.toolCallId,
          event.toolName,
          "running",
          subagentCallOf(event.toolName, event.args),
          { input, isShell: shell },
        );
      } else {
        existing.toolName = mergeToolName(existing.toolName, event.toolName);
        existing.state = "running";
        if (input !== null) existing.input = input;
        if (shell) existing.isShell = true;
      }
      return;
    }
    case "tool_execution_update": {
      const entry = findTool(buffer, event.toolCallId);
      const input = extractToolInputSummary(event.toolName, event.args);
      const output = extractToolOutputText(event.partialResult);
      const shell = isShellTool(event.toolName, event.args);
      if (entry === undefined) {
        pushTool(
          sessionId,
          buffer,
          event.toolCallId,
          event.toolName,
          "running",
          subagentCallOf(event.toolName, event.args),
          { input, output, isShell: shell },
        );
      } else {
        entry.toolName = mergeToolName(entry.toolName, event.toolName);
        entry.state = "running";
        if (input !== null && !entry.input) entry.input = input;
        if (output !== null) entry.output = output;
        if (shell) entry.isShell = true;
      }
      return;
    }
    case "tool_execution_end": {
      const entry = findTool(buffer, event.toolCallId);
      const outcome = subagentOutcomeOf(event.toolName, event.result);
      const output = extractToolOutputText(event.result);
      if (entry === undefined) {
        // A call this store never saw start (a bridge attached mid-turn): the
        // result still carries the child's file, so the card links where it can.
        pushTool(
          sessionId,
          buffer,
          event.toolCallId,
          event.toolName,
          event.isError ? "error" : "done",
          mergeSubagentCall(undefined, outcome) ?? null,
          { output, isShell: isShellTool(event.toolName) },
        );
      } else {
        entry.toolName = mergeToolName(entry.toolName, event.toolName);
        entry.state = event.isError ? "error" : "done";
        if (output !== null) entry.output = output;
        const linked = mergeSubagentCall(entry.subagent, outcome);
        if (linked !== undefined) entry.subagent = linked;
      }
      return;
    }
  }
}
