<script setup lang="ts">
// Live activity banner pinned at the bottom of the transcript while the agent
// is working. Shows the current phase (`Running bash…`, `Thinking…`,
// `Waiting for model…`, etc.), an elapsed timer, and a one-click toggle to
// inspect live command/tool output, live reasoning, or the step that just
// finished while waiting for the next model response.
import { computed, nextTick, ref, watch } from "vue";
import {
  BotIcon,
  CheckIcon,
  ChevronDownIcon,
  ChevronUpIcon,
  CircleAlertIcon,
  LoaderCircleIcon,
  TerminalIcon,
  WrenchIcon,
} from "@lucide/vue";
import { t } from "@/lib/i18n";
import type { ToolEntry } from "@/lib/session-store";

export interface ActiveSubagentSummary {
  name: string;
  agent: string;
  status: string;
}

const props = defineProps<{
  /** Short status line ("Running bash…", "Waiting for model…", etc.). */
  label: string;
  /** Formatted elapsed time (`MM:SS`) for the active agent run. */
  elapsed: string | null;
  /** Whether the expandable live details panel is open (synced with Settings). */
  showDetails: boolean;
  /** Tool calls currently executing in the active turn. */
  runningTools: ToolEntry[];
  /** Most recent finished tool call in the active turn, for between-step context. */
  lastCompletedTool: ToolEntry | null;
  /** Live reasoning text currently streaming for the active step. */
  streamingReasoning: string;
  /** Live assistant answer text currently streaming. */
  streamingText: string;
  /** Active child subagents spawned by this session. */
  activeSubagents: ActiveSubagentSummary[];
}>();

const emit = defineEmits<{
  (e: "toggleDetails"): void;
}>();

const reasoningBox = ref<HTMLPreElement | null>(null);
const outputBoxes = ref<HTMLPreElement[]>([]);

function cleanToolName(name: string): string {
  return name.replace(/^mcp__[^_]+__/, "");
}

function toolHeader(tool: ToolEntry): string {
  const clean = cleanToolName(tool.toolName);
  if (!tool.input) return clean;
  return tool.isShell ? `$ ${tool.input}` : `${clean}: ${tool.input}`;
}

/**
 * Compact one-line summary shown inside the header when details are collapsed
 * and a shell command or tool argument is actively running.
 */
const inlinePreview = computed<string | null>(() => {
  if (props.showDetails) return null;
  const active = props.runningTools[props.runningTools.length - 1];
  if (!active?.input) return null;
  return active.isShell ? `$ ${active.input}` : active.input;
});

/** Whether there is meaningful detail to display in the expanded drawer. */
const hasDetailContent = computed<boolean>(() => {
  if (props.runningTools.length > 0) return true;
  if (props.activeSubagents.length > 0) return true;
  if (props.streamingReasoning !== "" && props.streamingText === "") return true;
  // While writing the final response, the answer bubble itself is streaming
  // right above this bar, so no extra waiting box is needed.
  if (props.streamingText !== "") return false;
  return true;
});

// Keep live reasoning and live tool output scrolled to their latest lines.
watch(
  () => [props.showDetails, props.streamingReasoning] as const,
  ([visible]) => {
    if (!visible) return;
    void nextTick(() => {
      const el = reasoningBox.value;
      if (el) el.scrollTop = el.scrollHeight;
    });
  },
);

watch(
  () =>
    [
      props.showDetails,
      props.runningTools.map((tool) => tool.output ?? "").join("\n"),
    ] as const,
  ([visible]) => {
    if (!visible) return;
    void nextTick(() => {
      for (const el of outputBoxes.value) {
        if (el) el.scrollTop = el.scrollHeight;
      }
    });
  },
);
</script>

