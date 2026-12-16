// PTYs outlive tab switches. Only the dock can answer which one is selected;
// only a mounted terminal can say when its subscription and shell are ready.
import { nextTick, shallowReactive, watch } from "vue";
import type { TerminalTargetReply, TerminalTargetRequest, WorkspaceInfo } from "@/contracts/types";
import { activateTab, activeTab, activeWorkspaceKey, applyDock, focusedId, focusPane, openTool, tabPanes, tabs } from "./dock";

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

function selected() {
  return tabPanes(activeTab()).find(p => p.id === focusedId.value && p.toolId === "terminal");
}

function workspacePtys() {
  return tabs.value.flatMap(tab => tabPanes(tab).flatMap(pane => {
    const sessionId = mounted.get(pane.id)?.session;
    return sessionId ? [{ sessionId, tabId: tab.id, paneId: pane.id }] : [];
  }));
}

function snapshot(sessionId: string | null): TerminalTargetReply {
  return { sessionId, workspaceSessions: workspacePtys().map(p => p.sessionId) };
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
  request: Pick<TerminalTargetRequest, "intent" | "sessionId">,
  workspace: WorkspaceInfo | null,
  enabled: readonly string[],
  reveal: () => void,
  stillVisible: () => boolean,
  timeout = 6000,
): Promise<TerminalTargetReply | null> {
  if (!workspace?.path || !enabled.includes("terminal")) return null;
  applyDock(workspace, enabled);
  const { intent, sessionId } = request;
  const known = sessionId ? workspacePtys().find(p => p.sessionId === sessionId) : undefined;
  if (sessionId && !known) return null;
  const active = selected();
  const current = active && mounted.get(active.id)?.session;
  if (intent === "list") return snapshot(current ?? null);
  if (intent === "read") return snapshot(sessionId ?? current ?? null);
  if (intent === "write" && sessionId && current !== sessionId) return null;

  reveal();
  if (intent === "open" && known) {
    activateTab(known.tabId);
    focusPane(known.paneId);
  } else if (!active || current === null) {
    if (!openTool("terminal", workspace, enabled)) return null;
  }
  const pane = selected();
  if (!pane) return null;
  const valid = () => stillVisible() && activeWorkspaceKey.value === workspace.path && selected()?.id === pane.id;
  await nextTick();
  const id = await waitForShell(pane.id, valid, timeout);
  const binding = mounted.get(pane.id);
  if (!id || !valid() || binding?.session !== id || (sessionId && sessionId !== id)) return null;
  binding.focus();
  return snapshot(id);
}
