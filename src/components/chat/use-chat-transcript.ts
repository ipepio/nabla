import { useTemplateRef, type Ref } from "vue";
import { computed, nextTick, onUnmounted, watch } from "vue";
import { deriveTurnGroups } from "@/components/chat/turn-groups";
import { recentPromptCandidates } from "@/components/chat/composer-prediction";
import { useThrottledText, type LiveTail } from "@/components/chat/use-throttled-text";
import { createTranscriptFollow } from "@/components/chat/transcript-follow";
import { useTurnWindow } from "@/components/chat/turn-window";
import type { SessionDto } from "@/contracts/types";
import {
  isTranscriptLoading,
  prependEarlierPage,
  sessionBuffer,
  type SessionBuffer,
  type ToolEntry,
} from "@/lib/session-store";
import { closeSubagentView, openSubagent } from "@/lib/subagent-store";

export function useChatTranscript(
  currentSession: Readonly<Ref<SessionDto | null>>,
  activeSessionId: Readonly<Ref<string | null>>,
) {
  const buffer = computed<SessionBuffer | null>(() =>
    sessionBuffer(currentSession.value?.sessionId ?? null),
  );
  const transcript = computed(() => buffer.value?.transcript ?? []);
  const recentPrompts = computed(() => recentPromptCandidates(transcript.value));
  /**
   * Every tool call of the session, oldest first, each one stamped with the human
   * turn it was made for (`ToolEntry.turnId`) and with the step it ran in
   * (`ToolEntry.stepId`). No longer cleared per turn: that is what lets a finished
   * turn keep its chips inside its own disclosure.
   */
  const tools = computed<ToolEntry[]>(() => buffer.value?.tools ?? []);

  /**
   * The turn the store is answering right now, or `null` when the session is idle.
   *
   * It is the id of the human message that opened it (`SessionBuffer.turnId`), and
   * `busy` is what says the turn has not ended: at `turn_end` everything folds and
   * the answer is the last thing left out of the fold (S3).
   */
  const liveTurnId = computed<string | null>(() => {
    const current = buffer.value;
    if (current === null || !current.busy) return null;
    return current.turnId;
  });

  /**
   * The conversation, grouped by human turn (S1): one group per human message,
   * holding the steps pi took for it, its chips and its final answer.
   *
   * `turn-groups.ts` owns the derivation, including the difference between a live
   * turn (attribution stamped by the store) and a transcript read back from pi's
   * file (grouped by message order, since nothing about it is persisted).
   */
  const turnGroups = computed<ReturnType<typeof deriveTurnGroups>>((previous) =>
    deriveTurnGroups(transcript.value, tools.value, liveTurnId.value, previous),
  );

  /**
   * How much of the conversation is mounted: the newest page of turns, plus the
   * pages the human asked for (`turn-window.ts`). A session that has run for hours
   * is not mounted whole to show its last answer, and the window resets when the
   * session on screen changes — one conversation's reveals say nothing about
   * another's.
   *
   * The identity is read from `currentSession` rather than `activeSessionId`
   * because that derived value is declared further down: a watch getter runs during
   * setup, and referencing a later `const` is a temporal-dead-zone crash.
   */
  const {
    groups: visibleTurnGroups,
    hiddenCount: hiddenTurnCount,
    hasOlder: hasOlderTurns,
    showOlder: revealOlderTurns,
  } = useTurnWindow(turnGroups, () => currentSession.value?.sessionId ?? null);
  const streamingText = computed(() => buffer.value?.streamingText ?? "");
  /**
   * The reasoning still streaming for the turn in progress. Rendered by the same
   * `ReasoningBlock` as a completed turn's, under the id the turn will flush into,
   * so opening it mid-stream keeps it open afterwards.
   */
  const streamingReasoning = computed(() => buffer.value?.streamingReasoning ?? "");
  const liveMessageId = computed(() => buffer.value?.liveMessageId);

  /**
   * P1 of `chat-polish.md`: the live tail is parsed at most every ~120 ms instead
   * of once per delta. Everything that renders the *streaming* bubble reads this
   * value — never the raw buffer field — so what is painted and what is throttled
   * can never disagree.
   *
   * The commit at turn end needs no special case here: `flushStreaming` clears
   * `streamingText` in the same tick it appends the committed message, and the
   * composable publishes a tail that stopped extending what it had painted
   * immediately (see `use-throttled-text.ts`). The committed message is rendered
   * from its own text, so the final words on screen never wait for this throttle.
   */
  const liveText = useThrottledText(
    streamingText,
    () => liveMessageId.value ?? null,
  );
  const liveReasoning = useThrottledText(
    streamingReasoning,
    () => liveMessageId.value ?? null,
  );
  // Reading the strings inside the v-for would subscribe the entire list to each
  // repaint. Keep the handle stable and let the live row and activity bar read it.
  const liveTail: LiveTail = {
    get text() { return liveText.value; },
    get reasoning() { return liveReasoning.value; },
  };
  const transcriptLoading = computed(() =>
    isTranscriptLoading(currentSession.value?.sessionId ?? null),
  );

  /**
   * H4 of `odd/tasks/subagent-helpers.md`: the panel is showing the read-only view of
   * a child instead of a conversation.
   *
   * The child view is a *state of this column*, not a page and not a second panel:
   * the conversation underneath was never left (its buffer, its process and its
   * draft are untouched), so going back is a reset of one ref in the shared store.
   */
  const showsSubagentView = computed(() => openSubagent.value !== null);

  /** The child view's back control: returns the column to the chat it covered. */
  function handleCloseSubagent(): void {
    closeSubagentView();
  }

  /**
   * The muted "loading conversation" note, and the only condition under which it
   * belongs on screen: there is genuinely nothing to show yet.
   *
   * A session that painted its preview (or pi's file) already has a conversation, and
   * one whose turn is already streaming has live text — a loading note above either
   * of them would be a second status that contradicts what the human is reading.
   * Those sessions wait silently instead, which is what makes opening one feel
   * instant: the messages appear first and the engine finishes booting behind them.
   */
  const showsLoadingPlaceholder = computed(
    () =>
      transcriptLoading.value &&
      transcript.value.length === 0 &&
      streamingText.value === "" &&
      streamingReasoning.value === "",
  );

  /**
   * Scroll behaviour of the transcript: one controller
   * (`transcript-follow.ts`) owns the pin, the coalesced scroll and the anchor used
   * when older turns are revealed above the reader. It follows the newest line only
   * while the human is already there, so reading the middle of a conversation
   * survives the tokens that keep streaming in (and any other growth of the
   * transcript).
   */
  const follow = createTranscriptFollow();
  /** The transcript's content wrapper; the scrolling element is its ancestor. */
  const transcriptContent = useTemplateRef<HTMLElement>("transcriptContent");
  /** The element the scroll listener is bound to, so detaching can unbind it. */
  let transcriptViewport: HTMLElement | null = null;
  let transcriptResize: ResizeObserver | null = null;

  function detachTranscriptViewport(): void {
    if (transcriptViewport !== null) {
      transcriptViewport.removeEventListener("scroll", handleTranscriptScroll);
      transcriptViewport = null;
    }
    transcriptResize?.disconnect();
    transcriptResize = null;
    // `detach` cancels a frame that has not landed yet: nothing scrolls a
    // transcript that is no longer on screen.
    follow.detach();
  }

  /**
   * The scrolling element of a `ScrollArea` is its viewport, not its root: the
   * wrapper only forwards attributes, so the listeners are bound to the viewport
   * found from the content the slot renders into.
   */
  function attachTranscriptViewport(): void {
    const content = transcriptContent.value;
    const viewport =
      content?.closest<HTMLElement>('[data-slot="scroll-area-viewport"]') ?? null;
    // Opening at the end belongs to `attach`: a freshly mounted transcript has no
    // position to preserve.
    follow.attach(viewport);
    transcriptViewport = viewport;
    if (viewport === null) return;
    viewport.addEventListener("scroll", handleTranscriptScroll, { passive: true });
    transcriptResize ??= new ResizeObserver(handleTranscriptResize);
    transcriptResize.observe(viewport);
    // The content element is observed too: collapsing the reasoning block (or a
    // code block growing) changes its height without touching the viewport, and a
    // view glued to the bottom must follow that change as well.
    if (content !== null) transcriptResize.observe(content);
  }

  /** Every movement of the viewport, whoever made it (wheel, keys, scrollbar, touch). */
  function handleTranscriptScroll(): void {
    follow.handleScroll();
  }

  /**
   * A resize (window, drawer, composer) reflows the transcript: a view glued to the
   * bottom is put back on it, a free one only re-reads its pin.
   */
  function handleTranscriptResize(): void {
    follow.handleResize();
  }

  /**
   * Reveals one page of older turns, keeping the reader exactly where they were:
   * the new turns land *above* them, so the offset has to absorb that growth
   * (`TranscriptFollow.restore`). The control only exists at the top of the mounted
   * window, which is where a reader who walks back through history already is.
   */
  async function handleShowOlderTurns(): Promise<void> {
    const id = currentSession.value?.sessionId;
    const anchor = follow.snapshot();
    const previous = visibleTurnGroups.value.length;
    if (!hasOlderTurns.value && id) await prependEarlierPage(id);
    if (currentSession.value?.sessionId !== id) return;
    revealOlderTurns(previous);
    await nextTick();
    if (currentSession.value?.sessionId === id) follow.restore(anchor);
  }

  watch(
    transcriptContent,
    () => {
      detachTranscriptViewport();
      attachTranscriptViewport();
    },
    // `post`: the slot content is patched by then, so the ancestor lookup and the
    // first scroll land on the real viewport.
    { flush: "post" },
  );

  /**
   * S4: opening a session seeds the view at its latest message — once per switch,
   * plus whatever still arrives for it while the pin holds. Scrolling up drops the
   * pin, so the seed never fights the human afterwards.
   */
  watch(activeSessionId, () => {
    follow.jump();
    void nextTick(() => {
      // The history may still be loading; only keep following when we truly landed
      // at the end (a short conversation leaves nothing to scroll).
      follow.syncPin();
    });
  });

  onUnmounted(detachTranscriptViewport);

  return {
    buffer,
    transcript,
    recentPrompts,
    tools,
    visibleTurnGroups,
    hiddenTurnCount,
    hasOlderTurns,
    liveMessageId,
    liveText,
    liveReasoning,
    liveTail,
    transcriptLoading,
    showsSubagentView,
    handleCloseSubagent,
    showsLoadingPlaceholder,
    follow,
    handleShowOlderTurns,
  };
}
