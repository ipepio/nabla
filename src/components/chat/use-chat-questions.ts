import { useTemplateRef, type Ref } from "vue";
import { computed, nextTick, reactive, ref, watch } from "vue";
import { answerOnce } from "../../lib/remote-queue";
import { answerUiRequest, commandErrorMessage } from "@/contracts/commands";
import type { SessionDto, UiAnswer } from "@/contracts/types";
import { sendAppNotification } from "@/lib/notifications";
import { t } from "@/lib/i18n";
import { pendingQuestions, resolveQuestion, type PendingQuestion } from "@/lib/session-store";

export function useChatQuestions(
  currentSession: Readonly<Ref<SessionDto | null>>,
  activeSessionId: Readonly<Ref<string | null>>,
  workspaceName: Readonly<Ref<string>>,
  panelError: Ref<string | null>,
) {
  /**
   * S3 of `agent-question-bridge.md`: the questions this session's agent is blocked
   * on, in arrival order (pi allows concurrent dialogs, so it is a stack). The
   * store owns the list — it settles every one of them when the process stops — so
   * the panel only renders one at a time and answers it.
   */
  const questions = computed(() =>
    pendingQuestions(currentSession.value?.sessionId ?? null),
  );

  /**
   * Id of the question whose answer is on its way. While set, the question's
   * controls are inert: a second answer would write a second response for a request
   * pi has already resolved, and the protocol has no way to take one back.
   */
  const answering = ref<string | null>(null);

  /**
   * Which pending question holds the composer slot. `null` means "the oldest one":
   * questions are answered in the order they were asked unless the human walks the
   * stack with Tab, and an id whose question already left falls back to the oldest
   * remaining instead of leaving the slot empty.
   */
  const focusedQuestionId = ref<string | null>(null);

  /**
   * What has been typed for each pending question, keyed by its request id. The
   * text belongs to the question that asked for it, so walking the stack with Tab
   * never shows one question the answer typed for another.
   */
  const answerDrafts = reactive(new Map<string, string>());

  /** Position of the question on screen in the pending stack; `-1` when none. */
  const focusedQuestionIndex = computed(() => {
    const list = questions.value;
    if (list.length === 0) return -1;
    const index = list.findIndex(
      (question) => question.id === focusedQuestionId.value,
    );
    return index === -1 ? 0 : index;
  });

  /** The question the composer slot is asking right now, or `null`. */
  const focusedQuestion = computed<PendingQuestion | null>(
    () => questions.value[focusedQuestionIndex.value] ?? null,
  );

  /**
   * The answer field's text (`v-model` of the question prompt): the draft of the
   * question on screen, and only that one. As a computed it needs no resetting —
   * moving the focus is enough for the field to show the right text.
   */
  const answerText = computed<string>({
    get: () => {
      const id = focusedQuestion.value?.id;
      return id === undefined ? "" : (answerDrafts.get(id) ?? "");
    },
    set: (value) => {
      const id = focusedQuestion.value?.id;
      if (id === undefined) return;
      if (value === "") answerDrafts.delete(id);
      else answerDrafts.set(id, value);
    },
  });

  /**
   * The block that hosts the composer, so focus can be put back in its field by a
   * lookup instead of a component contract: the composer is a fresh mount each time
   * the slot stops asking a question, so an instance handle is less reliable here
   * than the element itself.
   */
  const composerSlot = useTemplateRef<HTMLElement>("composerSlot");

  /**
   * Forgets the draft of every question that is no longer pending, and nothing else.
   * A settled question takes its half-typed text with it: the request is closed, so
   * keeping the text would only resurrect it on a request id that never returns.
   */
  watch(
    [questions, () => currentSession.value?.sessionId ?? null] as const,
    ([list, sid], [previous, prevSid]) => {
      const live = new Set(list.map((question) => question.id));
      for (const id of [...answerDrafts.keys()]) {
        if (!live.has(id)) answerDrafts.delete(id);
      }
      // Switching onto a session that already had a pending question must not
      // re-fire the OS notification as if a brand new question arrived.
      if (sid !== prevSid) return;
      const prevIds = new Set((previous ?? []).map((question) => question.id));
      if (list.some((question) => !prevIds.has(question.id))) {
        void sendAppNotification(
          "question",
          t("notify.question.title"),
          t("notify.question.body", { workspace: workspaceName.value }),
        );
      }
    },
  );

  /**
   * Point 5 of the design: while a question holds the composer slot the composer is
   * not rendered, so "focus returns to the input" is a focus call and not a browser
   * default. It runs when the last question leaves — answered, cancelled, or
   * settled as cancelled by a stop — and never while one is still asking, which is
   * what keeps an `ask_input` field from being interrupted mid-word.
   *
   * The session id is watched with it because switching sessions changes the count
   * too, and the human's focus is in the drawer then: taking it into a composer
   * they did not ask for is not this behaviour.
   *
   * It lives here, after `activeSessionId`'s declaration, on purpose: a watch's
   * getter runs once during setup, so referencing a `const` that is declared later
   * is a temporal-dead-zone crash that blanks the whole panel — the blank-screen
   * regression this block shipped with taught the file that.
   */
  watch(
    () => [activeSessionId.value, questions.value.length] as const,
    ([session, next], [previousSession, previous]) => {
      if (session !== previousSession) return;
      if (next > 0 || previous === 0) return;
      void nextTick(() => composerSlot.value?.querySelector("textarea")?.focus());
    },
  );

  /**
   * S3: answers one pending question, which is what unblocks the agent's turn.
   *
   * The question leaves the composer slot only once the line really reached the
   * child (`answer_ui_request` rejects for a session that is not running), so a
   * question that is gone always means the agent has the answer. A failure keeps it
   * on screen with the reason in the error card, which is the honest state: still
   * unanswered.
   *
   * Settling is part of the same step, and the store owns it: the answer travels
   * with the removal (`resolveQuestion`) so the transcript gains the exchange in the
   * moment the pending stack loses it.
   */
  async function handleAnswer(question: PendingQuestion, answer: UiAnswer) {
    const current = currentSession.value;
    if (current === null || answering.value !== null) return;
    answering.value = question.id;
    panelError.value = null;
    // Where the question stood, read before the store removes it.
    const index = focusedQuestionIndex.value;
    try {
      await answerOnce(current.sessionId, question.id, async () => {
        await answerUiRequest(current.workspaceId, Number(current.sessionId), question.id, answer);
        resolveQuestion(current.sessionId, question.id, answer);
      });
      advanceFocus(index);
    } catch (cause) {
      panelError.value = commandErrorMessage(cause);
    } finally {
      answering.value = null;
    }
  }

  /**
   * S3: after an answer, focus advances to the question that followed the one just
   * answered — or to the last one left when it was the last. `index` is where that
   * question stood before the store removed it.
   */
  function advanceFocus(index: number): void {
    const remaining = questions.value;
    if (remaining.length === 0) {
      focusedQuestionId.value = null;
      return;
    }
    const next = Math.max(0, Math.min(index, remaining.length - 1));
    focusedQuestionId.value = remaining[next]?.id ?? null;
  }

  /**
   * S3: Tab / Shift+Tab walk the pending questions of this session. Only meaningful
   * with more than one, and wrapping at both ends, because a stack of two is a ring
   * the human moves around rather than a list with edges.
   */
  function focusQuestionByOffset(offset: number): void {
    const list = questions.value;
    if (list.length < 2) return;
    const index =
      (focusedQuestionIndex.value + offset + list.length) % list.length;
    focusedQuestionId.value = list[index]?.id ?? null;
  }

  /**
   * S3: cancels the question on screen — the visible half of Escape. It goes through
   * the same command as an answer, with the protocol's cancellation, so pi gets its
   * turn back and the question settles into the transcript as cancelled.
   */
  function handleCancelQuestion(): void {
    const question = focusedQuestion.value;
    if (question === null) return;
    void handleAnswer(question, { cancelled: true });
  }

  /** S3: the answer the question on screen is waiting for. */
  function handleQuestionAnswer(answer: UiAnswer): void {
    const question = focusedQuestion.value;
    if (question === null) return;
    void handleAnswer(question, answer);
  }

  /**
   * The question on screen is answered by typing rather than by picking a row. The
   * picker has no field, so this is also what tells `handleSend` that Enter means
   * "answer" instead of "send a prompt".
   */
  function asksForText(question: PendingQuestion): boolean {
    return question.options.length === 0 && question.method !== "confirm";
  }

  return {
    questions,
    answering,
    focusedQuestionIndex,
    focusedQuestion,
    answerText,
    handleAnswer,
    focusQuestionByOffset,
    handleCancelQuestion,
    handleQuestionAnswer,
    asksForText,
  };
}
