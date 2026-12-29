<script setup lang="ts">
// App shell (spec S1): a fixed left drawer and a central area that splits into
// the chat and an empty right viewport (S6).
//
// The drawer owns the workspace and settings data; this component owns only the
// active selection, so ChatPanel receives one workspace instead of the list.
import { computed, defineAsyncComponent, nextTick, onBeforeUnmount, onMounted, provide, reactive, ref, watch } from "vue";
import { PanelRightCloseIcon, RotateCcwIcon } from "@lucide/vue";
import AppContextMenu from "./components/AppContextMenu.vue";
import AppSidebar from "./components/AppSidebar.vue";
import ChatPanel from "./components/ChatPanel.vue";
import { editingParent } from './components/session-agents/launch';
import { REMOTE_DRAWER, useRemoteDrawer } from './components/remote/desktop-drawer';
import WhatsNewDialog from "./components/WhatsNewDialog.vue";
import ResizableAside from "./components/ResizableAside.vue";
import ToolTabs from "./components/tools/ToolTabs.vue";
import {
  applyDock,
  openDirectoryInDrawer,
  openDocumentInDrawer,
  openDrawer,
  openFileInDrawer,
  openTool,
  requestBrowserView,
  tabById,
  tabPanes,
} from "./components/tools/dock";
import { Button } from "./components/ui/button";
import { SidebarInset, SidebarProvider } from "./components/ui/sidebar";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "./components/ui/tooltip";
import {
  docCreateTemp,
  fsResolveEntry,
  subscribeDocOpen,
  subscribeDrawerOpenTool,
  subscribeTerminalTarget,
  replyTerminalTarget,
  subscribeEmbedNeedView,
} from "./contracts/commands";
import type {
  AgentDrawerTarget,
  SessionSummary,
  TerminalTargetRequest,
  WorkspaceInfo,
} from "./contracts/types";
import { resolveTerminal } from "./components/tools/terminal-target";
import { setWebviewZoom } from "./contracts/window";
import { getAppVersion } from "./contracts/app";
import { locale, t } from "./lib/i18n";
import { useTaskNavigation } from "./components/tasks/use-task-navigation";
import { useRequestInbox } from "./components/requests/use-request-inbox";
import { pendingOpenFileRequest } from "./lib/open-file-request";
import { markVersionSeen, whatsNewToShow } from "./lib/whats-new";
import { enabledTools, isToolEnabled, showChatPreviews } from "./lib/preferences";
import { activeSession, selectSession } from "./lib/session-store";
import {
  toolsDrawerVisible,
  writeToolsDrawerVisible,
} from "./lib/tools-drawer-visibility";
import {
  applyDocumentZoom,
  createZoomController,
  detectPlatform,
  zoomAction,
} from "./lib/zoom";

const CommandPalette = defineAsyncComponent(
  () => import("./components/CommandPalette.vue"),
);

const SessionAgentsDialog = defineAsyncComponent(() => import('./components/session-agents/SessionAgentsDialog.vue'));
const RemoteConversation = defineAsyncComponent(() => import('./components/remote/RemoteConversation.vue'));
const remote = useRemoteDrawer();
provide(REMOTE_DRAWER, remote);
const remoteActive = remote.active;

const sidebarRef = ref<{
  openingWorkspaceId: number | null;
  lookupFailed: boolean;
  retrySessionLookup: () => void;
  openSettings: () => void;
  handleNewSession: () => Promise<void>;
} | null>(null);
const paletteOpen = ref(false);
const paletteLoaded = ref(false);
const whatsNewOpen = ref(false);
const whatsNewVersion = ref("");

function openPalette(): void {
  paletteLoaded.value = true;
  paletteOpen.value = true;
}

function handlePaletteSelectWorkspace(workspace: WorkspaceInfo): void {
  remote.leave();
  showTasks(null);
  activeWorkspace.value = workspace;
}

async function handlePaletteSelectSession(payload: {
  workspace: WorkspaceInfo;
  session: SessionSummary;
}): Promise<void> {
  remote.leave();
  showTasks(null);
  activeWorkspace.value = payload.workspace;
  await selectSession(payload.session);
}

