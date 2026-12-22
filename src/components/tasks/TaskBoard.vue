<script setup lang="ts">
// Workspace Tasks board (phases 1–3). Polls `listTasks` every ~4s with stale
// response guards, renders due items, definitions and run history (including
// deleted definitions), and emits `enter` only for live sessions.
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import {
  ClockIcon,
  MessageSquareIcon,
  PauseIcon,
  PencilIcon,
  PlayIcon,
  PlusIcon,
  RefreshCwIcon,
  Trash2Icon,
  XIcon,
} from "@lucide/vue";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import {
  commandErrorMessage,
  deleteTask,
  dismissTask,
  endTask,
  listTasks,
  pauseTask,
  runTask,
  suspendTasks,
} from "@/contracts/commands";
import type {
  TaskDefinition,
  TaskDraft,
  TaskRun,
  TaskSnapshot,
  WorkspaceInfo,
} from "@/contracts/types";
import TaskEditor from "./TaskEditor.vue";
import TaskHistory from "./TaskHistory.vue";
import { useTaskI18n, type TaskCopyKey } from "./task-copy";
import {
  canEnterLiveRun,
  formatEpochSeconds,
  formatRunDuration,
  isDefinitionDeleted,
  isRunActive,
  latestRunByTask,
  newRequestId,
  runStatusToneClass,
  shouldEnterOnStart,
  sortRunsNewestFirst,
} from "./task-form";

const props = defineProps<{
  workspace: WorkspaceInfo;
  initialDraft?: TaskDraft | null;
}>();

const emit = defineEmits<{
  close: [];
  enter: [run: TaskRun];
  continue: [run: TaskRun];
}>();

const { locale, t } = useTaskI18n();
const POLL_MS = 4000;

const snapshot = ref<TaskSnapshot | null>(null);
const loading = ref(true);
const refreshing = ref(false);
const error = ref<string | null>(null);
const notice = ref<string | null>(null);
const busyKey = ref<string | null>(null);
const activeTab = ref<"tasks" | "history">("tasks");
const selectedRunId = ref<string | null>(null);
const confirmDeleteId = ref<string | null>(null);
const pendingInteractiveRunId = ref<string | null>(null);

const editorOpen = ref(false);
const editingDef = ref<TaskDefinition | null>(null);
const draftSeed = ref<TaskDraft | null>(null);

let loadSeq = 0;
let pollTimer: ReturnType<typeof setInterval> | null = null;
let noticeTimer: ReturnType<typeof setTimeout> | null = null;
let disposed = false;

const definitions = computed(() => snapshot.value?.definitions ?? []);
const sortedRuns = computed(() => sortRunsNewestFirst(snapshot.value?.runs ?? []));
const latestByTask = computed(() => latestRunByTask(sortedRuns.value));

const definitionRows = computed(() =>
  definitions.value.map((def) => {
    const nextAt = snapshot.value?.next[def.id];
    return {
      def,
      nextAt: nextAt === undefined ? null : nextAt,
      latest: latestByTask.value.get(def.id) ?? null,
    };
  }),
);

const waitingRuns = computed(() =>
  sortedRuns.value.filter((run) => run.status === "waitingForUser" && run.sessionId !== null),
);

const dueItems = computed(() => {
  const snap = snapshot.value;
  if (!snap) return [];
  return snap.definitions
    .filter((def) => Object.prototype.hasOwnProperty.call(snap.due, def.id))
    .map((def) => ({ def, dueAt: snap.due[def.id] }))
    .sort((a, b) => a.dueAt - b.dueAt);
});

const selectedRun = computed<TaskRun | null>(() => {
  if (!selectedRunId.value) return null;
  return sortedRuns.value.find((run) => run.id === selectedRunId.value) ?? null;
});

function showNotice(key: TaskCopyKey): void {
  notice.value = t(key);
  if (noticeTimer !== null) clearTimeout(noticeTimer);
  noticeTimer = setTimeout(() => {
    noticeTimer = null;
    notice.value = null;
  }, 3500);
}

