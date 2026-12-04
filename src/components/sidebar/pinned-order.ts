// Pure ordering rules for pinned workspaces in the sidebar.
//
// A pinned workspace owns the slot it had when it was pinned: it does not jump
// to the top when clicked, and reordering only permutes those pinned slots.
// Unpinned rows keep their own slots (their recency order is the store's job).
// This module computes reorder operations and optimistic list updates without
// touching Vue or IPC.
import type { WorkspaceInfo } from "../../contracts/types";

export type DropPosition = "before" | "after";

/** Returns the IDs of pinned workspaces in their current display order. */
export function pinnedIdsOf(workspaces: readonly WorkspaceInfo[]): number[] {
  const ids: number[] = [];
  for (const workspace of workspaces) {
    if (workspace.pinned) ids.push(workspace.id);
  }
  return ids;
}

/**
 * Computes the next pinned ID sequence after placing `draggedId` before or
 * after `targetId`. Returns `null` when either workspace is not pinned, when
 * both refer to the same row, or when the order would not change.
 */
export function movePinnedWorkspace(
  workspaces: readonly WorkspaceInfo[],
  draggedId: number,
  targetId: number,
  position: DropPosition,
): number[] | null {
  if (draggedId === targetId) return null;
  const current = pinnedIdsOf(workspaces);
  const fromIndex = current.indexOf(draggedId);
  if (fromIndex === -1 || !current.includes(targetId)) return null;

  const remaining = current.filter((id) => id !== draggedId);
  const targetIndex = remaining.indexOf(targetId);
  if (targetIndex === -1) return null;

  const insertAt = position === "before" ? targetIndex : targetIndex + 1;
  remaining.splice(insertAt, 0, draggedId);

  if (sameOrder(current, remaining)) return null;
  return remaining;
}

/**
 * Computes the next pinned ID sequence after shifting `workspaceId` one slot
 * up or down within the pinned group. Returns `null` when the workspace is not
 * pinned or is already at the boundary.
 */
export function stepPinnedWorkspace(
  workspaces: readonly WorkspaceInfo[],
  workspaceId: number,
  direction: "up" | "down",
): number[] | null {
  const current = pinnedIdsOf(workspaces);
  const index = current.indexOf(workspaceId);
  if (index === -1) return null;

  const nextIndex = direction === "up" ? index - 1 : index + 1;
  if (nextIndex < 0 || nextIndex >= current.length) return null;

  const next = [...current];
  const [moved] = next.splice(index, 1);
  next.splice(nextIndex, 0, moved);
  return next;
}

/**
 * Produces an optimistic workspace list with the pinned rows arranged according
 * to `orderedPinnedIds`. Pinned rows are placed in the slots they already
 * occupy; unpinned rows are never moved (including the slots before and between
 * them). Omitted pinned ids keep their relative order after the listed ones.
 */
export function applyPinnedOrder(
  workspaces: readonly WorkspaceInfo[],
  orderedPinnedIds: readonly number[],
): WorkspaceInfo[] {
  const pinnedById = new Map<number, WorkspaceInfo>();
  for (const workspace of workspaces) {
    if (workspace.pinned) pinnedById.set(workspace.id, workspace);
  }

  const nextPinned: WorkspaceInfo[] = [];
  for (const id of orderedPinnedIds) {
    const workspace = pinnedById.get(id);
    if (workspace !== undefined) {
      pinnedById.delete(id);
      nextPinned.push(workspace);
    }
  }
  for (const workspace of workspaces) {
    if (pinnedById.delete(workspace.id)) {
      nextPinned.push(workspace);
    }
  }

  let pinnedIndex = 0;
  return workspaces.map((workspace, index) => {
    if (!workspace.pinned) return workspace;
    const replacement = nextPinned[pinnedIndex];
    pinnedIndex += 1;
    return { ...replacement, pinOrder: index };
  });
}

function sameOrder(a: readonly number[], b: readonly number[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}
