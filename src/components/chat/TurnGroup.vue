<script setup lang="ts">
// One human turn. Progress updates and answers stay visible; consecutive
// internal steps between them share a disclosure, with failures on its header.
import { computed, defineAsyncComponent } from "vue";
import type { WorkspaceInfo } from "@/contracts/types";
import { chatProposal } from "@/components/tasks/chat-proposal";
import { WrenchIcon } from "@lucide/vue";
import { turnSections } from "./turn-sections";
import MessageBubble from "@/components/chat/MessageBubble.vue";
import QuestionCard from "@/components/chat/QuestionCard.vue";
import ReasoningBlock from "@/components/chat/ReasoningBlock.vue";
import SubagentCard from "@/components/chat/SubagentCard.vue";
import ToolChips from "@/components/chat/ToolChips.vue";
import ToolSummary from "@/components/chat/ToolSummary.vue";
import type { TurnStep } from "./turn-groups";
import type { LiveTail } from "./use-throttled-text";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import type {
  ChatMessage,
  SettledQuestion,
  ToolEntry,
  TurnInterruption,
} from "@/lib/session-store";

const TaskChatOffer = defineAsyncComponent(() => import("@/components/tasks/TaskChatOffer.vue"));
const props = defineProps<{
  taskWorkspace?: WorkspaceInfo | null;
  /** The turn's id; keys the disclosure's DOM id. */
  turnId: string;
  /** The human message that opened the turn, when it had one. */
  prompt: ChatMessage | null;
  /** `HH:MM` of the prompt, user turns only. */
  at?: string;
  /** A settled question that opens the turn, rendered as its card instead. */
  question: SettledQuestion | null;
  /** The turn's finished steps, oldest first. */
  steps: TurnStep[];
  /** Every chip of the turn, for the collapsed line. */
  tools: ToolEntry[];
  /** The turn's final answer; absent while the turn is still running. */
  answer: ChatMessage | null;
  /** The turn is being answered right now (S3). */
  live: boolean;
  /** Only the live group receives a handle to the throttled strings. */
  liveTail?: LiveTail;
  /** Id of the message the live step will flush into; keys its open state. */
  liveMessageId?: string | null;
  /** Chips of the step in progress, which no committed message owns yet. */
  liveTools?: ToolEntry[];
  /** The "show reasoning" preference: off means the blocks are not rendered. */
  showReasoning: boolean;
  /** Opt-in preference: show live bash/tool command & streaming output details. */
  showToolDetails?: boolean;
  /** Opt-in preference: show per-response duration, token counts, speed and cost. */
  showResponseMetrics?: boolean;
  /** Whether running chips auto-expand inline inside `ToolChips`. */
  autoExpandRunningTools?: boolean;
  /**
   * Open the turn's disclosure on mount. Off in a conversation (S1 of
   * `chat-turn-groups.md`: collapsed by default), on in the read-only subagent view,
   * where the work is what the human opened the view for.
   */
  initialExpanded?: boolean;
  /**
   * The chat this turn belongs to, so a `run_agent` chip can point at the child it
   * started (H4 of `odd/tasks/subagent-helpers.md`). `null` where the turn is not
   * part of a chat Nabla owns — the read-only child view, whose transcript carries
   * no chips at all.
   */
  parentSessionId?: string | null;
  /** The workspace of that chat, which every subagent query takes. */
  workspaceId?: number | null;
  /**
   * Why this turn did not end on its own (S3 of `turn-continuity.md`), or `null`
   * for a turn that ended normally. The store reads it from pi's own
   * `stopReason`, so nothing here is inferred.
   */
  interruption: TurnInterruption | null;
}>();

/** S5: the human decided to continue the turn that was cut short. */
const emit = defineEmits<{ (e: "continue"): void }>();

const sections = computed(() => turnSections(props.steps, props.answer, props.showReasoning));
const offer = computed(() => !props.live && !props.interruption && props.taskWorkspace && props.answer
  ? chatProposal(props.answer.text) : null);

/** A step's reasoning, or `null` when it streamed none: also the `v-if` test. */
function reasoningOf(step: TurnStep): string | null {
  const reasoning = step.message?.reasoning;
  return reasoning === undefined || reasoning === "" ? null : reasoning;
}

/** The live step's reasoning / chips, only while the turn is running. */
const liveReasoningText = computed(() => props.liveTail?.reasoning ?? "");
const liveDelegations = computed(() =>
  props.live ? props.tools.filter((tool) => tool.toolName === "run_agent") : [],
);
const liveChipList = computed(() =>
  props.live
    ? (props.liveTools ?? []).filter((tool) => tool.toolName !== "run_agent")
    : [],
);
const liveAnswerText = computed(() => props.liveTail?.text ?? "");

/**
 * S3/S4 of `turn-continuity.md`: the line a cut turn says about itself, or
 * `null` for a turn that ended on its own.
 *
 * Three reasons are announced, each in its own words — the human stopped it, the
 * answer ran out of room, or something failed, with pi's own explanation when it
 * sent one. `stop`, `toolUse`, `pending` and `deferred` are a normal turn and say
 * nothing, and a reason this build does not know is not guessed into a notice.
 */
