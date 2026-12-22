<script setup lang="ts">
// Read-only run inspector (phases 1–3). Reads paginated JSONL transcripts via
// `sessionHistoryPage` and verifies `requiredFile` via `taskArtifact`. Never
// calls `selectSession` or spawns a Pi child.
import { computed, onBeforeUnmount, ref, watch } from "vue";
import {
  ArrowLeftIcon,
  CheckIcon,
  CircleAlertIcon,
  ClockIcon,
  MessageSquareIcon,
  PlayIcon,
  RefreshCwIcon,
  SquareIcon,
  WrenchIcon,
} from "@lucide/vue";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  commandErrorMessage,
  sessionHistoryPage,
  taskArtifact,
} from "@/contracts/commands";
import type {
  HistoryCursor,
  TaskRun,
  TranscriptMessage,
  WorkspaceInfo,
} from "@/contracts/types";
import { useTaskI18n } from "./task-copy";
import {
  canEnterLiveRun,
  formatEpochSeconds,
  formatRunDuration,
  isRunActive,
  runStatusToneClass,
} from "./task-form";

import TaskIsolate from "./TaskIsolate.vue";

const props = defineProps<{
  workspace: WorkspaceInfo;
  run: TaskRun;
  deleted: boolean;
  busy?: boolean;
}>();

const emit = defineEmits<{
  back: [];
  enter: [run: TaskRun];
  continue: [run: TaskRun];
  runAgain: [run: TaskRun];
  end: [payload: { runId: string; cancel: boolean }];
}>();

const { locale, t } = useTaskI18n();

const messages = ref<TranscriptMessage[]>([]);
const finalAnswer = computed(() => messages.value.slice().reverse().find(m => m.role === 'assistant')?.text);
const beforeCursor = ref<HistoryCursor | null>(null);
const loadingTranscript = ref(false);
const loadingOlder = ref(false);
const transcriptError = ref<string | null>(null);

const artifactPresent = ref<boolean | null>(null);
const artifactLoading = ref(false);
const artifactError = ref<string | null>(null);

let transcriptSeq = 0;
let artifactSeq = 0;
let disposed = false;

const active = computed(() => isRunActive(props.run.status));
const canEnter = computed(() => canEnterLiveRun(props.run));
const requiredFile = computed(() => props.run.task.draft.requiredFile);

const statusClass = computed(() => runStatusToneClass(props.run.status));

async function loadLatestTranscript(): Promise<void> {
  const seq = ++transcriptSeq;
  const sessionId = props.run.sessionId;
  transcriptError.value = null;
  if (sessionId === null) {
    messages.value = [];
    beforeCursor.value = null;
    loadingTranscript.value = false;
    return;
  }
  loadingTranscript.value = true;
  try {
    const page = await sessionHistoryPage(String(sessionId), null, false);
    if (disposed || seq !== transcriptSeq) return;
    messages.value = page.messages;
    beforeCursor.value = page.before;
  } catch (cause) {
    if (disposed || seq !== transcriptSeq) return;
    transcriptError.value = commandErrorMessage(cause);
  } finally {
    if (!disposed && seq === transcriptSeq) loadingTranscript.value = false;
  }
}

async function loadOlder(): Promise<void> {
  const cursor = beforeCursor.value;
  const sessionId = props.run.sessionId;
  if (!cursor || sessionId === null || loadingOlder.value) return;
  const seq = transcriptSeq;
  loadingOlder.value = true;
  transcriptError.value = null;
  try {
    const page = await sessionHistoryPage(String(sessionId), cursor, false);
    if (disposed || seq !== transcriptSeq) return;
    messages.value = [...page.messages, ...messages.value];
    beforeCursor.value = page.before;
  } catch (cause) {
    if (disposed || seq !== transcriptSeq) return;
    transcriptError.value = commandErrorMessage(cause);
  } finally {
    if (!disposed && seq === transcriptSeq) loadingOlder.value = false;
  }
}

async function checkArtifact(): Promise<void> {
  const seq = ++artifactSeq;
  artifactError.value = null;
  if (!requiredFile.value) {
    artifactPresent.value = null;
    artifactLoading.value = false;
    return;
  }
  artifactLoading.value = true;
  try {
    const ok = await taskArtifact(props.workspace.id, props.run.id);
    if (disposed || seq !== artifactSeq) return;
    artifactPresent.value = ok;
  } catch (cause) {
    if (disposed || seq !== artifactSeq) return;
    artifactPresent.value = null;
    artifactError.value = commandErrorMessage(cause);
  } finally {
    if (!disposed && seq === artifactSeq) artifactLoading.value = false;
  }
}

