// One mounted board per (peer, workspace). Refreshes are replaceable; mutations are never retried.
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import { onRemoteEvent, remoteCall } from '@/contracts/commands';
import type { RemoteBoard, RemoteRunDetail, RemoteTask, UiAnswer } from '@/contracts/types';
import { isRunActive, newRequestId } from '../tasks/task-form';

export interface TaskPanelProps {
  peerId: string;
  workspaceId: number;
  online: boolean;
  control: boolean;
  foreground: number;
  mobile?: boolean;
}

export function useRemoteTasks(props: TaskPanelProps) {
  const { peerId, workspaceId } = props;
  const board = ref<RemoteBoard | null>(null);
  const detail = ref<RemoteRunDetail | null>(null);
  const runId = ref<string | null>(null);
  const before = ref<string | null>(null);
  const confirmation = ref<RemoteTask | null>(null);
  const busy = ref(false);
  const loading = ref(false);
  const failed = ref(false);
  const actionFailed = ref(false);
  const fresh = ref(false);
  const canAct = computed(() => props.online && props.control && !busy.value && !failed.value && (!props.mobile || fresh.value));
  let revision = 0;
  let disposed = false;
  let off: (() => void) | undefined;
  let poll: ReturnType<typeof setInterval> | undefined;
  let pending = false;

  function refresh() {
    if (!props.online || disposed || document.hidden) return;
    if (busy.value || loading.value) { pending = true; return; }
    void load();
  }

  async function load(older = false) {
    const ticket = ++revision;
    const current = runId.value;
    if (!props.online || disposed) return;
    loading.value = true;
    pending = false;
    try {
      if (current) {
        const page = older ? detail.value?.page : null;
        const next = await remoteCall(peerId, 'tasks.historyPage', {
          workspaceId, runId: current, before: page?.before ?? null,
        });
        if (ticket !== revision || disposed || next.run.id !== current) return;
        if (page) next.page.messages.push(...page.messages);
        detail.value = next;
      } else {
        const next = await remoteCall(peerId, 'tasks.list', { workspaceId, before: before.value });
        if (ticket !== revision || disposed) return;
        board.value = next;
        const chosen = confirmation.value;
        if (chosen && !next.definitions.some(d => d.id === chosen.id && d.revision === chosen.revision)) {
          confirmation.value = null;
        }
      }
      failed.value = false;
      fresh.value = true;
    } catch {
      if (ticket === revision) failed.value = true;
    } finally {
      if (ticket === revision) {
        loading.value = false;
        if (pending) refresh();
      }
    }
  }

  function navigate(id: string | null, cursor: string | null = null) {
    // Returning to the local board from a phone detail is navigation, not an RPC.
    if (busy.value || (!props.online && (id !== null || !props.mobile))) return;
    runId.value = id;
    detail.value = null;
    before.value = cursor;
    confirmation.value = null;
    actionFailed.value = false;
    void load();
  }

  async function act(op: () => Promise<unknown>) {
    if (!canAct.value || disposed) return;
    busy.value = true;
    actionFailed.value = false;
    confirmation.value = null;
    try { await op(); }
    catch { actionFailed.value = true; }
    finally { busy.value = false; if (!disposed) void load(); }
  }
  function start() {
    const task = confirmation.value;
    if (!task || task.paused) return;
    void act(async () => {
      const run = await remoteCall(peerId, 'tasks.run', {
        workspaceId, taskId: task.id, revision: task.revision, requestId: newRequestId(),
      });
      if (run.hasSession && !disposed) runId.value = run.id;
    });
  }
  function pause(task: RemoteTask) {
    void act(() => remoteCall(peerId, 'tasks.pause', { workspaceId, taskId: task.id, revision: task.revision }));
  }
  function cancel() {
    const run = detail.value?.run;
    if (run && isRunActive(run.status)) {
      void act(() => remoteCall(peerId, 'tasks.cancel', { workspaceId, runId: run.id }));
    }
  }
  function reply(answer: UiAnswer) {
    const current = detail.value;
    const requestId = current?.questions[0]?.id;
    if (current && requestId) {
      void act(() => remoteCall(peerId, 'tasks.answer', { workspaceId, runId: current.run.id, requestId, answer }));
    }
  }

  watch([() => props.online, () => props.foreground, () => props.control], () => {
    confirmation.value = null;
    fresh.value = false;
    revision++;
    loading.value = false;
    refresh();
  });
  onMounted(async () => {
    refresh();
    poll = setInterval(() => {
      if (!detail.value || isRunActive(detail.value.run.status)) refresh();
    }, 5000);
    try {
      const release = await onRemoteEvent(e => {
        const event = e.update.event;
        if (e.peerId !== peerId || (event.type !== 'resync_required' &&
            !(event.type === 'tasks_changed' && event.workspaceId === workspaceId))) return;
        if (!detail.value || isRunActive(detail.value.run.status)) refresh();
      });
      if (disposed) release(); else off = release;
    } catch { /* The same bounded poll works when live notifications are unavailable. */ }
  });
  onBeforeUnmount(() => { disposed = true; revision++; off?.(); clearInterval(poll); });
  return { board, detail, runId, before, confirmation, busy, loading, failed, actionFailed, canAct,
    refresh, load, navigate, start, pause, cancel, reply };
}
