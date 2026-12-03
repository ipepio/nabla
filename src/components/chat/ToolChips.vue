<script setup lang="ts">
// The chips of one step's tool calls — the compact badges the transcript has
// always rendered (`navigate · running`, `eval · done`, a failed one in the
// destructive variant).
//
// One component, three call sites: the step running right now shows them outside
// the turn's fold, a finished step shows them inside it, and `ToolSummary`
// counts them on the collapsed line of the turn. Extracting them is what keeps
// the disclosure honest — expanding a turn reveals exactly the same markup, not a
// look-alike.
//
// H4 of `odd/tasks/subagent-helpers.md` is the one exception: a `run_agent` call is
// a delegation, not a tool step of this chat, so it renders as the helper card in
// the same position and order the chip would have taken. Everything else stays a
// chip.
import { reactive, type Component } from "vue";
import {
  CheckIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  CircleAlertIcon,
  LoaderIcon,
  TerminalIcon,
} from "@lucide/vue";
import SubagentCard from "@/components/chat/SubagentCard.vue";
import { Badge } from "@/components/ui/badge";
import { t } from "@/lib/i18n";
import type { ToolEntry } from "@/lib/session-store";

const props = withDefaults(
  defineProps<{
    /** The step's tool calls, oldest first. */
    tools: ToolEntry[];
    /** The chat that made the calls; a helper card points at its child through it. */
    parentSessionId?: string | null;
    /** The workspace of that chat. */
    workspaceId?: number | null;
    /** Opt-in setting: render live command/args and streaming output under tool chips. */
    showToolDetails?: boolean;
    /**
     * When `showToolDetails` is enabled, automatically expand running tool
     * chips inline. Disabled in ChatPanel where `LiveActivityBar` already owns
     * the live output pane so the same command is not shown twice.
     */
    autoExpandRunning?: boolean;
  }>(),
  {
    parentSessionId: null,
    workspaceId: null,
    showToolDetails: false,
    autoExpandRunning: true,
  },
);

/** Per-tool manual expand/collapse override, keyed by `toolCallId`. */
const manualExpand = reactive(new Map<string, boolean>());

function hasDetails(tool: ToolEntry): boolean {
  return Boolean(tool.input || tool.output);
}

function isExpanded(tool: ToolEntry): boolean {
  if (!hasDetails(tool)) return false;
  const override = manualExpand.get(tool.toolCallId);
  if (override !== undefined) return override;
  // Auto-open running tools when details are enabled and no external live bar
  // is already displaying them; finished tools stay compact until clicked.
  if (!props.showToolDetails || !props.autoExpandRunning) return false;
  return tool.state === "running";
}

function toggleExpanded(tool: ToolEntry): void {
  if (!hasDetails(tool)) return;
  manualExpand.set(tool.toolCallId, !isExpanded(tool));
}

/** The one tool whose call is a delegation to a child session (H2, S2). */
const SUBAGENT_RUN_TOOL = "run_agent";

function isDelegation(tool: ToolEntry): boolean {
  return tool.toolName === SUBAGENT_RUN_TOOL;
}

function toolIcon(state: ToolEntry["state"]): Component {
  switch (state) {
    case "running":
      return LoaderIcon;
    case "done":
      return CheckIcon;
    case "error":
      return CircleAlertIcon;
  }
}

function toolBadgeVariant(
  state: ToolEntry["state"],
): "secondary" | "outline" | "destructive" {
  switch (state) {
    case "running":
      return "secondary";
    case "done":
      return "outline";
    case "error":
      return "destructive";
  }
}

function toolStateLabel(state: ToolEntry["state"]): string {
  switch (state) {
    case "running":
      return t("chat.tool.running");
    case "done":
      return t("chat.tool.done");
    case "error":
      return t("chat.tool.failed");
  }
}
</script>

<template>
  <div class="flex flex-col gap-2">
    <div class="flex flex-wrap items-center gap-2">
      <template v-for="tool in tools" :key="tool.toolCallId">
        <SubagentCard
          v-if="isDelegation(tool)"
          :tool="tool"
          :parent-session-id="parentSessionId"
          :workspace-id="workspaceId"
        />
        <button
          v-else-if="hasDetails(tool)"
          type="button"
          class="inline-flex items-center rounded-md outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
          :aria-expanded="isExpanded(tool)"
          @click="toggleExpanded(tool)"
        >
          <Badge :variant="toolBadgeVariant(tool.state)" class="cursor-pointer gap-1">
            <component
              :is="toolIcon(tool.state)"
              :class="tool.state === 'running' ? 'animate-spin' : ''"
            />
            <span>{{ tool.toolName }} · {{ toolStateLabel(tool.state) }}</span>
            <ChevronDownIcon v-if="isExpanded(tool)" class="size-3 opacity-70" />
            <ChevronRightIcon v-else class="size-3 opacity-70" />
          </Badge>
        </button>
        <Badge v-else :variant="toolBadgeVariant(tool.state)">
          <component
            :is="toolIcon(tool.state)"
            :class="tool.state === 'running' ? 'animate-spin' : ''"
          />
          {{ tool.toolName }} · {{ toolStateLabel(tool.state) }}
        </Badge>
      </template>
    </div>

    <div
      v-for="tool in tools.filter((entry) => !isDelegation(entry) && isExpanded(entry))"
      :key="`${tool.toolCallId}-details`"
      :class="[
        'overflow-hidden rounded-lg border text-xs',
        tool.state === 'error'
          ? 'border-destructive/40 bg-destructive/5'
          : 'border-border bg-muted/40',
      ]"
    >
      <div
        v-if="tool.input"
        class="flex items-start gap-2 border-b border-border/60 bg-secondary/40 px-2.5 py-1.5 font-mono text-[11px] text-foreground"
      >
        <TerminalIcon
          v-if="tool.isShell"
          class="mt-0.5 size-3 shrink-0 text-muted-foreground"
          aria-hidden="true"
        />
        <span class="min-w-0 break-all whitespace-pre-wrap">{{
          tool.isShell ? `$ ${tool.input}` : `${tool.toolName}: ${tool.input}`
        }}</span>
      </div>
      <pre
        v-if="tool.output"
        :class="[
          'max-h-48 overflow-auto px-2.5 py-2 font-mono text-[11px] leading-relaxed whitespace-pre-wrap break-words',
          tool.state === 'error' ? 'text-destructive' : 'text-muted-foreground',
        ]"
      >{{ tool.output }}</pre>
      <div
        v-else-if="tool.state === 'running'"
        class="px-2.5 py-1.5 font-mono text-[11px] text-muted-foreground"
      >
        {{ t("chat.tool.runningOutput") }}
      </div>
    </div>
  </div>
</template>