watch(
  () => `${props.workspace.id}:${props.run.id}:${props.run.sessionId ?? "none"}:${props.run.status}`,
  () => {
    void loadLatestTranscript();
    void checkArtifact();
  },
  { immediate: true },
);

onBeforeUnmount(() => {
  disposed = true;
  transcriptSeq += 1;
  artifactSeq += 1;
});
</script>

<template>
  <div class="flex h-full min-h-0 flex-col">
    <header class="flex shrink-0 flex-wrap items-center gap-2 border-b border-border px-4 py-2.5">
      <Button
        type="button"
        variant="ghost"
        size="icon-sm"
        :aria-label="t('history.back')"
        @click="emit('back')"
      >
        <ArrowLeftIcon />
      </Button>

      <div class="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
        <h2 class="truncate text-sm font-semibold">{{ run.task.draft.name }}</h2>
        <Badge variant="outline" :class="statusClass">
          {{ t(`status.${run.status}`) }}
        </Badge>
        <Badge v-if="deleted" variant="secondary">{{ t("board.deleted") }}</Badge>
        <Badge v-if="!active" variant="outline" class="text-muted-foreground">
          {{ t("history.readOnly") }}
        </Badge>
      </div>

      <div class="flex flex-wrap items-center gap-1.5">
        <Button v-if="canEnter" type="button" size="xs" @click="emit('enter', run)">
          <MessageSquareIcon data-icon="inline-start" />
          {{ run.status === "waitingForUser" ? t("history.answer") : t("history.openLive") }}
        </Button>
        <Button
          v-if="active && run.task.draft.mode === 'interactive'"
          type="button"
          variant="outline"
          size="xs"
          :disabled="busy"
          @click="emit('end', { runId: run.id, cancel: false })"
        >
          <CheckIcon data-icon="inline-start" />
          {{ t("history.finish") }}
        </Button>
        <Button
          v-if="active"
          type="button"
          variant="destructive"
          size="xs"
          :disabled="busy"
          @click="emit('end', { runId: run.id, cancel: true })"
        >
          <SquareIcon data-icon="inline-start" />
          {{ t("history.cancel") }}
        </Button>
        <Button
          v-if="!deleted"
          type="button"
          variant="outline"
          size="xs"
          :disabled="busy"
          @click="emit('runAgain', run)"
        >
          <PlayIcon data-icon="inline-start" />
          {{ t("history.runAgain") }}
        </Button>
        <Button
          v-if="!active"
          type="button"
          variant="secondary"
          size="xs"
          :disabled="busy"
          :title="t('history.continueHint')"
          @click="emit('continue', run)"
        >
          <MessageSquareIcon data-icon="inline-start" />
          {{ t("history.continue") }}
        </Button>
      </div>
    </header>

    <div class="min-h-0 flex-1 space-y-4 overflow-y-auto p-4">
      <div class="flex flex-wrap items-center gap-x-4 gap-y-1 rounded-lg border border-border bg-secondary/30 px-3 py-2 text-xs text-muted-foreground">
        <span>
          {{
            t("history.meta", {
              mode: t(`mode.${run.task.draft.mode}`),
              model: `${run.task.draft.provider}/${run.task.draft.model}`,
              rev: run.task.revision,
            })
          }}
        </span>
        <span v-if="run.task.draft.access">
          {{ t(`access.${run.task.draft.access.mode}`) }} · {{ t(`approval.${run.task.draft.access.approval}`) }}
        </span>
        <span class="inline-flex items-center gap-1 tabular-nums">
          <ClockIcon class="size-3" aria-hidden="true" />
          {{
            t("history.started", {
              time: formatEpochSeconds(run.startedAt, locale),
              duration: formatRunDuration(run.startedAt, run.endedAt),
            })
          }}
        </span>
        <span>
          {{
            run.dueAt !== null
              ? t("history.triggerScheduled", { time: formatEpochSeconds(run.dueAt, locale) })
              : t("history.triggerManual")
          }}
        </span>
      </div>

      <Alert v-if="run.reason" :variant="run.status === 'failed' ? 'destructive' : 'default'">
        <CircleAlertIcon class="size-4" aria-hidden="true" />
        <AlertDescription class="text-xs">{{ run.reason }}</AlertDescription>
      </Alert>

      <section v-if="requiredFile" class="space-y-1.5 rounded-lg border border-border bg-card p-3">
        <div class="flex flex-wrap items-center justify-between gap-2">
          <div class="flex min-w-0 items-center gap-2">
            <span class="text-xs font-medium">{{ t("history.artifact") }}</span>
            <code class="truncate rounded bg-muted px-1.5 py-0.5 font-mono text-[11px]">
              {{ requiredFile }}
            </code>
          </div>
          <div class="flex items-center gap-2">
            <Badge
              v-if="artifactLoading"
              variant="secondary"
            >
              {{ t("history.artifactChecking") }}
            </Badge>
            <Badge
              v-else-if="artifactPresent === true"
              variant="outline"
              class="border-success/40 bg-success/10 text-success"
            >
              {{ t("history.artifactPresent") }}
            </Badge>
            <Badge
              v-else-if="artifactPresent === false"
              variant="destructive"
            >
              {{ t("history.artifactMissing") }}
            </Badge>
            <Button
              type="button"
              variant="ghost"
              size="xs"
              :disabled="artifactLoading"
              @click="void checkArtifact()"
            >
              <RefreshCwIcon data-icon="inline-start" />
              {{ t("history.artifactRefresh") }}
            </Button>
          </div>
        </div>
        <Alert v-if="artifactError" variant="destructive" class="py-2">
          <AlertDescription class="text-xs">{{ artifactError }}</AlertDescription>
        </Alert>
      </section>

      <section class="space-y-1.5 rounded-lg border border-border bg-card p-3">
        <h3 class="text-xs font-medium text-muted-foreground">{{ t("history.instructions") }}</h3>
        <p class="whitespace-pre-wrap text-xs text-foreground">{{ run.task.draft.instructions }}</p>
      </section>

      <TaskIsolate v-if="run.status === 'completed' && finalAnswer && !loadingTranscript"
        :run="run" :text="finalAnswer" />
      <section class="space-y-2.5">
        <div class="flex items-center justify-between gap-2">
          <h3 class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
            {{ t("history.transcript") }}
          </h3>
          <Button
            v-if="run.sessionId !== null"
            type="button"
            variant="ghost"
            size="xs"
            :disabled="loadingTranscript"
            @click="void loadLatestTranscript()"
          >
            <RefreshCwIcon data-icon="inline-start" />
            {{ t("history.transcriptRefresh") }}
          </Button>
        </div>

        <Alert v-if="transcriptError" variant="destructive">
          <AlertDescription class="text-xs">{{ transcriptError }}</AlertDescription>
        </Alert>

        <p v-if="run.sessionId === null" class="text-xs text-muted-foreground">
          {{ t("history.noSession") }}
        </p>
        <p v-else-if="loadingTranscript && messages.length === 0" class="text-xs text-muted-foreground">
          {{ t("history.loading") }}
        </p>
        <p v-else-if="messages.length === 0" class="text-xs text-muted-foreground">
          {{ t("history.empty") }}
        </p>

        <template v-else>
          <Button
            v-if="beforeCursor !== null"
            type="button"
            variant="outline"
            size="xs"
            class="w-full"
            :disabled="loadingOlder"
            @click="void loadOlder()"
          >
            {{ t("history.loadOlder") }}
          </Button>

          <ol class="space-y-2">
            <li
              v-for="(msg, index) in messages"
              :key="`${index}-${msg.role}-${msg.at ?? ''}`"
              :class="[
                'rounded-lg border p-3 text-xs',
                msg.role === 'tool'
                  ? 'border-border bg-muted/50 font-mono text-muted-foreground'
                  : msg.role === 'user'
                    ? 'border-primary/25 bg-primary/5'
                    : 'border-border bg-card',
              ]"
            >
              <div class="mb-1 flex items-center justify-between gap-2 text-[11px] text-muted-foreground">
                <span class="inline-flex items-center gap-1 font-medium text-foreground">
                  <WrenchIcon v-if="msg.role === 'tool'" class="size-3" aria-hidden="true" />
                  {{ t(`history.role.${msg.role}`) }}
                </span>
                <span class="flex items-center gap-2 tabular-nums">
                  <span v-if="msg.usage && msg.usage.totalTokens > 0">
                    {{ t("history.usage", { tokens: msg.usage.totalTokens }) }}
                  </span>
                  <span v-if="msg.at">{{ msg.at }}</span>
                </span>
              </div>
              <p class="whitespace-pre-wrap break-words leading-relaxed">{{ msg.text }}</p>
            </li>
          </ol>
        </template>
      </section>
    </div>
  </div>
</template>
