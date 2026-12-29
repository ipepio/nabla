<script setup lang="ts">
import {
  computed,
  defineAsyncComponent,
  nextTick,
  onMounted,
  onUnmounted,
  reactive,
  ref,
  watch,
} from "vue";
import { BotIcon, PanelRightOpenIcon, XIcon } from "@lucide/vue";
import { editParentAgents } from './session-agents/launch';
import ChatEmptyState from "@/components/chat/ChatEmptyState.vue";
import { isFork } from "@/components/forks/identity";
import LiveActivityBar from "@/components/chat/LiveActivityBar.vue";
import CompactionNotice from "@/components/chat/CompactionNotice.vue";
import ThemeToggle from "@/components/chat/ThemeToggle.vue";
import UsagePopover from "@/components/chat/UsagePopover.vue";
import ChatHeader from "@/components/chat/ChatHeader.vue";
import Composer from "@/components/chat/Composer.vue";
import QuestionCard from "@/components/chat/QuestionCard.vue";
import QuestionPrompt from "@/components/chat/QuestionPrompt.vue";
import TurnGroup from "@/components/chat/TurnGroup.vue";
import OlderTurnsControl from "@/components/chat/OlderTurnsControl.vue";
import { useChatSubmission } from "@/components/chat/use-chat-submission";
import { useNextPrompt } from "@/components/chat/next-prompt";
import { suggestNextPrompt } from "@/contracts/commands";
import { nextPromptEnabled, nextPromptModel } from "@/lib/preferences";
import { draftKeyFor, usePromptDraft } from "@/components/chat/use-prompt-draft";
import { formatTranscriptMarkdown } from "@/components/chat/export-markdown";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";

import type { SessionDto, WorkspaceInfo } from "@/contracts/types";
import { pendingDocumentAgentRequest } from "@/lib/agent-selection";

import { t } from "@/lib/i18n";
import {
  COMPOSER_MAX_WIDTH,
  CONVERSATION_COMPOSER_MAX_WIDTH,
  CONVERSATION_TRANSCRIPT_MAX_WIDTH,
} from "@/lib/layout";
import { providerModels } from "@/lib/provider-models";
import {
  activeSession,
  activeSessionTitle,
  ensureSessionEvents,
  hasEarlierPage,
  queuedCount,
  sessionPromptSuggestion,
} from "@/lib/session-store";
import {
  showReasoning,
  showResponseMetrics,
  showToolDetails,
  webSearchEnabled,
} from "@/lib/preferences";

import { useChatAttachments } from "@/components/chat/use-chat-attachments";
import { useChatTranscript } from "@/components/chat/use-chat-transcript";
import { useChatModels } from "@/components/chat/use-chat-models";
import { useChatContext } from "@/components/chat/use-chat-context";
import { useTurnActivity } from "@/components/chat/use-turn-activity";
import { useChatQuestions } from "@/components/chat/use-chat-questions";
import { useChatStatus } from "@/components/chat/use-chat-status";

const ForkReference = defineAsyncComponent(() => import("@/components/forks/ForkReference.vue"));
const SubagentView = defineAsyncComponent(
  () => import("@/components/chat/SubagentView.vue"),
);

/** The drawer owns the workspace list; the active one arrives already chosen. */
const props = defineProps<{
  workspace: WorkspaceInfo | null;
  /** A row click is resolving the target, not creating a new session. */
  openingWorkspaceId?: number | null;
  lookupFailed?: boolean;
  /** Right tools drawer visibility (App.vue owns the state). */
  toolsOpen: boolean;
}>();

const emit = defineEmits<{
  (e: "toggleTools"): void;
  (e: "openSearch"): void;
  (e: "retrySessionLookup"): void;
}>();

/**
 * N1 of `sidebar-rework.md`: the active session lives in the shared store
 * (`src/lib/session-store.ts`) because the drawer creates and selects sessions
 * too. L3 adds the other half: the store also owns what the session has said, so
 * this panel renders a buffer it does not own.
 */
const currentSession = computed<SessionDto | null>(() => {
  const active = activeSession.value;
  if (active === null || props.workspace === null) return null;
  // A session belongs to one workspace: switching workspaces must never route a
  // prompt to the previous workspace's process, so the old session stops being
  // "current" here and the next send starts a fresh one. Its process is not
  // touched — it keeps running off screen (S4).
  return active.workspaceId === props.workspace.id ? active : null;
});

