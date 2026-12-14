// Whether the right tools drawer is shown is a property of the selected chat
// (issues #2 and #3), unlike the tabs inside it, which stay workspace-scoped.
//
// `App.vue` owns the two stores: a reactive map keyed by the active session id
// and the fallback used while no chat is selected. This module owns the rule
// between them, so a writable computed reads and writes one place. A session that
// never wrote a value is closed: the drawer must not inherit an open state from
// the chat the human just left. The no-session fallback is deliberately separate —
// opening the drawer in the empty shell must not open the first chat selected
// afterwards.
//
// Pinned by `tests/tools-drawer-visibility.test.ts`.

/** The drawer's visibility for `sessionId`; a missing entry is closed. */
export function toolsDrawerVisible(
  bySession: ReadonlyMap<string, boolean>,
  sessionId: string | null,
  fallback: boolean,
): boolean {
  if (sessionId === null) return fallback;
  return bySession.get(sessionId) ?? false;
}

/**
 * Writes one visibility change. A session's entry is written here; with no
 * session the caller stores the returned fallback value instead. The `null`
 * return means "the write went to a session".
 */
export function writeToolsDrawerVisible(
  bySession: Map<string, boolean>,
  sessionId: string | null,
  open: boolean,
): boolean | null {
  if (sessionId === null) return open;
  bySession.set(sessionId, open);
  return null;
}