const activeWorkspace = ref<WorkspaceInfo | null>(null);
const TaskWorkspace = defineAsyncComponent(() => import("./components/tasks/TaskWorkspace.vue"));
const { board, current: taskRun, waiting, error: taskError, open: showTasks, enter, finish } =
  useTaskNavigation(activeWorkspace);
watch(remoteActive, selected => { if (selected) showTasks(null); });
const RequestCenter = defineAsyncComponent(() => import("./components/requests/RequestCenter.vue"));
const { open: inboxOpen, items: pendingRequests, show: showInbox, busy: inboxBusy,
  error: inboxError, review } = useRequestInbox(workspace => {
  paletteOpen.value = false;
  // Reveal the question without marking unread release notes as seen.
  whatsNewOpen.value = false;
  remote.leave();
  showTasks(null);
  activeWorkspace.value = workspace;
});
// Right tools drawer (S6): visibility follows the selected chat (issues #2/#3),
// and the tabs inside it are keyed to that same session in `dock.ts`, so an
// agent's drawer calls land in its own chat's drawer. A chat that never wrote a
// value is closed, so opening it in one chat never covers another. The
// no-session fallback is separate on purpose: opening the drawer in the empty
// shell must not make the first chat selected afterwards start open. Every write
// goes through this writable computed, including the template's assignments.
//
// `toolsLoaded` stays app-wide: it defers mounting `ResizableAside` and
// `ToolTabs` until the drawer first opens in any chat, and `v-show` keeps them
// mounted afterwards so collapsing preserves Terminal PTYs and Browser views.
const toolsOpenBySession = reactive(new Map<string, boolean>());
const toolsOpenWithoutSession = ref(false);
// The sidebar can change workspaces before selecting its next chat.
const drawerSessionId = computed(() => {
  const session = activeSession.value;
  return session && session.workspaceId === activeWorkspace.value?.id
    ? session.sessionId
    : null;
});
const toolsOpen = computed<boolean>({
  // Park the local dock, including native browser views. A remote chat never
  // borrows a local session id or its terminals, files and document actions.
  get: () => !remoteActive.value &&
    toolsDrawerVisible(
      toolsOpenBySession,
      drawerSessionId.value,
      toolsOpenWithoutSession.value,
    ),
  set: (open) => {
    const fallback = writeToolsDrawerVisible(
      toolsOpenBySession,
      drawerSessionId.value,
      open,
    );
    if (fallback !== null) toolsOpenWithoutSession.value = fallback;
  },
});
const toolsLoaded = ref(false);
watch(
  toolsOpen,
  (open) => {
    if (open) toolsLoaded.value = true;
  },
  { immediate: true },
);

/** Who an agent drawer event belongs to: a known session or the visible fallback. */
type DrawerTarget = AgentDrawerTarget;

/** Whether an agent event addresses the drawer currently on screen. */
function isActiveDrawerTarget(target: DrawerTarget): boolean {
  return !remoteActive.value && (target.sessionId === null || target.sessionId === drawerSessionId.value);
}

// The dock follows the selected chat's own drawer. Applying it here (not only
// in the mounted host) keeps active-dock writes correct even before the drawer
// has ever been opened and mounted.
watch(
  [
    () => activeWorkspace.value?.path ?? null,
    () => drawerSessionId.value,
    () => enabledTools.value.join(","),
  ],
  () => {
    applyDock(activeWorkspace.value, enabledTools.value, drawerSessionId.value);
  },
  { immediate: true },
);

const workspaceRoot = computed(() => activeWorkspace.value?.path ?? '');
provide('artifactRoot', workspaceRoot);

/**
 * S3 of `odd/tasks/chat-artifact-previews.md`: a click on an artifact in the chat
 * opens it in the drawer's Files pane, and does nothing else.
 *
 * The drawer is shown (`toolsOpen`), but the tool strip is never hidden and no
 * pane is stolen: `openFileInDrawer` reuses or creates a Files pane and points it
 * at the file. The refusals are deliberate and cheap — the preference off, a root
 * that is not the active workspace, and any path that is not a plain POSIX
 * relative path (an absolute path, a `\`, or a `.`/`..`/empty segment) never reach
 * the dock. Windows separators are rejected on purpose (S4): this is a security
 * boundary, not a formatting one.
 */