/** Header title: the active space's name (S2). */
const workspaceName = computed(() => props.workspace?.name ?? "Nabla");

/** The identity of the conversation on screen; `null` when there is none. */
const activeSessionId = computed(() => currentSession.value?.sessionId ?? null);
// Tool output, replayed subagent transcripts and task runs cannot offer recursive scheduling.
const proposalWorkspace = computed(() => {
  const session = currentSession.value;
  return session && !/(?:^|[\\/])task-[^\\/]+\.jsonl$/.test(session.piSessionPath) ? props.workspace : null;
});

/**
 * P2 of `chat-polish.md`: where this panel's unsent text is persisted. A session
 * has its own draft; the state before the first send has no session yet (it is
 * created when the prompt is handed to pi), so it is keyed by workspace instead —
 * that is what brings back a prompt typed in a workspace and left unsent.
 */
const draftKey = computed<string | null>(() =>
  draftKeyFor(
    currentSession.value?.sessionId ?? null,
    props.workspace?.id ?? null,
  ),
);

/**
 * S2/P2: the composer's text *is* the draft of what it addresses. The composable
 * restores on a key change (session or workspace switch), saves ~300 ms after the
 * last keystroke and forgets the draft on `clear()`, which is what sending and
 * queueing call. Nothing here surfaces a storage failure: the feature degrades to
 * "not persisted" and the composer keeps working.
 */
const draft = usePromptDraft(() => draftKey.value);
const prompt = draft.text;

const errors = reactive(new Map<string | null, string>());
const panelError = computed({
  get: () => errors.get(draftKey.value) ?? null,
  set(value: string | null) {
    if (value === null) errors.delete(draftKey.value);
    else errors.set(draftKey.value, value);
  },
});

const resolvingSession = computed(() => currentSession.value === null &&
  props.workspace !== null && props.openingWorkspaceId === props.workspace.id);

// A document action must not edit a hidden new-chat draft during a switch.
// Defer only within the requested workspace, never to the next one visited.
let deferredDocument: { id: number; workspaceId: number } | null = null;
watch([pendingDocumentAgentRequest, resolvingSession, () => props.workspace?.id], async ([req, waiting, workspaceId]) => {
  if (!req) return;
  const stale = deferredDocument?.id === req.id && deferredDocument.workspaceId !== workspaceId;
  if (!stale && waiting && workspaceId !== undefined) {
    deferredDocument = { id: req.id, workspaceId };
    return;
  }
  deferredDocument = null;
  pendingDocumentAgentRequest.value = null;
  if (stale) return;
  const key = draftKey.value;
  if (req.mode === "insert") {
    const existing = prompt.value.trim();
    prompt.value = existing ? `${existing}\n\n${req.prompt}` : req.prompt;
    await nextTick();
    if (draftKey.value !== key) return;
    const textarea = document.querySelector<HTMLTextAreaElement>(
      "textarea[data-composer-input], form textarea",
    );
    if (textarea) {
      textarea.focus();
      textarea.setSelectionRange(textarea.value.length, textarea.value.length);
    }
    return;
  }
  prompt.value = req.prompt;
  void handleSend();
});

const {
  images,
  pdfs,
  files,
  intents,
  pdfUnreadable,
  pdfReading,
  fileReading,
  toolEndpointReady,
  browserToolEnabled,
  handlePickFiles,
  handleRemovePdf,
  handleRemoveFile,
  handleToggleIntent,
  handlePasteImages,
  handlePasteFiles,
  handleDropFiles,
  handleRemoveImage,
} = useChatAttachments(draftKey, errors);

/**
 * The buffer of the session on screen. Everything below — transcript, streaming
 * tail, tools, status — is read from here, which is why selecting another
 * session is instant and why a session that was off screen still shows its
 * history when it comes back (S4).
 */
const {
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
} = useChatTranscript(currentSession, activeSessionId);

/** Compact 3-word session title for the topbar breadcrumb beside the workspace. */
const sessionHeading = computed<string | null>(() => {
  if (!currentSession.value) return null;
  const raw =
    activeSessionTitle.value?.trim() ||
    transcript.value.find((m) => m.role === "user")?.text.trim() ||
    "";
  if (raw === "") return null;
  const words = raw.replace(/\s+/g, " ").split(" ");
  if (words.length <= 3) return words.join(" ");
  return `${words.slice(0, 3).join(" ")}…`;
});

