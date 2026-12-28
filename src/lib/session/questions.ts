import type { UiAnswer } from "../../contracts/types";
import { type SettledQuestion, type PendingQuestion, type SessionBuffer } from "./types";
import { nextMessageId, sessionBuffer } from "./state";

// A request-centre read can return an older snapshot after expiry/answer. Keep
// a bounded set of retired, unique host tickets, never their command text.
const retired = new Set<string>();
function retire(id: string) {
  if (!id.startsWith('local-admin:')) return;
  retired.add(id);
  if (retired.size > 128) retired.delete(retired.values().next().value!);
}
export function retiredApproval(id: string) { return retired.has(id); }

/**
 * Normalizes one wire request into the shape the card renders. The optional
 * fields of `AgentEvent::ExtensionUiRequest` become empty or absent values here,
 * so a template never has to ask whether a title or an option list exists.
 */
export function normalizeQuestion(event: {
  id: string;
  method: string;
  title?: string;
  options?: string[];
  allowCustom?: boolean;
  message?: string;
  placeholder?: string;
}): PendingQuestion {
  return {
    id: event.id,
    method: event.method,
    ...(event.allowCustom === true && event.method === 'select' && !event.id.startsWith('acp-perm-') ? { allowCustom: true } : {}),
    title: event.title ?? "",
    // A copy of pi's array: the card renders it, and the store never hands out a
    // reference into the event the bridge created.
    options: [...(event.options ?? [])],
    message: event.message ?? null,
    placeholder: event.placeholder ?? null,
  };
}

/**
 * S3: the questions of one session still waiting for an answer, in arrival
 * order. A copy, like the queue above: only `resolveQuestion` and the lifecycle
 * may change the list, while the panel only renders it.
 *
 * Reading through the reactive buffer is what keeps the panel live: a question
 * that arrives while the chat is on screen renders without another event, and an
 * answered one disappears the moment it is removed.
 */
export function pendingQuestions(sessionId: string | null): PendingQuestion[] {
  const buffer = sessionBuffer(sessionId);
  if (buffer === null) return [];
  return buffer.questions.map((question) => question);
}

/**
 * S3: the line a settled question contributes when a surface renders plain text
 * instead of the card. The stored preview (`snapshotPreview`) keeps role, text
 * and time only, so reopening a session still shows what was asked and answered
 * even though the structured half of the entry cannot be persisted without
 * changing the contract.
 */
function settledText(question: SettledQuestion): string {
  const headline =
    question.title !== ""
      ? question.title
      : question.message ?? "The agent asked a question.";
  const answer = question.answer;
  if (answer === null || "cancelled" in answer) return `${headline} — cancelled`;
  if ("confirmed" in answer) return `${headline} — ${answer.confirmed ? "Yes" : "No"}`;
  return `${headline} — ${answer.value}`;
}

/**
 * S3: turns one question into a transcript entry. This is how a question leaves
 * the pending stack: answered or cancelled, it settles into the conversation as
 * the human's side of the exchange — the request itself is gone, so an entry
 * that vanished with it would leave the transcript holding one half of a
 * dialogue.
 *
 * The card is read-only from here (`ChatMessage.question`), which is why it does
 * not need a second message kind: it is the same `ChatMessage` the transcript
 * already renders, carrying the settled question as extra UI-only state.
 */
function settleQuestion(
  sessionId: string,
  buffer: SessionBuffer,
  question: PendingQuestion,
  answer: UiAnswer | null,
): void {
  const settled: SettledQuestion = {
    method: question.method,
    title: question.title,
    options: [...question.options],
    message: question.message,
    placeholder: question.placeholder,
    answer,
  };
  const id = nextMessageId(sessionId);
  // The answer opens the turn the agent continues in: the card is a `user` line
  // of the transcript, so it starts a group like any other, and the steps that
  // follow the answer are attributed to it (`ChatMessage.turnId`). Without this
  // the continuation would be stamped with the turn that asked the question and
  // the panel would read the exchange out of order.
  buffer.turnId = id;
  buffer.transcript.push({
    id,
    // The human's side of the exchange: what the conversation gained. A surface
    // without the structured half (the stored preview) then still reads as the
    // human answering the agent.
    role: "user",
    text: settledText(settled),
    at: new Date().toISOString(),
    question: settled,
  });
}

/**
 * S3: drops one answered question by its id and settles it into the transcript
 * with the answer the human gave. The id, not a position: the human can answer
 * the second question first, and a stale answer must never close a different
 * one.
 */
export function resolveQuestion(
  sessionId: string | null,
  requestId: string,
  answer: UiAnswer,
): void {
  retire(requestId);
  const buffer = sessionBuffer(sessionId);
  if (buffer === null || sessionId === null) return;
  const index = buffer.questions.findIndex(
    (question) => question.id === requestId,
  );
  if (index === -1) return;
  const [resolved] = buffer.questions.splice(index, 1);
  if (resolved !== undefined) settleQuestion(sessionId, buffer, resolved, answer);
}

/**
 * Empties the pending stack of a session by settling every question as
 * cancelled. Called on the transitions that make an answer impossible —
 * stopped, crashed, exited — because pi is blocked on an answer that can never
 * reach it, and a question nobody can answer is worse than none.
 *
 * Settling rather than deleting is the whole point: a question the process can
 * no longer receive must not vanish from the conversation either. The stack is
 * emptied only after every entry has been recorded, so a failure in between
 * cannot silently drop one.
 */
export function clearQuestions(sessionId: string, buffer: SessionBuffer): void {
  if (buffer.questions.length === 0) return;
  for (const question of [...buffer.questions]) {
    retire(question.id);
    settleQuestion(sessionId, buffer, question, { cancelled: true });
  }
  buffer.questions.splice(0, buffer.questions.length);
}