function openArtifact(root: string, rel: string) {
  if (remoteActive.value || !showChatPreviews.value) return;
  if (root === "" || root !== workspaceRoot.value) return;
  if (rel.includes("\\")) return;
  const segments = rel.split("/");
  if (segments.some((s) => s === "" || s === "." || s === "..")) return;
  // A disabled tool has nowhere to open the file, so the drawer must not move at
  // all: revealing an empty strip for a click that did nothing is worse than
  // ignoring the click (S3).
  if (!isToolEnabled("files")) return;
  const tabId = openFileInDrawer(
    root,
    rel,
    activeWorkspace.value,
    enabledTools.value,
  );
  // Opening the drawer is the RESULT of the dock accepting the request, never a
  // side effect of asking.
  if (tabId !== null) toolsOpen.value = true;
}
provide('openArtifact', openArtifact);

/**
 * S1 of `odd/tasks/drawer-responsiveness-oauth.md`: opening the drawer is the
 * whole gesture. The dock seeds one EMPTY tab on that open, so the human lands on
 * the tool chooser instead of having to press `+` and then pick a tool.
 *
 * The seed belongs to the OPEN, not to the drawer's reconcile: a human who closes
 * the last tab while the drawer is on screen keeps an empty drawer, and a
 * workspace or settings change that lands afterwards does not put a tab back. The
 * tabs that do exist are untouched, so collapsing and reopening keeps the tab
 * that was active (`dock.ts`).
 */
function toggleDrawer(): void {
  if (remoteActive.value) return;
  toolsOpen.value = !toolsOpen.value;
  if (toolsOpen.value) {
    openDrawer(activeWorkspace.value, enabledTools.value, drawerSessionId.value);
  }
}

// When the drawer is already open and the user switches to another workspace,
// restore that workspace's tabs (or seed a fresh chooser tab if it has none yet).
watch(
  () => activeWorkspace.value?.path ?? null,
  () => {
    if (toolsOpen.value) {
      openDrawer(activeWorkspace.value, enabledTools.value, drawerSessionId.value);
    }
  },
);

/**
 * `auto-open-pane.md` (S1, S2, S5): a browser tool needs a view and there is
 * none, so the app opens the pane itself and the agent's call goes through.
 *
 * This handler is the only place that can do it: `toolsOpen` is local to this
 * component, and the rect the view is created with is measured by the pane, never
 * by Rust (S3). Opening AND focusing (S2) is deliberate — the human sees what the
 * agent is doing.
 */
async function openBrowserPane(
  target: DrawerTarget = { sessionId: null, workspace: null },
): Promise<void> {
  // S5: the drawer's tools are the human's switches, and Browser is off by
  // default. Nothing is enabled from behind the counter: the tool answers its
  // honest "no view" error instead, which names this very cause.
  if (!isToolEnabled("browser")) return;

  if (isActiveDrawerTarget(target)) {
    toolsOpen.value = true;
    // Let the drawer become visible BEFORE building the tab: the pane measures its
    // own rect on mount, and an element that is still hidden measures nothing.
    await nextTick();

    // Pass `target.sessionId` explicitly so a chat switch during `nextTick()`
    // still lands the browser tab in the calling session's drawer.
    const workspace = target.workspace ?? activeWorkspace.value;
    const tabId = openTool(
      "browser",
      workspace,
      enabledTools.value,
      target.sessionId ?? undefined,
    );
    if (
      tabId !== null &&
      target.sessionId !== null &&
      !isActiveDrawerTarget(target)
    ) {
      const pane = tabPanes(tabById(tabId)).find(
        (instance) => instance.toolId === "browser",
      );
      if (pane !== undefined) requestBrowserView(pane.id);
      toolsOpenBySession.set(target.sessionId, true);
    }
    return;
  }

  // Background session: prepare ITS drawer, never the visible one. The pane is
  // mounted parked (`v-show`) and creates a hidden 1x1 view so the agent can
  // drive it; switching to that chat later places and shows the same view.
  if (target.sessionId === null || target.workspace === null) return;
  toolsLoaded.value = true;
  const tabId = openTool(
    "browser",
    target.workspace,
    enabledTools.value,
    target.sessionId,
  );
  if (tabId === null) return;
  const pane = tabPanes(tabById(tabId)).find((instance) => instance.toolId === "browser");
  if (pane !== undefined) requestBrowserView(pane.id);
  toolsOpenBySession.set(target.sessionId, true);
}

