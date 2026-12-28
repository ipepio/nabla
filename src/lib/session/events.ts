import type { AgentEvent, RuntimeStatus } from "../../contracts/agent-events";
import { sessionRefresh } from "../session-refresh";
import { isIntermediateTurnEnd, nextBusyForEvent } from "../turn-lifecycle";
import { type SessionBuffer } from "./types";
import { liveIds, compactInactiveImages, isLive, writeRuntimeStatus, ensureBuffer } from "./state";
import { snapshotPreview } from "./history";
import { ensureLiveMessageId, timingOf, attachTurnMetrics, flushStreaming, recordInterruption } from "./messages";
import { drainQueue, turnState } from "./queue";
import { normalizeQuestion, clearQuestions, resolveQuestion, retiredApproval } from "./questions";
import { applyToolEvent } from "./tools";

/**
 * Closes the turn that just ended: the streaming tail becomes a message, the
 * preview is snapshotted, the drawer is told there was activity and the next
 * queued prompt may go out. `turn_end` and `agent_end` both close a turn, so
 * both come through here; only `turn_end` carries the reason the turn ended.
 */
function finishTurn(sessionId: string, buffer: SessionBuffer): void {
  // Belt to the `done` slice above: a stream that ends without one still lands
  // in the transcript instead of vanishing.
  flushStreaming(sessionId, buffer);
  // The finished turn is exactly what an open will paint next time, so the
  // snapshot is taken here and nowhere else: after the flush, the buffer is the
  // whole conversation including this turn's reasoning. `agent_end` closes the
  // same turn right after `turn_end`, and the snapshot is per tail, so the second
  // close costs nothing (`savePreviewOnce`).
  snapshotPreview(sessionId, buffer);
  // A finished turn is activity the drawer must see, so the row moves up now
  // instead of on the next poll tick. Only its own workspace is noted: the other
  // open lists cannot have changed (S2 of `drawer-responsiveness-oauth.md`).
  sessionRefresh.note(buffer.workspaceId);
  // S3: a finished turn releases the next queued prompt, so nothing ever talks
  // to pi while it is working. Flushing first keeps the conversation in order:
  // the answer lands above the next question. This is one of the two drains; the
  // other is the process becoming live (see `drainQueue`).
  drainQueue(sessionId, buffer);
  compactInactiveImages(sessionId);
}

