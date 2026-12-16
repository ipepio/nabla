import { computed, reactive, shallowReactive, type Ref } from "vue";
import { composeTurnDisplay, composeTurnPrompt } from "./composer-turn";
import { draftKeyFor, type PromptDraft } from "./use-prompt-draft";
import { commandErrorMessage, sessionStatus, stopSession } from "@/contracts/commands";
import type { SessionDto } from "@/contracts/types";
import {
  attachmentsEmpty,
  attachmentsFor,
  attachmentsToPromptImages,
  clearAttachments,
  filesFor,
  intentsFor,
  moveAttachments,
  pdfsFor,
  restoreAttachments,
  type RestorableAttachments,
} from "@/lib/composer-attachments";
import { t } from "@/lib/i18n";
import { queueMessages } from "@/lib/preferences";
import {
  enqueuePrompt, isSessionSpawning, newSession, queuedCount, queuedPrompts,
  recordSessionStatus, removeQueuedPrompt, sendUserTurn, type SessionBuffer,
} from "@/lib/session-store";

interface Destination {
  workspaceId: () => number | null;
  currentSession: Readonly<Ref<SessionDto | null>>;
  buffer: Readonly<Ref<SessionBuffer | null>>;
  draftKey: Readonly<Ref<string | null>>;
  draft: PromptDraft;
  validDraft: Readonly<Ref<boolean>>;
  errors: Map<string | null, string>;
}