/** Auto-opens the right drawer on the Document tool when an agent opens/exports a doc. */
async function openDocumentPane(
  path: string,
  target: DrawerTarget = { sessionId: null, workspace: null },
): Promise<void> {
  if (!isToolEnabled("document")) return;
  if (isActiveDrawerTarget(target)) {
    toolsOpen.value = true;
    await nextTick();
    openDocumentInDrawer(
      path,
      target.workspace ?? activeWorkspace.value,
      enabledTools.value,
      target.sessionId ?? undefined,
    );
    if (target.sessionId !== null && !isActiveDrawerTarget(target)) {
      toolsOpenBySession.set(target.sessionId, true);
    }
    return;
  }
  // A background session's document lands in its own drawer, without touching
  // the drawer the human is looking at.
  if (target.sessionId === null || target.workspace === null) return;
  toolsLoaded.value = true;
  openDocumentInDrawer(path, target.workspace, enabledTools.value, target.sessionId);
  toolsOpenBySession.set(target.sessionId, true);
}

/** Opens a clicked file/folder path in the right Files drawer (opening the drawer if closed). */
async function openPathInFilesDrawer(
  candidate: string,
  rootOverride?: string | null,
): Promise<void> {
  if (remoteActive.value || !isToolEnabled("files")) return;
  const workspaceId = activeWorkspace.value?.id;
  const sessionId = drawerSessionId.value;
  const rootPath = rootOverride || activeWorkspace.value?.path || "";
  if (rootPath === "") return;
  try {
    const resolved = await fsResolveEntry(rootPath, candidate);
    // Do not open the drawer on a different chat while the path is resolving.
    if (activeWorkspace.value?.id !== workspaceId || drawerSessionId.value !== sessionId) return;
    const tabId =
      resolved.kind === "dir"
        ? openDirectoryInDrawer(
            rootPath,
            resolved.relPath,
            activeWorkspace.value,
            enabledTools.value,
          )
        : openFileInDrawer(
            rootPath,
            resolved.relPath,
            activeWorkspace.value,
            enabledTools.value,
          );
    if (tabId !== null) toolsOpen.value = true;
  } catch {
    // Non-existent or out-of-workspace path: stay quiet instead of opening a blank drawer.
  }
}

watch(pendingOpenFileRequest, (req) => {
  if (req === null) return;
  pendingOpenFileRequest.value = null;
  void openPathInFilesDrawer(req.path, req.rootPath);
});

/** Auto-opens/focuses any enabled tool tab in the right drawer on agent request. */
async function openDrawerTool(
  tool: string,
  path?: string | null,
  target: DrawerTarget = { sessionId: null, workspace: null },
): Promise<void> {
  if (tool === "document") {
    await openDocumentPane(path ?? "", target);
    return;
  }
  if (tool === "browser") {
    await openBrowserPane(target);
    return;
  }
  if (tool === "files") {
    if (!isToolEnabled(tool)) return;
    if (isActiveDrawerTarget(target)) {
      toolsOpen.value = true;
      await nextTick();
      openTool(
        tool,
        target.workspace ?? activeWorkspace.value,
        enabledTools.value,
        target.sessionId ?? undefined,
      );
      if (target.sessionId !== null && !isActiveDrawerTarget(target)) {
        toolsOpenBySession.set(target.sessionId, true);
      }
      return;
    }
    if (target.sessionId === null || target.workspace === null) return;
    toolsLoaded.value = true;
    openTool(tool, target.workspace, enabledTools.value, target.sessionId);
    toolsOpenBySession.set(target.sessionId, true);
  }
}