/** Applies one forwarded pi event to the buffer of the session it belongs to. */
export function applyEvent(sessionId: string, event: AgentEvent): void {
  if (event.type === 'local_approval_expired') {
    resolveQuestion(sessionId, event.id, { cancelled: true });
    return;
  }
  const buffer = ensureBuffer(sessionId);
  if (event.type === "compaction_status") {
    buffer.compactionStatus = event.status;
    return;
  }
  // Native ACP prompt suggestions arrive after a turn ends (never a turn
  // boundary). Drop non-empty late arrivals if a new turn is already running
  // so a previous turn's prediction never leaks onto newer work.
  if (event.type === "prompt_suggestion") {
    const next = event.suggestion?.trim() || null;
    if (next === null) {
      buffer.promptSuggestion = null;
    } else if (!buffer.busy && !turnState(buffer).awaitingRunStart) {
      buffer.promptSuggestion = next;
    }
    return;
  }
  // Compaction is a phase, not a turn boundary. In particular it can occur
  // before agent_start, so it must not consume the pending run's start guard.
  if (event.type === "other") {
    if (event.kind === "compaction_start" || event.kind === "auto_compaction_start") {
      buffer.compactionStatus = undefined;
      buffer.compacting = true;
      return;
    }
    if (event.kind === "compaction_end" || event.kind === "auto_compaction_end") {
      const wasCompacting = buffer.compacting;
      buffer.compacting = false;
      if (wasCompacting && !buffer.busy) drainQueue(sessionId, buffer);
      return;
    }
  }
  // A trailing `agent_end` from the previous run can arrive after a queued
  // prompt was already handed to pi (or after a quick follow-up send). It is
  // ignored only when a terminal `turn_end` is still waiting for its own
  // `agent_end`; the legitimate final `agent_end` of the new run still closes
  // it. The first event of the new run clears the latch; stops and exits clear
  // it too.
  if (
    event.type !== "agent_end" &&
    event.type !== "process_status" &&
    event.type !== "process_exit"
  ) {
    turnState(buffer).awaitingRunStart = false;
  }
  const staleAgentEnd =
    event.type === "agent_end" &&
    turnState(buffer).awaitingRunStart &&
    turnState(buffer).agentEndDue;
  // Busy is "the agent is working for this session", not "a process exists":
  // agent/turn starts, streaming and tool activity raise it; only a terminal
  // `turn_end`, `agent_end`, `process_exit`, or a stopped/crashed process
  // lowers it. Intermediate `turn_end` frames (`stopReason: "toolUse"`) keep
  // `busy` raised so the Stop button and live activity stay steady between steps.
  const nextBusy = nextBusyForEvent(event);
  if (nextBusy !== null && !(staleAgentEnd && nextBusy === false)) {
    buffer.busy = nextBusy;
  }
  switch (event.type) {
    case "agent_start":
    case "turn_start": {
      buffer.compacting = false;
      buffer.promptSuggestion = null;
      const timing = timingOf(sessionId);
      timing.startedAt = Date.now();
      timing.firstTokenAt = null;
      timing.lastAssistantId = null;
      return;
    }
    case "message_update": {
      const slice = event.assistantMessageEvent;
      const delta = slice.delta;
      if (delta !== undefined && delta !== "") {
        const timing = timingOf(sessionId);
        const now = Date.now();
        if (timing.startedAt === null) timing.startedAt = now;
        if (timing.firstTokenAt === null) timing.firstTokenAt = now;
        // Both kinds of delta grow the same turn; the kind only decides whether
        // the text is the answer or the reasoning kept behind its own block.
        if (slice.type === "text_delta" || slice.type === "thinking_delta") {
          ensureLiveMessageId(sessionId, buffer);
          if (slice.type === "thinking_delta") buffer.streamingReasoning += delta;
          else buffer.streamingText += delta;
        }
      } else if (slice.type === "done" || slice.type === "error") {
        // The turn is complete on pi's side; the growing tail becomes a message.
        flushStreaming(sessionId, buffer);
      }
      return;
    }
    case "tool_execution_start":
    case "tool_execution_update":
    case "tool_execution_end":
      return applyToolEvent(sessionId, buffer, event);
    case "turn_end":
    case "agent_end":
    case "process_status":
    case "process_exit":
      return applyTerminalEvent(sessionId, buffer, event, staleAgentEnd);
    case "extension_ui_request": {
      // One card per request id: pi allows concurrent dialogs, so the list is a
      // stack, but a duplicated frame (a stale hot-reload listener) must never
      // ask the same question twice.
      if (retiredApproval(event.id) || buffer.questions.some((question) => question.id === event.id)) return;
      buffer.questions.push(normalizeQuestion(event));
      return;
    }
    case "thinking_level_changed": {
      // S2 of `composer-inputs.md`: pi's confirmation, not the UI's wish — it
      // clamps a requested level to what the model accepts, and it also changes
      // the level on its own (a model switch, a cycle).
      buffer.thinkingLevel = event.level;
      return;
    }
    default:
      // A fresh turn no longer discards the previous one's chips: each entry
      // carries its `turnId` (the human turn) and its `stepId` (the assistant
      // message), so the panel folds a finished turn's work into one collapsed
      // row with that turn instead of losing it. Only the step in progress keeps
      // its chips expanded, which is where they are informative.
      return;
  }
}

/**
 * Confirms a lifecycle transition the user asked for (an explicit stop) with the
 * runtime's own answer instead of assuming the transition landed. A process that
 * is stopped or crashed is not working, so the busy flag follows it: an explicit
 * stop must clear the spinner even when no turn ever ends.
 */