<template>
  <div
    role="status"
    aria-live="polite"
    class="overflow-hidden rounded-xl border border-primary/25 bg-primary/5 text-xs text-foreground"
  >
    <div class="flex items-center gap-2.5 px-3.5 py-2.5">
      <LoaderCircleIcon
        class="size-3.5 shrink-0 animate-spin text-primary"
        aria-hidden="true"
      />
      <div class="flex min-w-0 flex-1 items-baseline gap-2 overflow-hidden">
        <span class="shrink-0 font-medium">
          {{ label }}
        </span>
        <span
          v-if="inlinePreview"
          class="min-w-0 truncate font-mono text-[11px] text-muted-foreground"
        >
          {{ inlinePreview }}
        </span>
      </div>

      <button
        type="button"
        class="inline-flex shrink-0 items-center gap-1 rounded-md px-1.5 py-0.5 text-[11px] text-muted-foreground transition-colors hover:bg-primary/10 hover:text-foreground"
        :aria-expanded="showDetails"
        @click="emit('toggleDetails')"
      >
        <span>
          {{
            showDetails
              ? t("chat.activity.hideDetails")
              : t("chat.activity.showDetails")
          }}
        </span>
        <ChevronUpIcon v-if="showDetails" class="size-3" aria-hidden="true" />
        <ChevronDownIcon v-else class="size-3" aria-hidden="true" />
      </button>

      <span
        v-if="elapsed"
        class="shrink-0 font-mono text-[11px] tabular-nums text-muted-foreground"
      >
        {{ elapsed }}
      </span>
    </div>

    <div
      v-if="showDetails && hasDetailContent"
      class="flex flex-col gap-2 border-t border-primary/15 bg-background/60 px-3 py-2.5"
    >
      <!-- Active subagents -->
      <div
        v-if="activeSubagents.length > 0"
        class="no-scrollbar flex flex-nowrap items-center gap-1.5 overflow-x-auto"
      >
        <div
          v-for="child in activeSubagents"
          :key="`${child.agent}-${child.name}`"
          class="flex items-center gap-2 rounded-md border border-border/70 bg-muted/30 px-2.5 py-1.5 text-[11px]"
          :class="activeSubagents.length > 1 ? 'min-w-[150px] flex-1 basis-0' : 'w-full'"
        >
          <BotIcon
            class="size-3.5 shrink-0 text-primary"
            aria-hidden="true"
          />
          <span class="min-w-0 flex-1 truncate font-medium text-foreground">
            {{ child.agent.trim() || child.name }}
          </span>
          <span class="shrink-0 font-mono text-[10px] text-muted-foreground">
            {{ child.status }}
          </span>
        </div>
      </div>

      <!-- Running tool commands + streaming output -->
      <div
        v-for="tool in runningTools"
        :key="tool.toolCallId"
        class="overflow-hidden rounded-lg border border-border bg-muted/40"
      >
        <div
          class="flex items-start gap-2 border-b border-border/60 bg-secondary/40 px-2.5 py-1.5 font-mono text-[11px] text-foreground"
        >
          <TerminalIcon
            v-if="tool.isShell"
            class="mt-0.5 size-3 shrink-0 text-muted-foreground"
            aria-hidden="true"
          />
          <WrenchIcon
            v-else
            class="mt-0.5 size-3 shrink-0 text-muted-foreground"
            aria-hidden="true"
          />
          <span class="min-w-0 break-all whitespace-pre-wrap">
            {{ toolHeader(tool) }}
          </span>
        </div>
        <pre
          v-if="tool.output"
          ref="outputBoxes"
          class="max-h-44 overflow-auto overscroll-contain px-2.5 py-2 font-mono text-[11px] leading-relaxed whitespace-pre-wrap break-words text-muted-foreground"
        >{{ tool.output }}</pre>
        <div
          v-else
          class="px-2.5 py-1.5 font-mono text-[11px] text-muted-foreground"
        >
          {{ t("chat.tool.runningOutput") }}
        </div>
      </div>

      <!-- Live model reasoning while thinking -->
      <pre
        v-if="runningTools.length === 0 && streamingReasoning !== '' && streamingText === ''"
        ref="reasoningBox"
        class="max-h-40 overflow-auto overscroll-contain rounded-lg border border-border/70 bg-muted/30 px-2.5 py-2 font-mono text-[11px] leading-relaxed whitespace-pre-wrap break-words text-muted-foreground"
      >{{ streamingReasoning }}</pre>

      <!-- Waiting for model between steps (or before the first token) -->
      <div
        v-else-if="runningTools.length === 0 && activeSubagents.length === 0 && streamingText === ''"
        class="flex flex-col gap-1.5 text-[11px] text-muted-foreground"
      >
        <div
          v-if="lastCompletedTool !== null"
          class="flex items-start gap-2 rounded-lg border border-border/70 bg-muted/30 px-2.5 py-1.5"
        >
          <CircleAlertIcon
            v-if="lastCompletedTool.state === 'error'"
            class="mt-0.5 size-3.5 shrink-0 text-destructive"
            aria-hidden="true"
          />
          <CheckIcon
            v-else
            class="mt-0.5 size-3.5 shrink-0 text-muted-foreground"
            aria-hidden="true"
          />
          <div class="min-w-0 flex-1">
            <span class="font-medium text-foreground">
              {{ t("chat.activity.lastStep") }}
            </span>
            <span class="ml-1.5 font-mono break-all">
              {{ toolHeader(lastCompletedTool) }}
            </span>
          </div>
        </div>
        <p class="px-0.5 text-[11px] text-muted-foreground">
          {{ t("chat.activity.waitingHint") }}
        </p>
      </div>
    </div>
  </div>
</template>