async function routeTerminal(request: TerminalTargetRequest): Promise<void> {
  const workspace = activeWorkspace.value;
  const chat = drawerSessionId.value;
  const isBackground =
    request.drawerSessionId !== null && request.drawerSessionId !== chat;
  if (isBackground) {
    // A background session may need its terminal pane mounted to answer.
    toolsLoaded.value = true;
  }
  const reply = await resolveTerminal(
    request, workspace, enabledTools.value,
    () => { toolsOpen.value = true; },
    () => !disposed && toolsOpen.value && !paletteOpen.value && isToolEnabled("terminal") &&
      activeWorkspace.value?.id === workspace?.id && drawerSessionId.value === chat,
  ).catch(() => null);
  if (
    isBackground &&
    request.drawerSessionId !== null &&
    reply?.sessionId &&
    (request.intent === "open" || request.intent === "write")
  ) {
    toolsOpenBySession.set(request.drawerSessionId, true);
  }
  await replyTerminalTarget(request.requestId, reply).catch(() => false);
}

/** Creates a transparent scratch `.md` doc and opens it in the right drawer. */
async function handleNewDocument(): Promise<void> {
  if (remoteActive.value || !isToolEnabled("document")) return;
  try {
    const tempPath = await docCreateTemp();
    await openDocumentPane(tempPath);
  } catch {
    await openDocumentPane("");
  }
}

/** The `embed-need-view` and `doc-open` unsubscribes, once the listeners are up. */
let unsubscribeNeedView: (() => void) | null = null;
let unsubscribeDocOpen: (() => void) | null = null;
let unsubscribeDrawerOpenTool: (() => void) | null = null;
let unsubscribeTerminalTarget: (() => void) | null = null;
/** Set on unmount: a subscribe that answers afterwards releases itself. */
let disposed = false;

/**
 * Zoom (`⌘`/`Ctrl` `+`, `-`, `0`; the whole policy is `src/lib/zoom.ts`).
 *
 * The listener is document-level and lives in the shell because zoom is not a
 * panel's concern: whichever pane has focus — the composer, a terminal, a dialog
 * — the chord is the app's. The platform is read once, from the webview's user
 * agent: macOS takes `⌘`, Windows and Linux take `Ctrl`.
 *
 * The native port is the main webview's page zoom; the document-level fallback is
 * only reached when that refuses (a plain browser during `vite dev`, or a build
 * without it). A chord we do not own is never `preventDefault`ed, so typing
 * `=` or `-` stays typing.
 */
const zoomPlatform = detectPlatform(navigator.userAgent, navigator.platform);
const zoom = createZoomController({
  setNative: (scale) => setWebviewZoom(scale),
  setDocument: (scale) => applyDocumentZoom(document.documentElement, scale),
});

function onZoomKeydown(event: KeyboardEvent): void {
  const mod = zoomPlatform === "mac" ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
  if (mod && !event.altKey) {
    const key = event.key.toLowerCase();
    if (key === "k") {
      event.preventDefault();
      if (paletteOpen.value) {
        paletteOpen.value = false;
      } else {
        openPalette();
      }
      return;
    }
    if (key === "n" && !event.shiftKey) {
      event.preventDefault();
      // The manager can be inspecting another computer. Never create a
      // session in the local or remote conversation hidden behind it.
      if (!remote.remoteOpen.value && !editingParent.value) void sidebarRef.value?.handleNewSession();
      return;
    }
    if (event.key === ".") {
      event.preventDefault();
      toggleDrawer();
      return;
    }
    if (event.key === ",") {
      event.preventDefault();
      sidebarRef.value?.openSettings();
      return;
    }
  }
  const action = zoomAction(event, zoomPlatform);
  if (action === null) return;
  event.preventDefault();
  void zoom.apply(action);
}

async function checkWhatsNew(): Promise<void> {
  try {
    const version = await getAppVersion();
    const notes = whatsNewToShow(version);
    if (!notes) return;
    whatsNewVersion.value = notes.version;
    whatsNewOpen.value = true;
  } catch {
    // A missing version API must never block the shell; the shell still works.
  }
}

function dismissWhatsNew(): void {
  if (whatsNewVersion.value) markVersionSeen(whatsNewVersion.value);
  whatsNewOpen.value = false;
}

onMounted(() => {
  void checkWhatsNew();
});