async function fetchSnapshot(silent = false): Promise<void> {
  const seq = ++loadSeq;
  const workspaceId = props.workspace.id;
  if (!silent) refreshing.value = true;
  try {
    const next = await listTasks(workspaceId);
    if (disposed || seq !== loadSeq || props.workspace.id !== workspaceId) return;
    snapshot.value = next;
    error.value = null;
    if (pendingInteractiveRunId.value !== null) {
      const pending = next.runs.find((r) => r.id === pendingInteractiveRunId.value);
      if (pending && shouldEnterOnStart(pending)) {
        pendingInteractiveRunId.value = null;
        emit("enter", pending);
      } else if (pending && !isRunActive(pending.status)) {
        pendingInteractiveRunId.value = null;
      }
    }
  } catch (cause) {
    if (disposed || seq !== loadSeq || props.workspace.id !== workspaceId) return;
    error.value = commandErrorMessage(cause);
  } finally {
    if (!disposed && seq === loadSeq) {
      loading.value = false;
      refreshing.value = false;
    }
  }
}

async function withBusy(key: string, action: () => Promise<void>): Promise<void> {
  if (busyKey.value !== null) return;
  busyKey.value = key;
  error.value = null;
  try {
    await action();
  } catch (cause) {
    error.value = commandErrorMessage(cause);
  } finally {
    busyKey.value = null;
  }
}

function openNewTask(seed: TaskDraft | null = null): void {
  editingDef.value = null;
  draftSeed.value = seed;
  editorOpen.value = true;
}

function openEditTask(def: TaskDefinition): void {
  editingDef.value = def;
  draftSeed.value = null;
  editorOpen.value = true;
}

function handleEditorOpenChange(next: boolean): void {
  editorOpen.value = next;
  if (!next) {
    editingDef.value = null;
    draftSeed.value = null;
  }
}

async function handleSaved(): Promise<void> {
  showNotice("board.notice.saved");
  await fetchSnapshot(true);
}

function handleRun(def: TaskDefinition, dueAt: number | null): void {
  void withBusy(`run:${def.id}`, async () => {
    const run = await runTask(props.workspace.id, def.id, def.revision, newRequestId(), dueAt);
    showNotice("board.notice.started");
    if (shouldEnterOnStart(run)) {
      pendingInteractiveRunId.value = null;
      emit("enter", run);
      await fetchSnapshot(true);
      return;
    }
    if (run.task.draft.mode === "interactive" && isRunActive(run.status)) {
      pendingInteractiveRunId.value = run.id;
    }
    await fetchSnapshot(true);
  });
}

function handleDismiss(def: TaskDefinition, dueAt: number): void {
  void withBusy(`dismiss:${def.id}`, async () => {
    await dismissTask(props.workspace.id, def.id, dueAt);
    showNotice("board.notice.dismissed");
    await fetchSnapshot(true);
  });
}

function handleTogglePause(def: TaskDefinition): void {
  void withBusy(`pause:${def.id}`, async () => {
    await pauseTask(props.workspace.id, def.id, def.revision, !def.paused);
    showNotice(def.paused ? "board.notice.resumed" : "board.notice.paused");
    await fetchSnapshot(true);
  });
}

function handleDelete(def: TaskDefinition): void {
  void withBusy(`delete:${def.id}`, async () => {
    await deleteTask(props.workspace.id, def.id, def.revision);
    confirmDeleteId.value = null;
    showNotice("board.notice.deleted");
    await fetchSnapshot(true);
  });
}

function handleSuspendToggle(): void {
  const next = !(snapshot.value?.suspended ?? false);
  void withBusy("suspend", async () => {
    await suspendTasks(next);
    showNotice(next ? "board.notice.suspendedOn" : "board.notice.suspendedOff");
    await fetchSnapshot(true);
  });
}

function handleEndRun(payload: { runId: string; cancel: boolean }): void {
  void withBusy(`end:${payload.runId}`, async () => {
    await endTask(props.workspace.id, payload.runId, payload.cancel);
    showNotice("board.notice.ended");
    await fetchSnapshot(true);
  });
}

function handleRunAgain(run: TaskRun): void {
  const liveDef = definitions.value.find((d) => d.id === run.task.id);
  if (liveDef) handleRun(liveDef, null);
}

watch(
  () => props.workspace.id,
  () => {
    snapshot.value = null;
    loading.value = true;
    error.value = null;
    selectedRunId.value = null;
    confirmDeleteId.value = null;
    pendingInteractiveRunId.value = null;
    void fetchSnapshot();
  },
  { immediate: true },
);