const notice = computed<string | null>(() => {
  const interruption = props.interruption;
  if (interruption === null) return null;
  switch (interruption.stopReason) {
    case "aborted":
      return t("chat.turn.aborted");
    case "length":
      return t("chat.turn.length");
    case "error":
      return interruption.errorMessage === null
        ? t("chat.turn.errorUnknown")
        : t("chat.turn.error", { message: interruption.errorMessage });
    default:
      return null;
  }
});
</script>

<template>
  <div
    class="flex flex-col gap-3"
    :class="
      !live
        ? '[content-visibility:auto] [contain-intrinsic-block-size:auto_12rem]'
        : ''
    "
  >
    <!-- S1: the turn opens with what the human said. A settled question is the
         human's side of the exchange, so it opens one too, as its card. -->
    <QuestionCard v-if="question !== null" :question="question" />
    <MessageBubble
      v-else-if="prompt !== null"
      role="user"
      :text="prompt.text"
      :images="prompt.images"
      :at="at"
    />

    <template v-for="section in sections" :key="section.id">
      <MessageBubble
        v-if="section.message"
        role="assistant"
        :text="offer && section.message.id === answer?.id ? offer.body : section.message.text"
        :streaming="false"
        :metrics="section.message.metrics"
        :show-metrics="showResponseMetrics === true && section.message.id === answer?.id"
      />
      <TaskChatOffer
        v-if="offer && taskWorkspace && section.message?.id === answer?.id"
        :key="`${parentSessionId}-${section.id}-${taskWorkspace.id}`"
        :offer="offer" :workspace="taskWorkspace"
      />
      <ToolSummary
        v-if="!section.message"
        :turn-id="`${turnId}-${section.id}`"
        :label="t('chat.turn.steps', { count: section.steps.length })"
        :tools="section.tools"
        :initial-expanded="initialExpanded === true"
      >
        <div
          v-for="step in section.steps"
          :key="step.id"
          class="mb-3 flex flex-col gap-2 last:mb-0"
        >
          <!-- Reasoning first: it is what led to the chips under it. -->
          <ReasoningBlock
            v-if="showReasoning && reasoningOf(step) !== null"
            :message-id="step.id"
            :text="reasoningOf(step) ?? ''"
          />
          <ToolChips
            v-if="step.tools.length > 0"
            :tools="step.tools"
            :parent-session-id="parentSessionId ?? null"
            :workspace-id="workspaceId ?? null"
            :show-tool-details="showToolDetails === true"
          />
          <!-- A `tool` line of a recovered transcript: the muted note it has
               always been, kept next to the step it belongs to. -->
          <div
            v-for="note in step.notes"
            :key="note.id"
            class="flex items-start gap-2 text-xs text-muted-foreground"
          >
            <WrenchIcon class="mt-0.5 size-3 shrink-0" aria-hidden="true" />
            <span class="min-w-0 whitespace-pre-wrap">{{ note.text }}</span>
          </div>
        </div>
      </ToolSummary>
    </template>

    <!-- S3: the step running right now stays outside the fold — its reasoning and
         its chips are the informative moment, not folded context. All subagents
         delegated during this live turn stay visible side-by-side in one row. -->
    <template v-if="live">
      <ReasoningBlock
        v-if="showReasoning && liveReasoningText !== '' && liveMessageId"
        :message-id="liveMessageId"
        :text="liveReasoningText"
        live
      />
      <div
        v-if="liveDelegations.length > 0"
        class="no-scrollbar flex flex-nowrap items-stretch gap-2 overflow-x-auto"
      >
        <SubagentCard
          v-for="tool in liveDelegations"
          :key="tool.toolCallId"
          :tool="tool"
          :parent-session-id="parentSessionId ?? null"
          :workspace-id="workspaceId ?? null"
          :class="
            liveDelegations.length > 1
              ? 'min-w-[160px] flex-1 basis-0'
              : 'w-fit max-w-full'
          "
        />
      </div>
      <ToolChips
        v-if="liveChipList.length > 0"
        :tools="liveChipList"
        :parent-session-id="parentSessionId ?? null"
        :workspace-id="workspaceId ?? null"
        :show-tool-details="showToolDetails === true"
        :auto-expand-running="autoExpandRunningTools !== false"
      />
    </template>

    <!-- S2: the answer, above everything else the turn did. While the turn runs
         this is the tail being written; afterwards it is the committed message. -->
    <MessageBubble
      v-if="live && liveAnswerText !== ''"
      role="assistant"
      :text="liveAnswerText"
      :streaming="true"
    />

    <!-- S3/S4 of `turn-continuity.md`: the turn did not end on its own, so it
         says why, inside its own group and without alarmism. S5: the one action
         that makes sense is to continue where it stopped, which is a new turn and
         not a re-run of the prompt above. -->
    <div
      v-if="notice !== null"
      class="flex items-center justify-between gap-3 rounded-md border border-border px-3 py-2"
    >
      <p class="min-w-0 text-xs text-muted-foreground">{{ notice }}</p>
      <Button
        variant="outline"
        size="xs"
        class="shrink-0"
        @click="emit('continue')"
      >
        {{ t("chat.turn.continue") }}
      </Button>
    </div>
  </div>
</template>
