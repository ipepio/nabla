import { onMounted, onUnmounted, ref, shallowRef } from 'vue';
import {
  commandErrorMessage, listPendingRequests, onRequestReview, onRequestsChanged,
  reviewSession, takeRequestReview,
} from '@/contracts/commands';
import type { PendingRequest, WorkspaceInfo } from '@/contracts/types';
import { activeSessionId, ensureSessionEvents, selectSession } from '@/lib/session-store';
import { applyEvent } from '@/lib/session/events';
import { focusRequest } from '@/lib/session/question-focus';
import { locale } from '@/lib/i18n';

// A notification and a manual inbox click use exactly the same path. Resolving
// the opaque ticket is a host read, never a request to spawn or approve.
export function createRequestInbox(selectWorkspace: (workspace: WorkspaceInfo) => void) {
  const open = ref(false);
  const items = shallowRef<PendingRequest[]>([]);
  const busy = ref<string | null>(null);
  const error = ref<string | null>(null);
  let latestList = 0;
  let latestClick = 0;
  let disposed = false;
  const stops: Array<() => void> = [];

  async function refresh() {
    const revision = ++latestList;
    try {
      const rows = await listPendingRequests();
      if (!disposed && revision === latestList) items.value = rows;
    } catch (cause) {
      if (!disposed && revision === latestList) error.value = commandErrorMessage(cause);
    }
  }

  function show(next = true) {
    latestClick++;
    busy.value = null;
    error.value = null;
    open.value = next;
    if (next) void refresh();
  }

  async function review(ticket: string) {
    const revision = ++latestClick;
    const source = activeSessionId.value;
    busy.value = ticket;
    error.value = null;
    try {
      await ensureSessionEvents();
      if (disposed || revision !== latestClick) return;
      const target = await reviewSession(ticket);
      if (disposed || revision !== latestClick || source !== activeSessionId.value) return;
      if (!target || target.session.workspaceId !== target.workspace.id) {
        open.value = true;
        error.value = locale.value === 'es' ? 'Esta solicitud ya no está pendiente.' : 'This request is no longer pending.';
        void refresh();
        return;
      }
      const { session, workspace, question } = target;
      const id = String(session.id);
      // A remounted webview may not have seen the original frame. applyEvent
      // deduplicates by request ID within the session.
      applyEvent(id, question);
      open.value = false;
      selectWorkspace(workspace);
      const attaching = selectSession(session, { taskInstructions: null });
      focusRequest(id, question.id);
      await attaching;
    } catch (cause) {
      if (!disposed && revision === latestClick) {
        open.value = true;
        error.value = commandErrorMessage(cause);
      }
    } finally {
      if (revision === latestClick) busy.value = null;
    }
  }

  async function consume() {
    try {
      const ticket = await takeRequestReview();
      if (disposed || ticket === null) return;
      if (ticket === '') show(); else await review(ticket);
    } catch (cause) {
      if (!disposed) { error.value = commandErrorMessage(cause); open.value = true; }
    }
  }

  async function start() {
    for (const attach of [() => onRequestsChanged(() => void refresh()), () => onRequestReview(() => void consume())]) {
      try {
        const stop = await attach();
        if (disposed) { stop(); return; }
        stops.push(stop);
      } catch (cause) { error.value = commandErrorMessage(cause); }
    }
    await Promise.all([refresh(), consume()]);
  }

  function stop() {
    disposed = true;
    for (const unsub of stops.splice(0)) unsub();
  }
  return { open, items, busy, error, refresh, show, review, start, stop };
}

export function useRequestInbox(selectWorkspace: (workspace: WorkspaceInfo) => void) {
  const controller = createRequestInbox(selectWorkspace);
  onMounted(() => void controller.start());
  onUnmounted(controller.stop);
  return controller;
}