/** Own the composer until acceptance, never the lifetime of a Pi turn. */
export function useChatSubmission({
  workspaceId, currentSession, buffer, draftKey, draft, validDraft, errors,
}: Destination) {
  // A single panel serves all chats. The latch spans creation and Pi's preflight
  // (potentially minutes of compaction). A continuation owns no composer text.
  interface Flight {
    sent: ReturnType<typeof captureDraft> | null;
    cleared: boolean;
  }
  const submissions = shallowReactive(new Map<string, Flight>());
  const stops = reactive(new Set<string>());
  const stopping = computed(() => stops.has(currentSession.value?.sessionId ?? ""));
  interface FailedDraft extends RestorableAttachments {
    text: string;
  }
  // One failed draft per session key. It stays separate from the live composer
  // until the human explicitly restores it into an empty one.
  const failedDrafts = reactive(new Map<string, FailedDraft>());

  // Attachment lists are replaced on edit. Compare by identity so replacing one
  // file with another is a new draft even when the count and text are unchanged.
  function captureDraft(key: string): FailedDraft {
    return {
      text: draft.textFor(key),
      images: attachmentsFor(key),
      pdfs: pdfsFor(key),
      files: filesFor(key),
      intents: intentsFor(key),
    };
  }

  function snapshotOf(sent: FailedDraft): FailedDraft {
    return {
      text: sent.text,
      images: [...sent.images],
      pdfs: [...sent.pdfs],
      files: [...sent.files],
      intents: [...sent.intents],
    };
  }

  function composerEmpty(key: string): boolean {
    return draft.textFor(key) === "" && attachmentsEmpty(key);
  }

  /** Restores a saved draft only into an empty composer, as one unit. */
  function restoreInto(key: string, saved: FailedDraft): boolean {
    if (!composerEmpty(key)) return false;
    draft.restore(key, saved.text);
    restoreAttachments(key, saved);
    return true;
  }

  const failedDraft = computed(() => {
    const key = draftKey.value;
    return key === null ? null : failedDrafts.get(key) ?? null;
  });
  const hasFailedDraft = computed(() => failedDraft.value !== null);
  const canRestoreFailedDraft = computed(() => {
    const key = draftKey.value;
    return key !== null && failedDrafts.has(key) && composerEmpty(key);
  });

  function restoreFailedDraft(): void {
    const key = draftKey.value;
    if (key === null) return;
    const saved = failedDrafts.get(key);
    if (saved === undefined || !restoreInto(key, saved)) return;
    failedDrafts.delete(key);
  }

  function ownsDraft(key: string, sent: ReturnType<typeof captureDraft>): boolean {
    return (
      draft.textFor(key) === sent.text &&
      attachmentsFor(key) === sent.images &&
      pdfsFor(key) === sent.pdfs &&
      filesFor(key) === sent.files &&
      intentsFor(key) === sent.intents
    );
  }

  const bufferWorking = computed(() =>
    buffer.value?.busy === true || buffer.value?.compacting === true,
  );
  const agentWorking = computed(() =>
    (draftKey.value !== null && submissions.has(draftKey.value)) ||
    bufferWorking.value,
  );

  const canSend = computed(() => validDraft.value && !agentWorking.value);

  /**
   * Whether the composer still holds the exact prompt an async preflight is
   * waiting on. Once the turn enters the conversation the composer is released,
   * so a follow-up typed afterwards belongs in the queue even while the send's
   * round-trip is still open.
   *
   * Declared before the computeds that read it, like every other state in this
   * panel: `canQueue` and `handleSend` both consult it, so the control and the
   * handler cannot disagree about whether this text has already left.
   */
  const submittingSamePrompt = computed(() => {
    const key = draftKey.value;
    if (key === null) return false;
    const flight = submissions.get(key);
    return flight?.sent != null && !flight.cleared && ownsDraft(key, flight.sent);
  });

  /**
   * S3: the prompt can be queued instead of sent — the agent is working, the
   * preference is on, there is a session to queue it against and there is
   * something to queue. The store keeps the queue per session; the panel only
   * decides which event the composer emits.
   *
   * The in-flight send is handled by OWNERSHIP ([`submittingSamePrompt`]), not by
   * the latch: a prompt typed after the click is a different text and belongs in the
   * queue even while the send's round-trip is still open. Refusing every submit
   * during that window was the first-click drop — the control said "queue", the
   * latch said no, and only the click after the round-trip did anything.
   */
  const canQueue = computed(
    () =>
      queueMessages.value &&
      bufferWorking.value &&
      !submittingSamePrompt.value &&
      currentSession.value !== null &&
      validDraft.value,
  );

  /** Prompts of the session on screen that are waiting for a turn to end (S3). */
  const queuedForSession = computed(() =>
    queuedCount(currentSession.value?.sessionId ?? null),
  );

  /**
   * The queued prompts themselves, for the list above the composer. The store
   * hands back a copy of the reactive queue, so adding, sending or removing one
   * re-runs this computed and the panel never owns the list.
   */
  const queuedList = computed(() =>
    queuedPrompts(currentSession.value?.sessionId ?? null),
  );

  /**
   * Clears the exact submission that left the composer. A newer draft typed
   * while an async step was in flight is never touched.
   */
  function clearSubmitted(key: string, sent: ReturnType<typeof captureDraft>): void {
    if (!ownsDraft(key, sent)) return;
    if (draftKey.value === key) draft.clear();
    else draft.forget(key);
    clearAttachments(key);
  }

  /**
   * Send and Queue share this guard.
   *
   * A send goes through `sendUserTurn`, which writes the human's turn to the
   * transcript and marks the session working before the bridge is asked, and rolls
   * both back if the send does not land. That is why nothing here appends a turn
   * itself: the store owns the conversation, and a failed send must not leave a
   * question pi never received in it.
   *
   * The one exception is a session whose pi is still starting. Creating one now
   * answers `spawning` at once, but pi's stdin does not exist until its process is
   * ready, so sending would only be refused. The prompt takes the queue path
   * instead — the same queue a working agent uses, never a second one — and the
   * store sends it the moment the process reports live. That is what makes the
   * composer usable in the same instant the session appears.
   */
  async function submitDraft() {
    const workspace = workspaceId();
    const initialKey = draftKey.value;
    if (initialKey === null || workspace === null || (!canSend.value && !canQueue.value)) return;
    let key: string = initialKey;
    failedDrafts.delete(key);

    // Compose once, only after validation. A queue click and Enter use exactly
    // the same destination, attachment snapshot and ownership checks.
    const sent = captureDraft(key);
    const attached = attachmentsToPromptImages(key);
    const turn = { ...sent, imageCount: attached.length };
    const wireText = composeTurnPrompt(sent.text, turn);
    const display = composeTurnDisplay(sent.text, turn);
    const existing = currentSession.value;
    if (existing !== null && canQueue.value) {
      enqueuePrompt(existing.sessionId, wireText, existing.workspaceId, attached, display);
      draft.clear();
      clearAttachments(key);
      return;
    }

    let flight: Flight = { sent, cleared: false };
    submissions.set(key, flight);
    const markCleared = () => {
      flight = { ...flight, cleared: true };
      submissions.set(key, flight);
    };
    errors.delete(key);
    try {
      const current = existing ?? (await newSession(workspace, () => draftKey.value === key));
      if (existing === null) {
        const destination = draftKeyFor(current.sessionId, current.workspaceId);
        draft.move(key, destination);
        moveAttachments(key, destination);
        submissions.delete(key);
        key = destination;
        failedDrafts.delete(key);
        submissions.set(key, flight);
      }
      if (isSessionSpawning(current.sessionId)) {
        enqueuePrompt(current.sessionId, wireText, current.workspaceId, attached, display);
        clearSubmitted(key, sent);
        markCleared();
      } else {
        // The user turn is painted optimistically before the bridge waits on
        // Pi's preflight (including compaction). Release the composer then, so
        // a follow-up can be queued while that preflight is still running.
        const delivery = sendUserTurn(
          current.sessionId,
          current.workspaceId,
          wireText,
          attached,
          display,
        );
        clearSubmitted(key, sent);
        markCleared();
        await delivery;
      }
    } catch (cause) {
      errors.set(key, commandErrorMessage(cause));
      const saved = snapshotOf(sent);
      if (restoreInto(key, saved)) {
        failedDrafts.delete(key);
      } else if (!ownsDraft(key, sent)) {
        failedDrafts.set(key, saved);
      }
    } finally {
      submissions.delete(key);
    }
  }

  /**
   * S3: drops one waiting prompt of the session on screen. Index-based because the
   * list is rendered in queue order; the store ignores an index that has since
   * drained, so a click racing a turn end cannot throw.
   */
  function handleRemoveQueued(index: number) {
    removeQueuedPrompt(currentSession.value?.sessionId ?? null, index);
  }

  /**
   * S5 of `turn-continuity.md`: continues the turn the human stopped (or one that
   * was cut short), after the notice inside that turn.
   *
   * This is a *new* turn, not a re-run of the previous prompt: the message says the
   * previous turn did not finish and asks the agent to pick up where it stopped, so
   * the transcript shows what was asked instead of silently repeating work the
   * agent already did. It goes through `sendUserTurn`, which is the only path a
   * human turn is recorded by — and whose own re-open path covers a session whose
   * pi is no longer live, so there is no second way to reach a child here.
   *
   * Guarded like every other send: one prompt at a time, and never while the agent
   * is still working (the notice only exists on a turn that already ended).
   */
  async function handleContinue(): Promise<void> {
    const current = currentSession.value;
    if (current === null) return;
    const key = draftKey.value;
    if (key === null || agentWorking.value) return;
    submissions.set(key, { sent: null, cleared: false });
    errors.delete(key);
    try {
      await sendUserTurn(
        current.sessionId,
        current.workspaceId,
        t("chat.turn.continuePrompt"),
      );
    } catch (cause) {
      errors.set(key, commandErrorMessage(cause));
    } finally {
      submissions.delete(key);
    }
  }

  /**
   * Stops the active session. This is the only path that stops a process —
   * changing sessions never does (S4), and the button only touches the session on
   * screen.
   */
  async function handleStop() {
    const current = currentSession.value;
    if (current === null) return;
    const key = draftKey.value;
    stops.add(current.sessionId);
    errors.delete(key);
    try {
      await stopSession(current.workspaceId, Number(current.sessionId));
      // Confirm with the runtime instead of assuming the transition landed.
      const snapshot = await sessionStatus(
        current.workspaceId,
        Number(current.sessionId),
      );
      recordSessionStatus(current.sessionId, snapshot.status, snapshot.error);
    } catch (cause) {
      errors.set(key, commandErrorMessage(cause));
    } finally {
      stops.delete(current.sessionId);
    }
  }

  return {
    agentWorking, stopping, canSend, canQueue, queuedForSession, queuedList,
    hasFailedDraft, canRestoreFailedDraft, restoreFailedDraft,
    submitDraft, handleRemoveQueued, handleContinue, handleStop,
  };
}
