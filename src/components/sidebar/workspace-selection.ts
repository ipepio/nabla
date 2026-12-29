import { ref } from 'vue';
import type { SessionSummary, WorkspaceInfo } from '@/contracts/types';
import { activeSession, liveIds, selectSession } from '@/lib/session-store';

interface SelectionOwner {
  current: () => number | null;
  /** Emits the workspace synchronously; recency and sorting finish in the background. */
  focus: (workspace: WorkspaceInfo) => void;
  rows: (id: number) => SessionSummary[];
  request: (id: number) => void;
}

/** Bridge the interval before the sidebar knows which session owns a workspace.
 * Once the row is known selectSession binds its buffer in the same Vue tick.
 * History loading and process reuse remain entirely in the session store. */
export function createWorkspaceSelection(owner: SelectionOwner) {
  const openingWorkspaceId = ref<number | null>(null);

  function cancel() {
    openingWorkspaceId.value = null;
  }

  function live(rows: SessionSummary[]) {
    return rows.find(row => liveIds.value.includes(String(row.id)));
  }

  function open(workspace: WorkspaceInfo, explicit?: SessionSummary) {
    const id = workspace.id;
    if (explicit && explicit.workspaceId !== id) return;
    cancel();
    if (id !== owner.current()) owner.focus(workspace);
    if (explicit) {
      void selectSession(explicit);
      return;
    }
    if (activeSession.value?.workspaceId === id) return;
    // Never auto-spawn a stopped session from a stale cached row. For that
    // fallback, wait for the newest index, not for touch_workspace.
    const cached = live(owner.rows(id));
    if (cached) {
      void selectSession(cached);
      return;
    }
    openingWorkspaceId.value = id;
    owner.request(id);
  }

  /** Only the winning request can bind a row. A failed read is not proof
   * of an empty workspace: leave this selection pending for retry or polling. */
  function loaded(id: number, rows: SessionSummary[] | null) {
    if (openingWorkspaceId.value !== id || rows === null) return;
    cancel();
    if (owner.current() !== id || activeSession.value?.workspaceId === id) return;
    const row = live(rows) ?? rows[0];
    if (row?.workspaceId === id) void selectSession(row);
  }

  function retrySessionLookup() {
    const id = openingWorkspaceId.value;
    if (id !== null && id === owner.current()) owner.request(id);
  }

  return { openingWorkspaceId, open, loaded, cancel, retrySessionLookup };
}
