// The board is an independent view. Only entering a live conversation changes chat selection.
import { computed, onMounted, onUnmounted, ref, shallowRef, watch, type Ref } from "vue";
import {
  commandErrorMessage, endTask, listWorkspaces, onTaskEvent, taskAttention, taskSession,
} from "@/contracts/commands";
import type { TaskRun, WorkspaceInfo } from "@/contracts/types";
import { activeSessionId, clearSession, ensureSessionEvents, selectSession } from "@/lib/session-store";
import { isRunActive } from "./task-form";
import { applyEvent } from "@/lib/session/events";

export function useTaskNavigation(active: Ref<WorkspaceInfo | null>) {
  const board = shallowRef<WorkspaceInfo | null>(null);
  const live = ref<Record<string, TaskRun>>({});
  const error = ref<string | null>(null);
  const current = computed(() => live.value[activeSessionId.value ?? ""] ?? null);
  const waiting = computed(() => {
    const counts: Record<number, number> = {};
    for (const run of Object.values(live.value)) {
      if (run.status !== "waitingForUser") continue;
      const id = run.task.workspaceId;
      counts[id] = (counts[id] ?? 0) + 1;
    }
    return counts;
  });
  let revision = 0;
  let disposed = false;
  let unsubscribe: (() => void) | undefined;

  function open(workspace: WorkspaceInfo | null) {
    revision++;
    error.value = null;
    board.value = workspace;
  }

  watch(activeSessionId, id => { if (id && board.value) open(null); });

  async function enter(run: TaskRun) {
    if (!isRunActive(run.status) || run.sessionId === null) return;
    const ticket = ++revision;
    const source = activeSessionId.value;
    try {
      const [row, spaces] = await Promise.all([
        taskSession(run.task.workspaceId, run.id), listWorkspaces(), ensureSessionEvents(),
      ]);
      if (disposed || ticket !== revision || source !== activeSessionId.value) return;
      const workspace = spaces.find(w => w.id === row.workspaceId && w.path === run.task.workspacePath);
      if (!workspace || row.id !== run.sessionId) return;
      live.value[String(row.id)] = run;
      open(null);
      active.value = workspace;
      await selectSession(row, { taskInstructions: run.task.draft.instructions });
    } catch (cause) {
      if (ticket === revision) error.value = commandErrorMessage(cause);
    }
  }

  function update(run: TaskRun) {
    const key = String(run.sessionId);
    if (run.sessionId === null) return;
    if (!isRunActive(run.status)) {
      delete live.value[key];
      if (activeSessionId.value === key) {
        clearSession();
        open(active.value);
      }
      return;
    }
    const fresh = !live.value[key];
    live.value[key] = run;
    // A scheduled interactive run requests presentation. Assisted runs only badge the workspace.
    const fromScheduler = run.requestId.startsWith("due-") || run.requestId.startsWith("watch-") || run.requestId.startsWith("after-");
    if (fresh && run.task.draft.mode === "interactive" && fromScheduler) {
      void enter(run);
    }
  }

  async function finish(cancel: boolean) {
    const run = current.value;
    if (!run) return;
    error.value = null;
    try { await endTask(run.task.workspaceId, run.id, cancel); }
    catch (cause) { error.value = commandErrorMessage(cause); }
  }

  onMounted(async () => {
    try {
      await ensureSessionEvents();
      // Subscribe before restoring. Never replace a newer live event with a stale snapshot.
      const changed = new Set<string>();
      let restoring = true;
      const stop = await onTaskEvent(run => {
        if (restoring) changed.add(run.id);
        update(run);
      });
      if (disposed) { stop(); return; }
      unsubscribe = stop;
      const snapshot = await taskAttention();
      restoring = false;
      if (disposed) return;
      for (const [run, questions] of snapshot) {
        if (changed.has(run.id) || run.sessionId === null) continue;
        for (const event of questions) applyEvent(String(run.sessionId), event);
        update(run);
      }
    } catch (cause) { error.value = commandErrorMessage(cause); }
  });
  onUnmounted(() => { disposed = true; unsubscribe?.(); });
  return { board, current, waiting, error, open, enter, finish };
}