const {
  settings,
  currentModelTarget,
  currentModelEntry,
  activeModelLabel,
  activeModelPair,
  imageInputUnsupported,
  isDark,
  modelId,
  providerId,
  modelName,
  modelSaving,
  modelDisabled,
  handleToggleTheme,
  handleSelectModel,
} = useChatModels(currentSession, panelError, images);

/** S1: reserve the welcome screen for a genuinely empty conversation. */
const isEmptyState = computed(() => {
  // S3: a session whose history is being read shows the conversation shell, so
  // the panel does not flash the brand empty state on the way in.
  if (resolvingSession.value || transcriptLoading.value) return false;
  // Fork notes are not synthetic user turns, but they are conversation content.
  if (isFork(currentSession.value?.piSessionPath)) return false;
  const current = buffer.value;
  if (current === null) return errorText.value === null;
  if (current.busy || current.compacting || current.questions.length || current.queue.length) return false;
  return (
    current.transcript.length === 0 &&
    current.streamingText === "" &&
    current.streamingReasoning === "" &&
    current.tools.length === 0 &&
    errorText.value === null
  );
});

const {
  contextLabel,
  contextHigh,
} = useChatContext(currentSession, buffer, transcript, liveText, activeModelPair, modelId, providerId, modelSaving);

const exportedMarkdown = ref(false);
let exportTimer: number | null = null;
async function handleExportMarkdown(): Promise<void> {
  const md = formatTranscriptMarkdown(
    workspaceName.value,
    activeSessionTitle.value,
    transcript.value,
  );
  try {
    await navigator.clipboard.writeText(md);
    exportedMarkdown.value = true;
    if (exportTimer !== null) window.clearTimeout(exportTimer);
    exportTimer = window.setTimeout(() => {
      exportedMarkdown.value = false;
      exportTimer = null;
    }, 1800);
  } catch {
    exportedMarkdown.value = false;
  }
}

/** One validation path for both direct and queued submissions. */
const validDraft = computed(
  () =>
    props.workspace !== null &&
    (prompt.value.trim() !== "" ||
      images.value.length > 0 ||
      pdfs.value.length > 0 ||
      files.value.length > 0) &&
    !imageInputUnsupported.value &&
    !pdfUnreadable.value,
);

const {
  agentWorking, stopping, canSend, canQueue, queuedForSession, queuedList,
  hasFailedDraft, canRestoreFailedDraft, restoreFailedDraft,
  submitDraft, handleRemoveQueued, handleContinue, handleStop,
} = useChatSubmission({
  workspaceId: () => props.workspace?.id ?? null,
  currentSession, buffer, draftKey, draft, validDraft, errors,
});

const restoreFailedDraftLabel = computed(() =>
  t("chat.restoreFailedDraft"),
);
const restoreFailedDraftHint = computed(() =>
  t("chat.restoreFailedDraftHint"),
);

const {
  turnElapsedLabel,
  runningTurnTools,
  lastCompletedTurnTool,
  activeSubagentList,
  handleToggleLiveDetails,
  liveActivityLabel,
} = useTurnActivity(currentSession, buffer, tools, liveText, liveReasoning, agentWorking, workspaceName);

const {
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
} = useChatQuestions(currentSession, activeSessionId, panelError);

/**
 * The queue stack shares the composer's ceiling, so it lines up with the box
 * under it: the empty state's narrow one, the conversation's wide one.
 */
const queueMaxWidth = computed(
  () =>
    `${isEmptyState.value ? COMPOSER_MAX_WIDTH : CONVERSATION_COMPOSER_MAX_WIDTH}px`,
);

/** Provider of the active session, or settings before one exists (S1). */
const providerName = computed(() => {
  if (currentModelTarget.value !== null) return providerId.value || "pi";
  return settings.value?.provider || "pi";
});

/** Footer meta under the composer (S2): user turns and tool steps so far. */
const turns = computed(
  () => transcript.value.filter((message) => message.role === "user").length,
);
/** Cumulative for the session: the chips are no longer dropped per turn, so
 * "steps so far" keeps counting the whole conversation. */
const steps = computed(() => tools.value.length);