export function recordSessionStatus(
  sessionId: string,
  status: RuntimeStatus,
  error: string | null,
): void {
  const buffer = ensureBuffer(sessionId);
  writeRuntimeStatus(sessionId, buffer, status, error);
  buffer.compacting = false;
  if (status === "stopped" || status === "crashed") {
    // A session that is stopped or crashed is not working, and every pending
    // question became unanswerable with the process that asked it (S3): pi stays
    // blocked on an answer that can never arrive, so each one settles as
    // cancelled instead of disappearing.
    buffer.busy = false;
    buffer.promptSuggestion = null;
    turnState(buffer).awaitingRunStart = false;
    turnState(buffer).agentEndDue = false;
    clearQuestions(sessionId, buffer);
  } else if (buffer.busy) {
    // S2 of `turn-continuity.md`: the stop settled and the session survived (a
    // stop is a pause, not a kill), so no `process_status` transition will lower
    // the spinner. This function only runs for a transition the human asked for,
    // so the reason is not in doubt — it was stopped by hand — and the turn that
    // ends here is still a turn: it says "you stopped this turn" and offers to
    // continue it, even when pi closed the run without a `turn_end` of its own
    // (a retry or a compaction ends the run before any turn).
    buffer.busy = false;
    flushStreaming(sessionId, buffer);
    recordInterruption(buffer, "aborted", undefined);
    // The open questions die with the turn that asked them: pi aborted the tool
    // call that was waiting, so an answer can no longer reach it. Settling them
    // as cancelled is the same rule the stopped-process path follows, and it is
    // what gives the composer back instead of leaving a card nobody can close.
    clearQuestions(sessionId, buffer);
  }
}

function applyTerminalEvent(
  sessionId: string,
  buffer: SessionBuffer,
  event: Extract<AgentEvent, { type: "turn_end" | "agent_end" | "process_status" | "process_exit" }>,
  staleAgentEnd: boolean,
): void {
  switch (event.type) {
    case "turn_end":
      if (isIntermediateTurnEnd(event)) {
        // An intermediate tool step finished and the agent loop is about to
        // invoke the model for the next step. Commit any unflushed text for
        // this step without lowering `busy` or draining the prompt queue.
        flushStreaming(sessionId, buffer);
        attachTurnMetrics(sessionId, buffer, event.message);
        return;
      }
      // S3 of `turn-continuity.md`: the turn that just ended may have been cut,
      // and pi sends the reason with it. Recorded as the turn closes, so the
      // notice and its button are part of that turn from the start.
      recordInterruption(buffer, event.stopReason, event.errorMessage);
      flushStreaming(sessionId, buffer);
      attachTurnMetrics(sessionId, buffer, event.message);
      // pi sends `agent_end` right after this frame; remember it so a new send
      // that lands in between is not mistaken for that trailing frame.
      turnState(buffer).agentEndDue = true;
      finishTurn(sessionId, buffer);
      return;
    case "agent_end":
      turnState(buffer).agentEndDue = false;
      if (staleAgentEnd) return;
      turnState(buffer).awaitingRunStart = false;
      flushStreaming(sessionId, buffer);
      attachTurnMetrics(sessionId, buffer);
      finishTurn(sessionId, buffer);
      return;
    case "process_status": {
      const previous = buffer.status;
      writeRuntimeStatus(sessionId, buffer, event.status, event.error ?? null);
      // S3: a question only exists while the process that asked it is alive. pi
      // stays blocked on an answer that can no longer arrive, so the question
      // settles as cancelled instead of waiting for a human who cannot be heard.
      if (event.status === "stopped" || event.status === "crashed") {
        buffer.compacting = false;
        buffer.promptSuggestion = null;
        turnState(buffer).awaitingRunStart = false;
        turnState(buffer).agentEndDue = false;
        clearQuestions(sessionId, buffer);
      }
      // A prompt typed while pi was still booting waits in the queue (its stdin
      // does not exist yet). The transition into a live process is what drains
      // it, so the prompt the human typed into a session that was still starting
      // goes out on its own instead of waiting for a turn that never began.
      if (!isLive(previous ?? "stopped") && isLive(event.status)) {
        drainQueue(sessionId, buffer);
      }
      return;
    }
    case "process_exit":
      buffer.compacting = false;
      buffer.promptSuggestion = null;
      buffer.exitCode = event.code ?? null;
      turnState(buffer).awaitingRunStart = false;
      turnState(buffer).agentEndDue = false;
      // The question bridge dies with the child (S3): no process, no answer.
      clearQuestions(sessionId, buffer);
      liveIds.value = liveIds.value.filter((id) => id !== sessionId);
      return;
  }
}
