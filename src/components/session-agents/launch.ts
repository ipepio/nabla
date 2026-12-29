// The shell owns one dialog. Capture the clicked row, never the active chat
// after an asynchronous catalogue read or a sidebar switch.
import { shallowRef } from 'vue';

export interface ParentChat { workspaceId: number; sessionId: number; title: string | null }
export const editingParent = shallowRef<ParentChat | null>(null);

export function editParentAgents(workspaceId: number, sessionId: string | number, title: string | null) {
  editingParent.value = { workspaceId, sessionId: Number(sessionId), title };
}