onMounted(async () => {
  document.addEventListener("keydown", onZoomKeydown);
  const [offNeedView, offDocOpen, offDrawerOpenTool, offTerminalTarget] = await Promise.all([
    subscribeEmbedNeedView((target) => void openBrowserPane(target)),
    subscribeDocOpen((event) => void openDocumentPane(event.path, event)),
    subscribeDrawerOpenTool((event) => void openDrawerTool(event.tool, event.path, event)),
    subscribeTerminalTarget(request => void routeTerminal(request)),
  ]);
  if (disposed) {
    offNeedView();
    offDocOpen();
    offDrawerOpenTool();
    offTerminalTarget();
    return;
  }
  unsubscribeNeedView = offNeedView;
  unsubscribeDocOpen = offDocOpen;
  unsubscribeDrawerOpenTool = offDrawerOpenTool;
  unsubscribeTerminalTarget = offTerminalTarget;
});

onBeforeUnmount(() => {
  document.removeEventListener("keydown", onZoomKeydown);
  disposed = true;
  unsubscribeNeedView?.();
  unsubscribeNeedView = null;
  unsubscribeDocOpen?.();
  unsubscribeDocOpen = null;
  unsubscribeDrawerOpenTool?.();
  unsubscribeDrawerOpenTool = null;
  unsubscribeTerminalTarget?.();
  unsubscribeTerminalTarget = null;
});
</script>

