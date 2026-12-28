// PTYs outlive tab switches. Only the dock can answer which one is selected;
// only a mounted terminal can say when its subscription and shell are ready.
//
// Terminal requests are resolved in ONE drawer entry: the calling session's
// drawer (a background agent reads or writes its own PTYs without stealing the
// visible drawer or touching another session's terminal), or the active drawer
// for an unattributed call.
import { nextTick, shallowReactive, watch } from "vue";
import type { TerminalTargetReply, TerminalTargetRequest, WorkspaceInfo } from "@/contracts/types";
import {
  activateTabInDock,
  activeDockKey,
  dockForSession,
  focusedPaneIn,
  focusPaneInDock,
  openTool,
  tabPanes,
  type DrawerDock,
} from "./dock";

interface Binding {
  // undefined while mounting, null when the PTY exited or could not start.
  session: string | null | undefined;
  focus: () => void;
}
const mounted = shallowReactive(new Map<string, Binding>());

export function bindTerminal(id: string, focus: () => void) {
  const binding = shallowReactive<Binding>({ session: undefined, focus });
  mounted.set(id, binding);
  return {
    set(session: Binding["session"]) { binding.session = session; },
    dispose() { if (mounted.get(id) === binding) mounted.delete(id); },
  };
}

function workspacePtys(dock: DrawerDock) {
  return dock.tabs.flatMap((tab) => tabPanes(tab).flatMap((pane) => {
    const sessionId = mounted.get(pane.id)?.session;
    return sessionId ? [{ sessionId, tabId: tab.id, paneId: pane.id }] : [];
  }));
}

function snapshot(dock: DrawerDock | undefined, sessionId: string | null): TerminalTargetReply {
  return {
    sessionId,
    workspaceSessions: dock ? workspacePtys(dock).map(p => p.sessionId) : [],
  };
}

// A fresh tab may still be importing xterm. Wait for that specific pane,
// including early exit handling, not a timer that guesses when it has opened.
function waitForShell(id: string, valid: () => boolean, timeout: number) {
  const initial = mounted.get(id);
  function read() {
    const current = mounted.get(id);
    if (!valid() || (initial && current !== initial)) return null;
    return current?.session;
  }
  const ready = read();
  if (ready !== undefined) return Promise.resolve(ready);
  return new Promise<string | null>(resolve => {
    const finish = (value: string | null) => {
      clearTimeout(timer);
      stop();
      resolve(value);
    };
    const timer = setTimeout(() => finish(null), timeout);
    const stop = watch(read, value => {
      if (value !== undefined) finish(value);
    }, { flush: "post" });
  });
}

export async function resolveTerminal(
  request: Pick<TerminalTargetRequest, "intent" | "sessionId"> &
    Partial<Pick<TerminalTargetRequest, "drawerSessionId" | "workspace">>,
  workspace: WorkspaceInfo | null,
  enabled: readonly string[],
  reveal: () => void,
  stillVisible: () => boolean,
  timeout = 6000,
): Promise<TerminalTargetReply | null> {
  const { intent, sessionId } = request;
  const drawerSessionId = request.drawerSessionId ?? null;
  const attributed = typeof drawerSessionId === "string" && drawerSessionId !== "";
  const requestWorkspace = attributed ? request.workspace : undefined;
  const targetWorkspace = requestWorkspace ?? workspace;
  if (!targetWorkspace?.path || !enabled.includes("terminal")) {
    // A background list still answers validly with no terminals.
    if (intent === "list" && attributed && enabled.includes("terminal")) {
      return { sessionId: null, workspaceSessions: [] };
    }
    return null;
  }

  let dock = dockForSession(attributed ? drawerSessionId : null, targetWorkspace);
  const canCreateBackground =
    intent === "open" || (intent === "write" && !sessionId);
  if (attributed && dock === undefined && canCreateBackground) {
    // Opening or writing to a terminal for a background session prepares its
    // own drawer pane; the host mounts it hidden, so its PTY starts without
    // stealing the screen.
    openTool("terminal", targetWorkspace, enabled, drawerSessionId);
    dock = dockForSession(drawerSessionId, targetWorkspace);
  }
  if (attributed && dock === undefined) {
    if (intent === "list") return { sessionId: null, workspaceSessions: [] };
    return null;
  }

  const onScreen = !attributed || dock?.key === activeDockKey.value;
  const activeDock = dock;
  const known = sessionId && activeDock
    ? workspacePtys(activeDock).find(p => p.sessionId === sessionId)
    : undefined;
  if (sessionId && !known) return null;
  const active = activeDock ? focusedPaneIn(activeDock, "terminal") : undefined;
  const current = active && mounted.get(active.id)?.session;
  if (intent === "list") return snapshot(activeDock, current ?? null);
  if (intent === "read") return snapshot(activeDock, sessionId ?? current ?? null);
  if (intent === "write" && sessionId && current !== sessionId) return null;

  if (onScreen) reveal();
  if (intent === "open" && known && activeDock) {
    activateTabInDock(activeDock, known.tabId);
    focusPaneInDock(activeDock, known.paneId);
  } else if (!active || current === null) {
    if (!openTool("terminal", targetWorkspace, enabled, attributed ? drawerSessionId : undefined)) {
      return null;
    }
  }
  const pane = activeDock ? focusedPaneIn(activeDock, "terminal") : undefined;
  if (!pane || !activeDock) return null;
  const stillThere = () => {
    if (onScreen) return stillVisible() && activeDockKey.value === activeDock.key;
    return dockForSession(drawerSessionId, targetWorkspace)?.key === activeDock.key;
  };
  const valid = () => stillThere() && focusedPaneIn(activeDock, "terminal")?.id === pane.id;
  await nextTick();
  const id = await waitForShell(pane.id, valid, timeout);
  const binding = mounted.get(pane.id);
  if (!id || !valid() || binding?.session !== id || (sessionId && sessionId !== id)) return null;
  if (onScreen) binding.focus();
  return snapshot(activeDock, id);
}