const {
  errorText,
  dismissError,
  statusAlert,
  statusAlertClass,
  timeLabel,
} = useChatStatus(buffer, panelError, currentModelTarget, currentModelEntry);

/**
 * Everything that makes the transcript taller. Watching the signature keeps the
 * follow tied to real growth — streamed text, a closed turn, tool badges, the
 * status and error cards — instead of to one particular field.
 */
const transcriptSignature = computed(() =>
  [
    transcript.value.length,
    // The painted tails, not the buffer's: the follow tracks what grew on screen,
    // so it steps with the throttle instead of once per delta.
    liveText.value.length,
    liveReasoning.value.length,
    tools.value.length,
    // A question that arrives grows the transcript too: it renders at the end of
    // the flow (S3), so a view glued to the bottom must follow it there.
    questions.value.length,
    errorText.value?.length ?? 0,
    statusAlert.value?.text ?? "",
  ].join("|"),
);

/**
 * The follow itself: while the pin holds, every growth moves the view to the new
 * bottom; while it does not, nothing touches the scroll offset, so a human
 * reading higher up keeps the exact place they had. The scroll is coalesced to
 * one per frame (`request`), because several growths — a committed turn and its
 * chips, the throttled tail and the reasoning — land in the same one.
 */
watch(
  transcriptSignature,
  () => {
    follow.request();
  },
  { flush: "post" },
);
const { text: aiNextPrompt, state: nextPromptState, retry: retryNextPrompt } = useNextPrompt(
  suggestNextPrompt,
  () => nextPromptEnabled.value,
  () => {
    const current = currentSession.value;
    const isAcp = providerId.value.startsWith("acp:");
    const customModel = nextPromptModel.value;
    if (!current || showsSubagentView.value || focusedQuestion.value || agentWorking.value
      || transcriptLoading.value || queuedCount(current.sessionId) || !providerId.value
      || (isAcp && !customModel) || !modelId.value) return null;
    const answer = transcript.value.findLast(message => message.role !== "tool");
    if (answer?.role !== "assistant" || answer.interruption || !answer.text.trim()) return null;
    const user = transcript.value.findLast(message => message.role === "user" && !message.question);
    if (!user?.text.trim() || user.interruption) return null;
    return {
      key: JSON.stringify([
        current.workspaceId,
        current.sessionId,
        providerId.value,
        modelId.value,
        customModel ?? "",
        answer.id,
      ]),
      workspace: current.workspaceId, session: Number(current.sessionId), user: user.text, answer: answer.text,
    };
  },
  () => prompt.value === "",
);

const nativeAcpNextPrompt = computed(() => {
  const current = currentSession.value;
  if (
    !nextPromptEnabled.value ||
    nextPromptModel.value !== null ||
    !providerId.value.startsWith("acp:") ||
    prompt.value !== "" ||
    !current ||
    showsSubagentView.value ||
    focusedQuestion.value ||
    agentWorking.value ||
    transcriptLoading.value ||
    queuedCount(current.sessionId) > 0
  ) {
    return "";
  }
  return sessionPromptSuggestion(current.sessionId) ?? "";
});

const nextPrompt = computed(() => aiNextPrompt.value || nativeAcpNextPrompt.value);

async function handleSend() {
  if (resolvingSession.value) return;
  // S3 (point 6 of the design): while a question holds the composer slot, absent
  // a picker there is no prompt to send — the slot is busy being the answer. A
  // typed question is answered from the same Enter that would otherwise send; the
  // picker has no field, so Enter there is the highlighted option's own and this
  // only refuses to invent a send.
  const question = focusedQuestion.value;
  if (question !== null) {
    if (asksForText(question) && answerText.value.trim() !== "") {
      void handleAnswer(question, { value: answerText.value.trim() });
    }
    return;
  }
  await submitDraft();
}

onMounted(() => {
  // L3/S4: the store owns the single `agent-event` subscription and buffers
  // every session, so this panel only asks for it to be installed. It is never
  // torn down with the panel: a background session must keep receiving events.
  void ensureSessionEvents();
});

onUnmounted(() => {
  if (exportTimer !== null) window.clearTimeout(exportTimer);
});
</script>