<template>
  <SidebarProvider class="h-svh overflow-hidden">
    <AppSidebar
      ref="sidebarRef"
      :active-workspace-id="activeWorkspace?.id ?? null"
      :task-waiting="waiting"
      :pending-count="pendingRequests.length"
      @requests="showInbox()"
      @tasks="remote.leave(); showTasks($event)"
      @show-chat="remote.leave(); showTasks(null)"
      @select="activeWorkspace = $event; showTasks(null)"
      @session-deleted="toolsOpenBySession.delete($event)"
    />

    <SessionAgentsDialog v-if="editingParent" :key="editingParent.sessionId" :target="editingParent" @close="editingParent = null" />
    <RequestCenter v-if="inboxOpen" :items="pendingRequests" :busy="inboxBusy" :error="inboxError"
      @close="showInbox(false)" @review="void review($event)" />
    <SidebarInset class="h-svh min-h-0 flex-1 overflow-hidden">
      <!--
        Central area is a row: the chat takes the remaining width, the right
        viewport is a resizable rail (default 280px, 240–560px).
      -->
      <div class="flex min-h-0 flex-1 flex-row">
        <div class="flex min-h-0 min-w-0 flex-1 flex-col">
          <RemoteConversation v-if="remoteActive" />
          <p v-if="taskError && !remoteActive" class="p-2 text-sm text-destructive" role="alert">{{ taskError }}</p>
          <TaskWorkspace v-if="board && !remoteActive" :key="board.id" :workspace="board"
            @close="showTasks(null)" @enter="void enter($event)" @select="activeWorkspace = $event" />
          <div v-if="taskRun && !board && !remoteActive" class="flex items-center gap-2 border-b px-3 py-1.5 text-xs">
            <span class="min-w-0 flex-1 truncate">{{ taskRun.task.draft.name }}</span>
            <Button size="xs" variant="ghost" @click="showTasks(activeWorkspace)">Tasks</Button>
            <Button size="xs" variant="outline" @click="void finish(true)">{{ locale === 'es' ? 'Cancelar' : 'Cancel' }}</Button>
            <Button v-if="taskRun.task.draft.mode === 'interactive'" size="xs" @click="void finish(false)">
              {{ locale === 'es' ? 'Finalizar' : 'Finish' }}
            </Button>
          </div>
          <ChatPanel
            v-show="!board && !remoteActive"
            :opening-workspace-id="sidebarRef?.openingWorkspaceId"
            :lookup-failed="sidebarRef?.lookupFailed"
            @retry-session-lookup="sidebarRef?.retrySessionLookup()"
            :workspace="activeWorkspace"
            :tools-open="toolsOpen"
            @toggle-tools="toggleDrawer"
            @open-search="openPalette"
          />
        </div>

        <!--
          RIGHT VIEWPORT (S6, resizable since S3) — the tools drawer (S2 of
          `tool-drawer-and-mcp.md`). `ResizableAside` owns the drag handle, the
          pointer and keyboard resizing, and the panel width itself (S4: one
          owner); this component keeps only `toolsOpen`.

          THE DRAWER STAYS MOUNTED (`v-show`, never `v-if`). Collapsing it must not
          restart what lives inside: a Terminal holds its pty and a Browser holds a
          child webview, and unmounting threw both away on every close — the
          reported bug ("al cerrar el drawer y volverlo a abrir, se reinician las
          aplicaciones"). Keeping it mounted has two consequences the rest of this
          file and `BrowserTool.vue` respect:

            - the width is NOT recomputed on reopen: `ResizableAside` measured it
              once, at mount, and the human's drag survives the round trip;
            - `v-show` writes an inline `display`, which is why the utility classes
              below can stay (`hidden md:flex` re-applies as soon as the inline
              value goes back to empty), and why the browser pane needs its own
              native hide: a child webview floats above the HTML and ignores CSS.

          The body is `ToolTabs`, which hosts the DOCK: a split tree of tool
          instances (`components/tools/dock.ts`) whose "+ Add tool" menu is the
          registry. That is the whole integration: a new tool is a registry
          entry, never an edit here. The dock receives the active workspace,
          which is the default context of a new pane and the reset rule of the
          layout, so a workspace switch never shows the previous folder's panes;
          it also receives `visible`, the one fact a child webview cannot learn
          from CSS.
        -->
        <ResizableAside
          v-if="toolsLoaded"
          v-show="toolsOpen"
          v-slot="{ width, resetWidth }"
          :aria-label="t('tools.title')"
          class="hidden md:flex"
        >
          <div class="flex h-13 shrink-0 items-center gap-2 border-b border-sidebar-border px-3.5">
            <h2 class="text-[10px] font-bold tracking-widest text-muted-foreground uppercase">
              {{ t("tools.title") }}
            </h2>
            <span class="ms-auto font-mono text-[10px] tabular-nums text-muted-foreground">
              {{ width }} px
            </span>
            <Tooltip>
              <TooltipTrigger as-child>
                <Button
                  variant="ghost"
                  size="icon-xs"
                  class="text-muted-foreground hover:bg-accent hover:text-foreground"
                  :aria-label="t('tools.resetWidth')"
                  @click="resetWidth"
                >
                  <RotateCcwIcon />
                </Button>
              </TooltipTrigger>
              <TooltipContent side="bottom">
                {{ t("tools.resetWidth") }}
              </TooltipContent>
            </Tooltip>
            <Tooltip>
              <TooltipTrigger as-child>
                <Button
                  variant="ghost"
                  size="icon-xs"
                  class="text-muted-foreground hover:bg-accent hover:text-foreground"
                  :aria-label="t('tools.collapse')"
                  @click="toolsOpen = false"
                >
                  <PanelRightCloseIcon />
                </Button>
              </TooltipTrigger>
              <TooltipContent side="bottom">
                {{ t("tools.collapse") }}
              </TooltipContent>
            </Tooltip>
          </div>

          <ToolTabs
            :workspace="activeWorkspace"
            :session-id="drawerSessionId"
            :visible="toolsOpen && !paletteOpen"
          />
        </ResizableAside>
      </div>
    </SidebarInset>

    <CommandPalette
      v-if="paletteLoaded"
      v-model:open="paletteOpen"
      @select-workspace="handlePaletteSelectWorkspace"
      @select-session="handlePaletteSelectSession"
      @new-session="void sidebarRef?.handleNewSession()"
      @new-document="void handleNewDocument()"
      @toggle-tools="toggleDrawer"
      @open-settings="sidebarRef?.openSettings()"
    />

    <WhatsNewDialog
      :open="whatsNewOpen"
      :version="whatsNewVersion"
      @update:open="whatsNewOpen = $event"
      @dismiss="dismissWhatsNew"
    />

    <AppContextMenu
      @new-session="void sidebarRef?.handleNewSession()"
      @open-search="openPalette"
      @new-document="void handleNewDocument()"
      @toggle-tools="toggleDrawer"
      @open-settings="sidebarRef?.openSettings()"
    />
  </SidebarProvider>
</template>