watch(
  () => props.initialDraft,
  (draft) => {
    if (draft) openNewTask(draft);
  },
  { immediate: true },
);

onMounted(() => {
  pollTimer = setInterval(() => {
    void fetchSnapshot(true);
  }, POLL_MS);
});

onBeforeUnmount(() => {
  disposed = true;
  loadSeq += 1;
  if (pollTimer !== null) clearInterval(pollTimer);
  if (noticeTimer !== null) clearTimeout(noticeTimer);
});
</script>

<template>
  <div class="flex h-full min-h-0 flex-col bg-background text-foreground">
    <TaskHistory
      v-if="selectedRun"
      :workspace="workspace"
      :run="selectedRun"
      :deleted="isDefinitionDeleted(selectedRun, definitions)"
      :busy="busyKey !== null"
      @back="selectedRunId = null"
      @enter="emit('enter', $event)"
      @continue="emit('continue', $event)"
      @run-again="handleRunAgain"
      @end="handleEndRun"
    />

    <template v-else>
      <header class="flex shrink-0 items-center justify-between gap-2 border-b border-border px-4 py-2.5">
        <div class="min-w-0">
          <h1 class="truncate text-sm font-semibold">{{ t("board.title") }}</h1>
          <p class="truncate text-[11px] text-muted-foreground">{{ workspace.name }}</p>
        </div>

        <div class="flex shrink-0 items-center gap-1.5">
          <Button
            type="button"
            variant="outline"
            size="xs"
            :disabled="busyKey !== null || snapshot === null"
            @click="handleSuspendToggle"
          >
            <PauseIcon v-if="!snapshot?.suspended" data-icon="inline-start" />
            <PlayIcon v-else data-icon="inline-start" />
            {{ snapshot?.suspended ? t("board.resumeAll") : t("board.suspend") }}
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            :aria-label="t('board.refresh')"
            :disabled="refreshing"
            @click="void fetchSnapshot()"
          >
            <RefreshCwIcon :class="refreshing ? 'animate-spin' : ''" />
          </Button>
          <Button type="button" size="xs" @click="openNewTask()">
            <PlusIcon data-icon="inline-start" />
            {{ t("board.new") }}
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            :aria-label="t('board.close')"
            @click="emit('close')"
          >
            <XIcon />
          </Button>
        </div>
      </header>

      <div class="min-h-0 flex-1 space-y-3 overflow-y-auto p-4">
        <slot name="extras" />

        <Alert v-if="snapshot?.suspended" class="border-warning/40 bg-warning/10">
          <AlertDescription class="flex items-center justify-between gap-2 text-xs">
            <span>{{ t("board.suspended") }}</span>
            <Button type="button" variant="outline" size="xs" :disabled="busyKey !== null" @click="handleSuspendToggle">
              {{ t("board.resumeAll") }}
            </Button>
          </AlertDescription>
        </Alert>

        <Alert v-if="error" variant="destructive">
          <AlertDescription class="flex items-center justify-between gap-2 text-xs">
            <span class="min-w-0">{{ error }}</span>
            <Button type="button" variant="outline" size="xs" @click="void fetchSnapshot()">
              {{ t("board.retry") }}
            </Button>
          </AlertDescription>
        </Alert>

        <p
          v-if="notice"
          role="status"
          aria-live="polite"
          class="rounded-md border border-primary/30 bg-primary/10 px-3 py-1.5 text-xs text-foreground"
        >
          {{ notice }}
        </p>

        <section v-if="waitingRuns.length > 0" class="space-y-1.5 rounded-lg border border-warning/40 bg-warning/10 p-3">
          <h2 class="text-xs font-semibold">{{ t("board.attention.title") }}</h2>
          <div
            v-for="run in waitingRuns"
            :key="run.id"
            class="flex items-center justify-between gap-2 text-xs"
          >
            <span class="min-w-0 truncate font-medium">{{ run.task.draft.name }}</span>
            <Button type="button" size="xs" @click="emit('enter', run)">
              <MessageSquareIcon data-icon="inline-start" />
              {{ t("board.attention.open") }}
            </Button>
          </div>
        </section>

        <section v-if="dueItems.length > 0" class="space-y-2 rounded-lg border border-primary/30 bg-card p-3">
          <h2 class="text-xs font-semibold">{{ t("board.due.title", { count: dueItems.length }) }}</h2>
          <ul class="space-y-1.5">
            <li
              v-for="item in dueItems"
              :key="`${item.def.id}-${item.dueAt}`"
              class="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border px-2.5 py-1.5 text-xs"
            >
              <div class="min-w-0">
                <p class="truncate font-medium">{{ item.def.draft.name }}</p>
                <p class="text-[11px] text-muted-foreground tabular-nums">
                  {{ t("board.due.at", { time: formatEpochSeconds(item.dueAt, locale, item.def.draft.schedule?.zone) }) }}
                </p>
              </div>
              <div class="flex items-center gap-1.5">
                <Button type="button" size="xs" :disabled="busyKey !== null" @click="handleRun(item.def, item.dueAt)">
                  <PlayIcon data-icon="inline-start" />
                  {{ t("board.due.start") }}
                </Button>
                <Button type="button" variant="ghost" size="xs" :disabled="busyKey !== null" @click="handleDismiss(item.def, item.dueAt)">
                  {{ t("board.due.dismiss") }}
                </Button>
              </div>
            </li>
          </ul>
        </section>

        <Tabs
          :model-value="activeTab"
          class="space-y-3"
          @update:model-value="activeTab = $event === 'history' ? 'history' : 'tasks'"
        >
          <TabsList>
            <TabsTrigger value="tasks">
              {{ t("board.tab.tasks", { count: definitions.length }) }}
            </TabsTrigger>
            <TabsTrigger value="history">
              {{ t("board.tab.history", { count: sortedRuns.length }) }}
            </TabsTrigger>
          </TabsList>

          <TabsContent value="tasks" class="space-y-2">
            <p v-if="loading" class="py-4 text-xs text-muted-foreground">{{ t("board.loading") }}</p>
            <div v-else-if="definitions.length === 0" class="rounded-lg border border-dashed border-border p-6 text-center">
              <p class="text-sm font-medium">{{ t("board.empty.tasks") }}</p>
              <p class="mt-1 text-xs text-muted-foreground">{{ t("board.empty.tasksHint") }}</p>
              <Button type="button" size="sm" class="mt-3" @click="openNewTask()">
                <PlusIcon data-icon="inline-start" />
                {{ t("board.new") }}
              </Button>
            </div>

            <ul v-else class="space-y-2">
              <li
                v-for="row in definitionRows"
                :key="row.def.id"
                class="space-y-2 rounded-lg border border-border bg-card p-3"
              >
                <div class="flex flex-wrap items-start justify-between gap-2">
                  <div class="min-w-0 space-y-1">
                    <div class="flex flex-wrap items-center gap-1.5">
                      <span class="truncate text-sm font-medium">{{ row.def.draft.name }}</span>
                      <Badge variant="outline">{{ t(`mode.${row.def.draft.mode}`) }}</Badge>
                      <Badge :variant="row.def.draft.automatic ? 'default' : 'secondary'">
                        {{ row.def.draft.automatic ? t("board.automatic") : t("board.manualOnly") }}
                      </Badge>
                      <Badge v-if="row.def.paused" variant="secondary">{{ t("board.paused") }}</Badge>
                    </div>
                    <div class="flex flex-wrap items-center gap-x-3 gap-y-0.5 text-[11px] text-muted-foreground">
                      <span v-if="row.nextAt !== null" class="inline-flex items-center gap-1 tabular-nums">
                        <ClockIcon class="size-3" aria-hidden="true" />
                        {{ t("board.next", { time: formatEpochSeconds(row.nextAt, locale, row.def.draft.schedule?.zone) }) }}
                      </span>
                      <button
                        v-if="row.latest"
                        type="button"
                        class="underline-offset-2 hover:text-foreground hover:underline"
                        @click="selectedRunId = row.latest.id"
                      >
                        {{ t("board.lastRun", { status: t(`status.${row.latest.status}`) }) }}
                      </button>
                    </div>
                  </div>

                  <div class="flex flex-wrap items-center gap-1">
                    <Button
                      v-if="row.latest && canEnterLiveRun(row.latest)"
                      type="button"
                      variant="secondary"
                      size="xs"
                      @click="emit('enter', row.latest)"
                    >
                      <MessageSquareIcon data-icon="inline-start" />
                      {{ t("board.action.openChat") }}
                    </Button>
                    <Button type="button" size="xs" :disabled="busyKey !== null" @click="handleRun(row.def, null)">
                      <PlayIcon data-icon="inline-start" />
                      {{ t("board.action.run") }}
                    </Button>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-xs"
                      :aria-label="row.def.paused ? t('board.action.resume') : t('board.action.pause')"
                      :disabled="busyKey !== null"
                      @click="handleTogglePause(row.def)"
                    >
                      <PlayIcon v-if="row.def.paused" />
                      <PauseIcon v-else />
                    </Button>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-xs"
                      :aria-label="t('board.action.edit')"
                      :disabled="busyKey !== null"
                      @click="openEditTask(row.def)"
                    >
                      <PencilIcon />
                    </Button>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-xs"
                      :aria-label="t('board.action.delete')"
                      :disabled="busyKey !== null"
                      @click="confirmDeleteId = confirmDeleteId === row.def.id ? null : row.def.id"
                    >
                      <Trash2Icon />
                    </Button>
                  </div>
                </div>

                <div
                  v-if="confirmDeleteId === row.def.id"
                  class="flex flex-wrap items-center justify-between gap-2 rounded-md border border-destructive/30 bg-destructive/10 px-2.5 py-1.5 text-xs"
                >
                  <span class="text-muted-foreground">{{ t("board.deleteHint") }}</span>
                  <div class="flex items-center gap-1.5">
                    <Button type="button" variant="ghost" size="xs" @click="confirmDeleteId = null">
                      {{ t("board.action.cancel") }}
                    </Button>
                    <Button type="button" variant="destructive" size="xs" :disabled="busyKey !== null" @click="handleDelete(row.def)">
                      {{ t("board.action.confirmDelete") }}
                    </Button>
                  </div>
                </div>
              </li>
            </ul>
          </TabsContent>

          <TabsContent value="history" class="space-y-2">
            <p v-if="loading" class="py-4 text-xs text-muted-foreground">{{ t("board.loading") }}</p>
            <p v-else-if="sortedRuns.length === 0" class="py-4 text-xs text-muted-foreground">
              {{ t("board.empty.history") }}
            </p>
            <ul v-else class="space-y-1.5">
              <li
                v-for="run in sortedRuns"
                :key="run.id"
                class="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border bg-card px-3 py-2 text-xs"
              >
                <div class="min-w-0 space-y-0.5">
                  <div class="flex flex-wrap items-center gap-1.5">
                    <span class="truncate font-medium">{{ run.task.draft.name }}</span>
                    <Badge variant="outline" :class="runStatusToneClass(run.status)">
                      {{ t(`status.${run.status}`) }}
                    </Badge>
                    <Badge v-if="isDefinitionDeleted(run, definitions)" variant="secondary">
                      {{ t("board.deleted") }}
                    </Badge>
                  </div>
                  <p class="truncate text-[11px] text-muted-foreground tabular-nums">
                    {{ formatEpochSeconds(run.startedAt, locale) }} · {{ formatRunDuration(run.startedAt, run.endedAt) }}
                    <span v-if="run.reason"> · {{ run.reason }}</span>
                  </p>
                </div>
                <div class="flex items-center gap-1.5">
                  <Button
                    v-if="canEnterLiveRun(run)"
                    type="button"
                    size="xs"
                    @click="emit('enter', run)"
                  >
                    {{ t("board.action.openChat") }}
                  </Button>
                  <Button type="button" variant="outline" size="xs" @click="selectedRunId = run.id">
                    {{ t("board.action.inspect") }}
                  </Button>
                </div>
              </li>
            </ul>
          </TabsContent>
        </Tabs>
      </div>
    </template>

    <TaskEditor
      :open="editorOpen"
      :workspace="workspace"
      :editing="editingDef"
      :initial-draft="draftSeed"
      @update:open="handleEditorOpenChange"
      @saved="void handleSaved()"
    />
  </div>
</template>
