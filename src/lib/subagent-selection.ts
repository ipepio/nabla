// Whether the read-only child view may survive a chat selection.
//
// `openSubagent` is a state of the chat column, not a separate page: it belongs to
// exactly one parent session in one workspace. Selecting that same parent leaves
// the deliberate child opening in place; selecting any other chat — in this
// workspace or another — is a navigation and must show the target conversation
// (issue #1).
export interface OpenSubagentSelection {
  /** The chat that delegated to the child on screen. */
  parentSessionId: string;
  /** The workspace that owns both the parent and the child. */
  workspaceId: number;
}

export interface SelectedChat {
  sessionId: string;
  workspaceId: number;
}

/**
 * `true` when there is no child view, or when the selected chat is the child's
 * own parent. A missing selection closes the view: the column has no chat left
 * for the child to cover.
 */
export function subagentViewSurvivesSelection(
  open: OpenSubagentSelection | null,
  selected: SelectedChat | null,
): boolean {
  if (open === null) return true;
  if (selected === null) return false;
  return (
    open.parentSessionId === selected.sessionId &&
    open.workspaceId === selected.workspaceId
  );
}