<template>
  <div class="relative flex h-full min-h-0 flex-col">
    <!-- Corner cluster for the no-conversation state: the header (which carries
         the same controls) does not exist yet, so both switches live here until
         the first turn. Tools toggle hides while the drawer is open.
         -->
    <div
      v-if="isEmptyState && !showsSubagentView"
      class="absolute top-2 right-2 z-10 flex items-center gap-1"
    >
      <Button v-if="proposalWorkspace && currentSession" variant="ghost" size="icon-sm" :aria-label="t('sessionAgents.title')" :title="t('sessionAgents.title')"
        @click="editParentAgents(currentSession.workspaceId, currentSession.sessionId, activeSessionTitle)"><BotIcon /></Button>
      <UsagePopover :active-provider="providerId" />
      <ThemeToggle :is-dark="isDark" @toggle="handleToggleTheme" />
      <Button
        v-if="!toolsOpen"
        variant="ghost"
        size="icon-sm"
        :aria-label="t('chat.expandTools')"
        :aria-pressed="toolsOpen"
        @click="emit('toggleTools')"
      >
        <PanelRightOpenIcon />
      </Button>
    </div>

    <!-- H4 of `odd/tasks/subagent-helpers.md`: the read-only view of a child a chat
         delegated to. It takes the column before either chat state does — a view
         opened from the sidebar must show even when the chat behind it has nothing
         painted yet — and it owns its whole surface: no composer, no queue, no
         picker, and no pi spawn path at all. -->
    <div v-if="resolvingSession" role="status" class="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 text-sm text-muted-foreground">
      <template v-if="lookupFailed">
        {{ t('chat.workspaceLoadError') }}
        <Button size="sm" variant="outline" @click="emit('retrySessionLookup')">{{ t('tools.files.retry') }}</Button>
      </template>
      <template v-else>{{ t('chat.loadingConversation') }}</template>
    </div>
    <SubagentView v-else-if="showsSubagentView" @back="handleCloseSubagent" />

    <!-- S1: no conversation yet — brand mark, chips and composer, no header. -->
    <ChatEmptyState
      v-else-if="isEmptyState"
      :provider="providerName"
      :hint="workspace === null ? t('chat.noWorkspaceHint') : null"
    >
      <template #composer>
        <!-- `composerSlot`: where focus goes back to when the last pending
             question leaves (S3, point 5 of the design). -->
        <div ref="composerSlot" class="flex w-full flex-col gap-1.5">
          <!-- S3: this session's waiting prompts, directly above the composer
               (see the conversation branch below for the same stack). -->
          <div
            v-if="queuedList.length > 0"
            class="mx-auto flex w-full flex-col gap-1"
            :style="{ maxWidth: queueMaxWidth }"
          >
            <p class="px-1 text-xs text-muted-foreground">
              {{ t("chat.queue.heading", { count: queuedList.length }) }}
            </p>
            <ul
              class="max-h-[5rem] overflow-y-auto rounded-md bg-muted/40 p-1"
              :aria-label="t('chat.queue.list')"
            >
              <li
                v-for="(item, index) in queuedList"
                :key="`${index}-${item}`"
                class="flex items-center gap-1.5"
              >
                <span
                  class="w-4 shrink-0 text-right text-[10px] tabular-nums text-muted-foreground"
                  aria-hidden="true"
                >
                  {{ index + 1 }}
                </span>
                <span class="min-w-0 flex-1 truncate text-xs text-muted-foreground">
                  {{ item }}
                </span>
                <Button
                  variant="ghost"
                  size="icon-xs"
                  class="shrink-0"
                  :aria-label="t('chat.queue.remove', { index: index + 1 })"
                  @click="handleRemoveQueued(index)"
                >
                  <XIcon />
                </Button>
              </li>
            </ul>
          </div>

          <!-- S3 of `agent-question-bridge.md`: a pending question takes the
               composer's place, not the transcript's — the answer belongs where
               the human's hands already are. The queue keeps its strip above it:
               what waits for the next turn is still visible, and still
               removable, while the question owns the input row. -->
          <QuestionPrompt
            v-if="focusedQuestion"
            :key="focusedQuestion.id"
            v-model="answerText"
            :question="focusedQuestion"
            :position="focusedQuestionIndex + 1"
            :total="questions.length"
            :busy="answering !== null"
            :max-width="COMPOSER_MAX_WIDTH"
            @answer="handleQuestionAnswer"
            @cancel="handleCancelQuestion"
            @next="focusQuestionByOffset(1)"
            @previous="focusQuestionByOffset(-1)"
          />
          <Composer
            v-else
            v-model="prompt"
            :recent-prompts="recentPrompts"
            :next-prompt="nextPrompt"
            :next-prompt-state="nextPromptState"
            @retry-next-prompt="retryNextPrompt"
            :max-width="COMPOSER_MAX_WIDTH"
            :provider-id="providerId"
            :model-id="modelId"
            :model-name="modelName"
            :provider-models="providerModels"
            :workspace-name="workspace?.name ?? t('chat.noWorkspace')"
          :workspace-id="workspace?.id ?? null"
            :streaming="agentWorking"
            :disabled="workspace === null"
            :can-send="canSend"
            :can-queue="canQueue"
            :queued-count="queuedForSession"
            :model-disabled="modelDisabled"
            :can-stop="currentSession !== null && !stopping"
            :images="images"
            :image-input-unsupported="imageInputUnsupported"
            :pdfs="pdfs"
            :files="files"
            :intents="intents"
            :pdf-unreadable="pdfUnreadable"
            :pdf-reading="pdfReading > 0"
            :file-reading="fileReading > 0"
            :web-search-enabled="webSearchEnabled"
            :tool-endpoint-ready="toolEndpointReady"
            :browser-enabled="browserToolEnabled"
            @select-model="handleSelectModel"
            @send="handleSend"
            @queue="handleSend"
            @stop="handleStop"
            @pick-files="handlePickFiles"
            @remove-image="handleRemoveImage"
            @paste-images="handlePasteImages"
            @paste-files="handlePasteFiles"
            @drop-files="handleDropFiles"
            @remove-pdf="handleRemovePdf"
            @remove-file="handleRemoveFile"
            @toggle-intent="handleToggleIntent"
          />
        </div>
      </template>
    </ChatEmptyState>

    <!-- S2: conversation state — header, transcript, composer. -->
    <template v-else>
      <ChatHeader
        :title="workspaceName"
        :session-title="sessionHeading"
        :working="agentWorking"
        :elapsed="turnElapsedLabel"
        :context-label="contextLabel"
        :context-high="contextHigh"
        :active-provider="providerId"
        :model-label="activeModelLabel"
        :model-pair="activeModelPair"
        :exported="exportedMarkdown"
        :tools-open="toolsOpen"
        :is-dark="isDark"
        @toggle-tools="emit('toggleTools')"
        @toggle-theme="handleToggleTheme"
        @open-search="emit('openSearch')"
        @export-markdown="handleExportMarkdown"
      >
        <template #agents>
          <Button v-if="proposalWorkspace && currentSession" variant="ghost" size="icon-sm" :aria-label="t('sessionAgents.title')" :title="t('sessionAgents.title')"
            @click="editParentAgents(currentSession.workspaceId, currentSession.sessionId, activeSessionTitle)"><BotIcon /></Button>
        </template>
      </ChatHeader>

      <!-- No tab strip any more: the panel is one pane, so the `v-else` children
           are the flex items themselves and the ScrollArea keeps filling the
           height between the header and the composer. -->
      <!-- Transcript: the only scrolling region of the panel. The column is
           centred and bounded (a maximum, not a floor): the header and the
           composer still span the panel, only the conversation is held to a
           readable measure. -->
      <ScrollArea class="min-h-0 flex-1">
        <div
          ref="transcriptContent"
          class="mx-auto flex w-full flex-col gap-5 px-6 py-6"
          :style="{ maxWidth: `${CONVERSATION_TRANSCRIPT_MAX_WIDTH}px` }"
        >
          <ForkReference
            v-if="currentSession && isFork(currentSession.piSessionPath)"
            :key="currentSession.sessionId"
            :session="currentSession"
          />
          <Alert
            v-if="statusAlert"
            :variant="statusAlert.type === 'error' ? 'destructive' : 'default'"
          >
            <AlertDescription :class="statusAlertClass(statusAlert.type)">
              {{ statusAlert.text }}
            </AlertDescription>
          </Alert>

          <!-- S2: failures render inside the transcript flow, not as a
               floating toast. -->
          <div v-if="errorText" class="relative rounded-md border border-border p-3">
            <div class="flex items-center gap-1.5 pr-6">
              <span
                class="size-1.5 shrink-0 rounded-full bg-destructive"
                aria-hidden="true"
              />
              <span class="text-xs font-semibold">{{ t("chat.error.label") }}</span>
            </div>
            <p class="mt-1 text-sm text-muted-foreground">{{ errorText }}</p>
            <div class="mt-2 flex items-center justify-end gap-2">
              <Button
                v-if="hasFailedDraft"
                variant="outline"
                size="xs"
                class="mr-auto"
                :disabled="!canRestoreFailedDraft"
                :title="restoreFailedDraftHint"
                :aria-description="restoreFailedDraftHint"
                @click="restoreFailedDraft"
              >
                {{ restoreFailedDraftLabel }}
              </Button>
              <span
                class="text-[10px] font-medium tracking-wider text-muted-foreground uppercase"
              >
                {{ t("chat.error.tag") }}
              </span>
            </div>
            <Button
              variant="ghost"
              size="icon-xs"
              class="absolute top-1.5 right-1.5"
              :aria-label="t('common.dismiss')"
              @click="dismissError"
            >
              <XIcon />
            </Button>
          </div>

          <!-- S3: nothing to show yet, so the only honest status is that the
               conversation is being read. A session that already painted its
               preview never gets here. -->
          <p
            v-if="showsLoadingPlaceholder"
            class="text-sm text-muted-foreground"
          >
            {{ t("chat.loadingConversation") }}
          </p>

          <!-- L3/S4: the active session's buffer, grouped by human turn (S1 of
               `chat-turn-groups.md`): one group per human message. Assistant
               updates and the final answer separate stretches of folded work.

               Only the newest page is mounted (`turn-window.ts`); the control
               above reveals the rest, one page at a time. -->
          <OlderTurnsControl
            v-if="hasOlderTurns || hasEarlierPage(activeSessionId)"
            :count="hiddenTurnCount"
            @reveal="handleShowOlderTurns"
          />

          <TurnGroup
            v-for="group in visibleTurnGroups"
            :key="group.id"
            :turn-id="group.id"
            :task-workspace="proposalWorkspace"
            :prompt="group.prompt"
            :at="group.prompt === null ? undefined : timeLabel(group.prompt.at)"
            :question="group.question"
            :steps="group.steps"
            :tools="group.tools"
            :answer="group.answer"
            :live="group.live"
            :interruption="group.interruption"
            :live-tail="group.live ? liveTail : undefined"
            :live-message-id="group.live ? liveMessageId : null"
            :live-tools="group.liveTools"
            :show-reasoning="showReasoning"
            :show-tool-details="showToolDetails"
            :show-response-metrics="showResponseMetrics"
            :auto-expand-running-tools="false"
            :parent-session-id="currentSession?.sessionId ?? null"
            :workspace-id="workspace?.id ?? null"
            @continue="handleContinue"
          />

          <!-- S3 of `agent-question-bridge.md`: a question the agent is blocked
               on is part of the conversation while it waits, not a surface that
               appears from nowhere. It renders right after the last turn —
               which is where the newest thing a blocked turn has produced sits,
               because nothing streams after the tool call that asked — and in
               arrival order when pi asked several. Answering it swaps this
               pending card for the settled one in the very same slot: the entry
               `resolveQuestion` appends becomes the next turn group above, so the
               exchange never jumps down the transcript and never appears twice. -->
          <QuestionCard
            v-for="question in questions"
            :key="question.id"
            :question="question"
          />

          <CompactionNotice
            v-if="buffer?.compactionStatus"
            :status="buffer.compactionStatus"
            :compacting="buffer.compacting"
            :details="showResponseMetrics"
          />

          <!-- Live activity bar pinned at the bottom of the transcript while
               the agent is working (especially helpful during long tool calls,
               subagent runs, or model thinking pauses). -->
          <LiveActivityBar
            v-if="agentWorking && questions.length === 0"
            :label="liveActivityLabel"
            :elapsed="turnElapsedLabel"
            :compacting="buffer?.compacting === true"
            :show-details="showToolDetails"
            :running-tools="runningTurnTools"
            :last-completed-tool="lastCompletedTurnTool"
            :live-tail="liveTail"
            :active-subagents="activeSubagentList"
            @toggle-details="handleToggleLiveDetails"
          />
        </div>
      </ScrollArea>

      <!-- Composer, pinned under the transcript, plus the turns/steps meta. -->
      <div
        ref="composerSlot"
        class="bg-background px-5 pt-2 pb-3.5"
      >
        <!-- S3: this session's waiting prompts, directly above the composer and
             capped to three visible rows so the input never leaves the screen.
             Same stack as the empty state above. -->
        <div
          v-if="queuedList.length > 0"
          class="mx-auto mb-2.5 flex w-full flex-col overflow-hidden rounded-xl border border-border bg-card"
          :style="{ maxWidth: queueMaxWidth }"
        >
          <p class="border-b border-sidebar-border px-3 py-2 text-[11px] font-semibold text-foreground">
            {{ t("chat.queue.heading", { count: queuedList.length }) }}
          </p>
          <ul
            class="max-h-[5.5rem] overflow-y-auto p-1"
            :aria-label="t('chat.queue.list')"
          >
            <li
              v-for="(item, index) in queuedList"
              :key="`${index}-${item}`"
              class="flex items-center gap-2 rounded-md px-2 py-1 hover:bg-secondary"
            >
              <span
                class="w-4 shrink-0 text-right font-mono text-[10px] tabular-nums text-muted-foreground"
                aria-hidden="true"
              >
                {{ index + 1 }}
              </span>
              <span class="min-w-0 flex-1 truncate text-xs text-foreground">
                {{ item }}
              </span>
              <Button
                variant="ghost"
                size="icon-xs"
                class="shrink-0 text-muted-foreground hover:text-foreground"
                :aria-label="t('chat.queue.remove', { index: index + 1 })"
                @click="handleRemoveQueued(index)"
              >
                <XIcon />
              </Button>
            </li>
          </ul>
        </div>

        <!-- S3 of `agent-question-bridge.md`: the question takes the composer's
             place, and the queue keeps its strip above it — what waits for the
             next turn stays visible, and removable, while the question owns the
             input row. Same order as the empty state above. -->
        <QuestionPrompt
          v-if="focusedQuestion"
          :key="focusedQuestion.id"
          v-model="answerText"
          :question="focusedQuestion"
          :position="focusedQuestionIndex + 1"
          :total="questions.length"
          :busy="answering !== null"
          :max-width="CONVERSATION_COMPOSER_MAX_WIDTH"
          @answer="handleQuestionAnswer"
          @cancel="handleCancelQuestion"
          @next="focusQuestionByOffset(1)"
          @previous="focusQuestionByOffset(-1)"
        />
        <Composer
          v-else
          v-model="prompt"
          :recent-prompts="recentPrompts"
          :next-prompt="nextPrompt"
          :next-prompt-state="nextPromptState"
          @retry-next-prompt="retryNextPrompt"
          :max-width="CONVERSATION_COMPOSER_MAX_WIDTH"
          :provider-id="providerId"
          :model-id="modelId"
          :model-name="modelName"
          :provider-models="providerModels"
          :workspace-name="workspace?.name ?? t('chat.noWorkspace')"
          :workspace-id="workspace?.id ?? null"
          :streaming="agentWorking"
          :disabled="workspace === null"
          :can-send="canSend"
          :can-queue="canQueue"
          :queued-count="queuedForSession"
          :model-disabled="modelDisabled"
          :can-stop="currentSession !== null && !stopping"
          :images="images"
          :image-input-unsupported="imageInputUnsupported"
          :pdfs="pdfs"
          :files="files"
          :intents="intents"
          :pdf-unreadable="pdfUnreadable"
          :pdf-reading="pdfReading > 0"
          :file-reading="fileReading > 0"
          :web-search-enabled="webSearchEnabled"
          :tool-endpoint-ready="toolEndpointReady"
          :browser-enabled="browserToolEnabled"
          @select-model="handleSelectModel"
          @send="handleSend"
          @queue="handleSend"
          @stop="handleStop"
          @pick-files="handlePickFiles"
          @remove-image="handleRemoveImage"
          @paste-images="handlePasteImages"
          @paste-files="handlePasteFiles"
          @drop-files="handleDropFiles"
          @remove-pdf="handleRemovePdf"
          @remove-file="handleRemoveFile"
          @toggle-intent="handleToggleIntent"
        />
        <p class="mt-2 text-center text-xs text-muted-foreground">
          {{ t("chat.turnsAndSteps", { turns, steps }) }}
        </p>
      </div>
    </template>
  </div>
</template>
