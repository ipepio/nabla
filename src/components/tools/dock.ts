// The drawer's layout model: TABS, and inside each tab a split tree of panes.
//
// The request behind this file is literal: "No quiero tener un máximo de tools, mi
// idea es que el drawer esté vacío y pueda seleccionar las tools que quiera, en el
// drawer que pueda tener pestañas, estas pestañas es un área vacía y puedo arrancar
// la tool que esté disponible. Y ya después, poder dividir una pestaña hasta un
// máximo de 4."
//
// THE HIERARCHY — drawer → tabs → panes:
//
//   drawer        the whole right panel. It OPENS on its chooser: the first time
//                 the drawer is opened it holds one EMPTY tab, so choosing a tool
//                 is one click instead of "+ then pick" (S1 of
//                 `odd/tasks/drawer-responsiveness-oauth.md`). `openDrawer` is the
//                 only seeding path, and it seeds on the OPEN, never on a
//                 reconcile: a human who closes the last tab while the drawer is
//                 open gets the empty drawer back, not a fresh tab.
//   tab           a named area with its own layout. A new tab is EMPTY (`layout:
//                 null`) and shows the tool chooser; starting a tool turns that
//                 empty area into the tab's single pane. There is no limit on how
//                 many tabs a drawer holds.
//   pane          one tool instance. A tab's layout is a binary split tree: a leaf
//                 is one instance, a split is two children laid out in a row (side
//                 by side) or a column (stacked). Splitting a leaf nests one more
//                 level, so the tree IS the layout and the panes are its leaves.
//
// WHY A TREE AND NOT A GRID — the human thinks in "split right / split down", and
// that is exactly a binary split of the pane they are looking at. A grid would
// have to invent a cell model for a narrow drawer nobody needs.
//
// THE CAP IS PER TAB — depth 2, so at most 4 panes in ONE tab (`MAX_PANES`), and
// never a global limit: five tabs of four panes are fine. The cap is enforced in
// two places: a leaf at depth 2 cannot be split (`canSplit` in `DockPane.vue` hides
// the buttons) and `splitPane` refuses the fifth pane here, which the model owns.
//
// STATE — module scope on purpose. The drawer unmounts when it is collapsed (the
// parent keeps only `toolsOpen`), so a component-local `ref` would throw the tabs
// away every time the panel is hidden. Drawers are keyed by their owner — the chat
// session (`session:<id>`) or the session-less workspace shell (`workspace:<path>`)
// — so each chat keeps its own tabs, documents, shell and browser views across
// session and workspace switches, and an agent call from a background session
// writes its own drawer instead of the one on screen. Nothing is persisted (no
// `settings.json` key).
//
// SINGLE WRITER — every mutation of the model goes through a function here: the
// host renders `tabs`/`activeTabId` and calls `addTab`, `closeTab`, `setTabTool`,
// `startToolInTab`, `openTool`, `splitPane`, `closePane`, `setContextPath`,
// `focusPane`, `applyDock`. No component builds a `Pane` by hand, so there is
// exactly one place that can break the depth cap, the pane cap or the singleton
// rule.
//
// RECONCILE BEFORE WRITE — `applyDock` is the only thing that can empty the drawer,
// and it runs on the host's inputs (the active workspace and the enabled tools),
// which arrive ASYNCHRONOUSLY: the drawer mounts before either is known. A creation
// path that writes first and lets that reconcile run afterwards can have its tab
// cleared the moment the workspace settles. So the creation paths reconcile first
// (`openTool`) and `setTabTool` refuses to write into a drawer that is not current
// for the workspace it is being given: a tab may only be born in a drawer that
// already agrees about where it lives.
//
// THE TWO SINGLETON RULES live here and nowhere else: `singleton` is one pane per
// TAB, and `appWide` is one pane in the WHOLE drawer. Both are checked where the
// panes are created — `setTabTool` for a new pane, `splitPane` for a split —
// because this module is the only thing that can see every tab at once. A caller
// that needs to know which tab holds an app-wide tool asks
// `tabHoldingAppWideTool` instead of walking the list itself.
import { computed, reactive, ref } from "vue";
import type { WorkspaceInfo } from "@/contracts/types";
import type { MessageKey } from "@/lib/i18n";
import {
  toolById,
  type ToolContext,
  type ToolId,
  type ToolInstance,
} from "./registry";

/** Splits above a leaf: 0 is the root pane, 2 is the deepest pane of a tab. */
export const MAX_DEPTH = 2;

/** At most 4 panes in one tab, which is the whole tree depth 2 can hold. */
export const MAX_PANES = 1 << MAX_DEPTH;

/** How a split lays its two children out. */
export type SplitDirection = "row" | "col";

/** One pane of docked tool. */
export type LeafPane = { kind: "leaf"; instance: ToolInstance };

/** Two panes side by side (`row`) or stacked (`col`). */
export type SplitPane = {
  kind: "split";
  direction: SplitDirection;
  children: [Pane, Pane];
};

export type Pane = LeafPane | SplitPane;

/** One tab of the drawer: a name and its own split tree (or an empty area). */
export interface DockTab {
  id: string;
  /**
   * The human-facing name. Every tab is named after the tool of its first pane
   * (`tabTitleKey`), in the current locale, so this stays `null` today: it is the
   * override slot a rename would use, and deriving the label instead of storing it
   * is what keeps a language switch from freezing a tab's name.
   */
  title: string | null;
  /** `null` is the empty tab: it shows the chooser and holds no tool yet. */
  layout: Pane | null;
}

/**
 * Per-drawer-target state kept alive across session and workspace switches.
 *
 * A chat session owns its own drawer (`session:<id>`): its tabs, documents,
 * files, terminals and browser views belong to that session and to nothing
 * else. The empty shell with no session selected keeps a workspace-keyed
 * drawer, exactly as before. Keying by session is what stops a background
 * session's agent from opening a document or driving a page in the drawer the
 * human currently has on screen.
 */
export interface DrawerDock {
  /** `session:<sessionId>` or `workspace:<path>`. */
  key: string;
  /** The Nabla session this drawer belongs to, or `null` for the workspace shell. */
  sessionId: string | null;
  /** The workspace snapshot bound to this dock's mounted panes. */
  workspace: WorkspaceInfo | null;
  tabs: DockTab[];
  activeTabId: string | null;
  focusedId: string | null;
}

/** The drawer key a session (or the session-less workspace shell) owns. */
export function drawerDockKey(
  sessionId: string | null | undefined,
  workspace: WorkspaceInfo | null,
): string {
  return sessionId ? `session:${sessionId}` : `workspace:${workspace?.path ?? ""}`;
}

/**
 * Every drawer kept alive in memory, so switching sessions or workspaces and
 * returning preserves all open tabs, terminals, files, documents and browser
 * views instead of destroying them.
 */
export const drawerDocks = ref<DrawerDock[]>([]);

/** Key of the drawer the active refs mirror (see `applyDock`). */
const activeDockKeyRef = ref<string | null>(null);

/**
 * The currently selected drawer target (`applyDock`), kept even before any tab
 * is created so browsing sessions with closed drawers never allocates empty
 * `DrawerDock` entries in `drawerDocks`.
 */
interface ActiveDockTarget {
  key: string;
  sessionId: string | null;
  workspace: WorkspaceInfo | null;
}
let activeTarget: ActiveDockTarget | null = null;

/** Key of the currently active drawer (`""` when none yet). */
export const activeDockKey = computed<string>(() => activeDockKeyRef.value ?? "");

const EMPTY_TABS: DockTab[] = [];

function ensureDockEntry(
  key: string,
  sessionId: string | null,
  workspace: WorkspaceInfo | null,
): DrawerDock {
  const existing = drawerDocks.value.find((entry) => entry.key === key);
  if (existing !== undefined) {
    if (workspace !== null) existing.workspace = workspace;
    return existing;
  }
  const created: DrawerDock = {
    key,
    sessionId,
    workspace,
    tabs: [],
    activeTabId: null,
    focusedId: null,
  };
  drawerDocks.value = [...drawerDocks.value, created];
  // Read the entry back from the reactive array: its elements are wrapped on
  // access, and every mutation must go through that proxy to re-render the host.
  return drawerDocks.value.find((entry) => entry.key === key) ?? created;
}

function activeDockEntry(): DrawerDock | undefined {
  const key = activeDockKeyRef.value;
  if (key === null) return undefined;
  return drawerDocks.value.find((entry) => entry.key === key);
}

function dockEntryContaining(tabId: string): DrawerDock | undefined {
  return drawerDocks.value.find((entry) =>
    entry.tabs.some((tab) => tab.id === tabId),
  );
}

/** Every open tab of the active drawer, left to right. */
export const tabs = computed<DockTab[]>({
  get: () => activeDockEntry()?.tabs ?? EMPTY_TABS,
  set: (next) => {
    const entry = activeDockEntry();
    if (entry !== undefined) entry.tabs = next;
  },
});

/** The tab whose body is drawn in the active drawer. `null` only when there is no tab at all. */
export const activeTabId = computed<string | null>({
  get: () => activeDockEntry()?.activeTabId ?? null,
  set: (next) => {
    const entry = activeDockEntry();
    if (entry !== undefined) entry.activeTabId = next;
  },
});

/**
 * The pane a split starts from, and the one drawn as focused. Kept as an id and
 * not as a reference: the tree is replaced on every change, so a stored node
 * would go stale.
 */
export const focusedId = computed<string | null>({
  get: () => activeDockEntry()?.focusedId ?? null,
  set: (next) => {
    const entry = activeDockEntry();
    if (entry !== undefined) entry.focusedId = next;
  },
});

/**
 * Browser panes whose agent asked for a view while their drawer is not on
 * screen. The pane creates its child webview hidden (1x1, natively hidden) so
 * the tool can drive it; switching to that session later measures the real
 * rect and shows the same view.
 */
export const browserViewRequests = reactive(new Set<string>());

export function requestBrowserView(paneId: string): void {
  browserViewRequests.add(paneId);
}

export function clearBrowserViewRequest(paneId: string): void {
  browserViewRequests.delete(paneId);
}

/** Instance ids are local and monotonic: stable keys for Vue, nothing durable. */
let instanceSequence = 0;
let tabSequence = 0;

function nextInstanceId(): string {
  instanceSequence += 1;
  return `pane-${instanceSequence}`;
}

function nextTabId(): string {
  tabSequence += 1;
  return `tab-${tabSequence}`;
}

/**
 * A fresh instance of one tool, with the context its registry entry defaults to.
 *
 * The registry types `defaultContext` per tool and the id picks the union member
 * at runtime, so the compiler cannot pair them by itself; the cast below is that
 * one pairing, and it is the only one in the dock.
 */
function makeInstance(
  toolId: ToolId,
  workspace: WorkspaceInfo | null,
): ToolInstance {
  const definition = toolById(toolId);
  const context = (definition?.defaultContext(workspace) ?? {}) as ToolContext;
  return { id: nextInstanceId(), toolId, context } as ToolInstance;
}

/** One tab by id, in whichever drawer holds it. */
export function tabById(id: string | null): DockTab | undefined {
  if (id === null) return undefined;
  for (const dock of drawerDocks.value) {
    const hit = dock.tabs.find((tab) => tab.id === id);
    if (hit !== undefined) return hit;
  }
  return undefined;
}

/** The tab being drawn, or `undefined` when the drawer has no tab at all. */
export function activeTab(): DockTab | undefined {
  return tabById(activeTabId.value);
}

interface LeafSlot {
  instance: ToolInstance;
  /** Splits above this leaf; `0` is the root pane of its tab. */
  depth: number;
}

function leafSlots(
  tree: Pane | null,
  depth = 0,
  out: LeafSlot[] = [],
): LeafSlot[] {
  if (tree === null) return out;
  if (tree.kind === "leaf") {
    out.push({ instance: tree.instance, depth });
    return out;
  }
  leafSlots(tree.children[0], depth + 1, out);
  leafSlots(tree.children[1], depth + 1, out);
  return out;
}

/** Every instance of one tab, left to right, in render order. */
export function tabPanes(tab: DockTab | undefined): ToolInstance[] {
  if (tab === undefined) return [];
  return leafSlots(tab.layout).map((slot) => slot.instance);
}

/** The i18n key of the label this tab's title shows. */
export function tabTitleKey(tab: DockTab): MessageKey {
  const first = leafSlots(tab.layout)[0];
  if (first === undefined) return "tools.tabs.new";
  return toolById(first.instance.toolId)?.labelKey ?? "tools.tabs.new";
}

/**
 * Replaces one tab through `next`, in whichever drawer holds it, keeping the
 * array (and therefore every other tab's component tree and its tool state)
 * untouched.
 */
function replaceTab(id: string, next: DockTab): void {
  const entry = dockEntryContaining(id);
  if (entry === undefined) return;
  entry.tabs = entry.tabs.map((tab) => (tab.id === id ? next : tab));
}

/**
 * Rewrite every leaf through `fn`, dropping the leaves it answers `null` for.
 *
 * A split whose child disappeared is replaced by the surviving one, so removing a
 * pane never leaves an empty half behind: the tree stays "every split has two
 * children", which is what the renderer and the cap assume.
 */
function mapLeaves(tree: Pane, fn: (leaf: LeafPane) => Pane | null): Pane | null {
  if (tree.kind === "leaf") return fn(tree);
  const left = mapLeaves(tree.children[0], fn);
  const right = mapLeaves(tree.children[1], fn);
  if (left === null) return right;
  if (right === null) return left;
  if (left === tree.children[0] && right === tree.children[1]) return tree;
  return { kind: "split", direction: tree.direction, children: [left, right] };
}

/** Replaces the target leaf with a split holding it and `instance`. */
function splitAt(
  tree: Pane,
  targetId: string,
  direction: SplitDirection,
  instance: ToolInstance,
): Pane | null {
  const twin: Pane = { kind: "leaf", instance };
  return mapLeaves(tree, (leaf) =>
    leaf.instance.id === targetId
      ? {
          kind: "split",
          direction,
          children: [{ kind: "leaf", instance: leaf.instance }, twin],
        }
      : leaf,
  );
}

function reconcileDockEntry(dock: DrawerDock, available: Set<string>): void {
  let tabsChanged = false;
  const nextTabs = dock.tabs.map((tab) => {
    if (tab.layout === null) return tab;
    const layout = mapLeaves(tab.layout, (leaf) =>
      available.has(leaf.instance.toolId) ? leaf : null,
    );
    if (layout === tab.layout) return tab;
    tabsChanged = true;
    return { ...tab, layout };
  });
  if (tabsChanged) {
    dock.tabs = nextTabs;
  }
  const nextActiveTabId = dock.tabs.some((tab) => tab.id === dock.activeTabId)
    ? dock.activeTabId
    : (dock.tabs[0]?.id ?? null);
  if (nextActiveTabId !== dock.activeTabId) {
    dock.activeTabId = nextActiveTabId;
  }
  const active = dock.tabs.find((tab) => tab.id === dock.activeTabId);
  const panes = tabPanes(active);
  const nextFocusedId = panes.some((instance) => instance.id === dock.focusedId)
    ? dock.focusedId
    : (panes[0]?.id ?? null);
  if (nextFocusedId !== dock.focusedId) {
    dock.focusedId = nextFocusedId;
  }
}

/** Reconciles every drawer against the set of enabled tools (S5). */
function reconcileAll(enabled: readonly string[]): void {
  if (drawerDocks.value.length === 0) return;
  const available = new Set(enabled);
  for (const entry of drawerDocks.value) {
    reconcileDockEntry(entry, available);
  }
}

/**
 * Selects the drawer for `sessionId` (or the workspace shell when `null`) as the
 * one the active refs mirror, and reconciles every drawer with enabled tools.
 * Previous drawers keep their tabs: switching is a view change. Empty drawers
 * are created lazily on first write so browsing chats never piles up empty entries.
 */
export function applyDock(
  workspace: WorkspaceInfo | null,
  enabled: readonly string[],
  sessionId: string | null = null,
): void {
  const key = drawerDockKey(sessionId, workspace);
  activeTarget = { key, sessionId, workspace };
  const existing = drawerDocks.value.find((entry) => entry.key === key);
  if (existing !== undefined && workspace !== null) {
    existing.workspace = workspace;
  }
  reconcileAll(enabled);
  if (activeDockKeyRef.value !== key) {
    activeDockKeyRef.value = key;
  }
}

/** The drawer human/active-session actions write into. */
function activeDockForWrite(
  workspace: WorkspaceInfo | null,
  enabled: readonly string[],
): DrawerDock {
  reconcileAll(enabled);
  let entry = activeDockEntry();
  if (entry === undefined && activeTarget !== null) {
    const targetMatches =
      workspace === null ||
      (activeTarget.workspace?.path ?? null) === workspace.path;
    if (targetMatches) {
      entry = ensureDockEntry(
        activeTarget.key,
        activeTarget.sessionId,
        workspace ?? activeTarget.workspace,
      );
      activeDockKeyRef.value = entry.key;
    }
  }
  // A write that names another workspace targets that workspace's shell drawer
  // instead of leaking into whatever drawer happened to be active (the host
  // keeps the active drawer in step; tests and the no-session shell may not).
  if (
    entry === undefined ||
    (workspace !== null && (entry.workspace?.path ?? null) !== workspace.path)
  ) {
    const key = drawerDockKey(null, workspace);
    entry = ensureDockEntry(key, null, workspace);
    activeTarget = { key, sessionId: null, workspace };
    activeDockKeyRef.value = key;
  } else if (workspace !== null) {
    entry.workspace = workspace;
  }
  return entry;
}

/**
 * The drawer a call writes into: an explicit `sessionId` addresses that
 * session's drawer without making it the visible one; no `sessionId` (or an
 * empty one) means the active drawer. This is the single rule separating a
 * background agent's drawer change from the drawer on screen.
 */
function targetDock(
  workspace: WorkspaceInfo | null,
  enabled: readonly string[],
  sessionId?: string | null,
): DrawerDock {
  if (typeof sessionId === "string" && sessionId !== "") {
    const key = drawerDockKey(sessionId, workspace);
    const entry = ensureDockEntry(key, sessionId, workspace);
    reconcileAll(enabled);
    return entry;
  }
  return activeDockForWrite(workspace, enabled);
}

function addTabTo(entry: DrawerDock): string {
  const tab: DockTab = { id: nextTabId(), title: null, layout: null };
  entry.tabs = [...entry.tabs, tab];
  entry.activeTabId = tab.id;
  // An empty tab has no pane to focus.
  entry.focusedId = null;
  return tab.id;
}

function activateTabIn(entry: DrawerDock, id: string): void {
  const tab = entry.tabs.find((candidate) => candidate.id === id);
  if (tab === undefined) return;
  entry.activeTabId = tab.id;
  const panes = tabPanes(tab);
  if (!panes.some((instance) => instance.id === entry.focusedId)) {
    entry.focusedId = panes[0]?.id ?? null;
  }
}

function closeTabIn(entry: DrawerDock, id: string): void {
  const index = entry.tabs.findIndex((tab) => tab.id === id);
  if (index === -1) return;
  const wasActive = entry.activeTabId === id;
  entry.tabs = entry.tabs.filter((tab) => tab.id !== id);
  const neighbour = entry.tabs[index] ?? entry.tabs[index - 1];
  if (wasActive) entry.activeTabId = neighbour?.id ?? null;
  const active = entry.tabs.find((tab) => tab.id === entry.activeTabId);
  const panes = tabPanes(active);
  if (!panes.some((instance) => instance.id === entry.focusedId)) {
    entry.focusedId = panes[0]?.id ?? null;
  }
}

function tabHoldingAppWideToolIn(
  entry: DrawerDock,
  toolId: ToolId,
): DockTab | undefined {
  return entry.tabs.find((tab) =>
    tabPanes(tab).some((instance) => instance.toolId === toolId),
  );
}

function setTabToolIn(
  entry: DrawerDock,
  tabId: string,
  toolId: ToolId,
  workspace: WorkspaceInfo | null,
): boolean {
  const tab = entry.tabs.find((candidate) => candidate.id === tabId);
  if (tab === undefined || tab.layout !== null) return false;
  const definition = toolById(toolId);
  if (definition === undefined) return false;
  // The tab must be born in the drawer that is CURRENT for its workspace: a
  // background write must name the same workspace the drawer was created for.
  if ((entry.workspace?.path ?? null) !== (workspace?.path ?? null)) return false;
  // The app-wide rule is per drawer: each session may own its own page.
  if (
    definition.appWide === true &&
    tabHoldingAppWideToolIn(entry, toolId) !== undefined
  ) {
    return false;
  }
  const instance = makeInstance(toolId, workspace);
  entry.tabs = entry.tabs.map((candidate) =>
    candidate.id === tab.id
      ? { ...candidate, layout: { kind: "leaf", instance } }
      : candidate,
  );
  entry.activeTabId = tab.id;
  entry.focusedId = instance.id;
  return true;
}

function startToolInTabIn(
  entry: DrawerDock,
  tabId: string,
  toolId: ToolId,
  workspace: WorkspaceInfo | null,
): boolean {
  const tab = entry.tabs.find((candidate) => candidate.id === tabId);
  if (tab === undefined) return false;
  if (toolById(toolId)?.appWide === true) {
    const holder = tabHoldingAppWideToolIn(entry, toolId);
    if (holder !== undefined && holder.id !== tab.id) {
      activateTabIn(entry, holder.id);
      if (tab.layout === null) closeTabIn(entry, tab.id);
      return true;
    }
  }
  return setTabToolIn(entry, tabId, toolId, workspace);
}

/**
 * Opens one empty tab when the drawer has none, so its first face is the tool
 * chooser and never a strip that only offers `+` (S1).
 */
export function openDrawer(
  workspace: WorkspaceInfo | null,
  enabled: readonly string[],
  sessionId?: string | null,
): void {
  const entry = targetDock(workspace, enabled, sessionId);
  if (entry.tabs.length === 0) addTabTo(entry);
}

/**
 * Opens a new, EMPTY tab at the end of the active drawer's strip and switches to
 * it, so the `+` is one click from the chooser.
 */
export function addTab(): string {
  let entry = activeDockEntry();
  if (entry === undefined && activeTarget !== null) {
    entry = ensureDockEntry(
      activeTarget.key,
      activeTarget.sessionId,
      activeTarget.workspace,
    );
    activeDockKeyRef.value = entry.key;
  }
  if (entry === undefined) return "";
  return addTabTo(entry);
}

/** Switches the drawn tab, and puts the focus on a pane of it. */
export function activateTab(id: string): void {
  const entry = dockEntryContaining(id);
  if (entry !== undefined) activateTabIn(entry, id);
}

/**
 * Closes one tab and its panes. The neighbour that takes its place becomes active;
 * closing the last tab leaves the drawer with no tab at all.
 */
export function closeTab(id: string): void {
  const entry = dockEntryContaining(id);
  if (entry !== undefined) closeTabIn(entry, id);
}

/**
 * The tab holding a pane of one tool, or `undefined` when no tab does. Defaults
 * to the active drawer; the app-wide rule applies per drawer.
 */
export function tabHoldingAppWideTool(
  toolId: ToolId,
  entry: DrawerDock | undefined = activeDockEntry(),
): DockTab | undefined {
  if (entry === undefined) return undefined;
  return tabHoldingAppWideToolIn(entry, toolId);
}

/** Starts a tool in an EMPTY tab belonging to whichever drawer holds it. */
export function setTabTool(
  tabId: string,
  toolId: ToolId,
  workspace: WorkspaceInfo | null,
): boolean {
  const entry = dockEntryContaining(tabId);
  if (entry === undefined) return false;
  return setTabToolIn(entry, tabId, toolId, workspace);
}

/** Starts one tool in an EMPTY tab on the HUMAN's behalf (a click in the chooser). */
export function startToolInTab(
  tabId: string,
  toolId: ToolId,
  workspace: WorkspaceInfo | null,
): boolean {
  const entry = dockEntryContaining(tabId);
  if (entry === undefined) return false;
  return startToolInTabIn(entry, tabId, toolId, workspace);
}

/**
 * The one entry point for "open this tool" when the caller has no tab in mind.
 * With a `sessionId` it prepares that session's drawer without touching the
 * visible one; without it, the active drawer.
 */
export function openTool(
  toolId: ToolId,
  workspace: WorkspaceInfo | null,
  enabled: readonly string[],
  sessionId?: string | null,
): string | null {
  const entry = targetDock(workspace, enabled, sessionId);
  const definition = toolById(toolId);
  if (definition === undefined) return null;
  if (definition.appWide === true) {
    const holder = tabHoldingAppWideToolIn(entry, toolId);
    if (holder !== undefined) {
      activateTabIn(entry, holder.id);
      return holder.id;
    }
  }
  const current = entry.tabs.find((tab) => tab.id === entry.activeTabId);
  const tabId =
    current !== undefined && current.layout === null ? current.id : addTabTo(entry);
  if (!startToolInTabIn(entry, tabId, toolId, workspace)) {
    closeTabIn(entry, tabId);
    return null;
  }
  return tabId;
}

/**
 * Opens or focuses a Document pane pointed at `path` in the addressed drawer:
 * an exact path is revealed, an empty Document pane is loaded, and otherwise a
 * new Document tab opens so existing open documents stay untouched.
 */
export function openDocumentInDrawer(
  path: string,
  workspace: WorkspaceInfo | null,
  enabled: readonly string[],
  sessionId?: string | null,
): string | null {
  const trimmed = path.trim();
  const entry = targetDock(workspace, enabled, sessionId);
  if (!enabled.includes("document")) return null;

  for (const tab of entry.tabs) {
    if (tab.layout === null) continue;
    for (const slot of leafSlots(tab.layout)) {
      if (slot.instance.toolId !== "document") continue;
      if (slot.instance.context.path === trimmed) {
        entry.activeTabId = tab.id;
        entry.focusedId = slot.instance.id;
        return tab.id;
      }
      if (slot.instance.context.path === "") {
        const targetPaneId = slot.instance.id;
        const layout = mapLeaves(tab.layout, (leaf) =>
          leaf.instance.id === targetPaneId && leaf.instance.toolId === "document"
            ? {
                kind: "leaf",
                instance: { ...leaf.instance, context: { path: trimmed } },
              }
            : leaf,
        );
        replaceTab(tab.id, { ...tab, layout });
        entry.activeTabId = tab.id;
        entry.focusedId = targetPaneId;
        return tab.id;
      }
    }
  }

  const tabId = openTool("document", workspace, enabled, sessionId);
  if (tabId === null) return null;
  const tab = tabById(tabId);
  if (tab && tab.layout !== null) {
    const layout = mapLeaves(tab.layout, (leaf) =>
      leaf.instance.toolId === "document"
        ? {
            kind: "leaf",
            instance: { ...leaf.instance, context: { path: trimmed } },
          }
        : leaf,
    );
    replaceTab(tab.id, { ...tab, layout });
  }
  return tabId;
}

/** One-shot target handed to a `FilesTool` pane when a chat link or artifact asks to reveal a path. */
export interface FilesOpenTarget {
  rootPath: string;
  relPath: string;
  kind: "file" | "dir";
  /** Target Files pane id so split panes on the same root never cross-talk. */
  paneId?: string | null;
  seq: number;
}

let filesTargetSeq = 0;
export const filesOpenTarget = ref<FilesOpenTarget | null>(null);

/**
 * S3 of `chat-artifact-previews.md`: opens (or reveals) the Files pane that shows
 * one artifact of `rootPath` in the active drawer.
 */
export function openFileInDrawer(
  rootPath: string,
  relPath: string,
  workspace: WorkspaceInfo | null,
  enabled: readonly string[],
): string | null {
  const entry = activeDockForWrite(workspace, enabled);
  if (!enabled.includes("files")) return null;
  const root = rootPath.trim();
  const rel = relPath.trim();
  if (root === "" || rel === "") return null;

  let reusable: { tabId: string; paneId: string; rootPath: string } | null = null;
  for (const tab of entry.tabs) {
    if (tab.layout === null) continue;
    for (const slot of leafSlots(tab.layout)) {
      if (slot.instance.toolId !== "files") continue;
      const context = slot.instance.context;
      if (context.rootPath !== root && context.rootPath !== "") continue;
      if (context.rootPath === root && context.previewPath === rel) {
        filesTargetSeq += 1;
        filesOpenTarget.value = {
          rootPath: root,
          relPath: rel,
          kind: "file",
          paneId: slot.instance.id,
          seq: filesTargetSeq,
        };
        entry.activeTabId = tab.id;
        entry.focusedId = slot.instance.id;
        return tab.id;
      }
      if (reusable === null) {
        reusable = {
          tabId: tab.id,
          paneId: slot.instance.id,
          rootPath: context.rootPath,
        };
      }
    }
  }

  if (reusable !== null) {
    if (reusable.rootPath !== root) {
      setContextPath(reusable.tabId, reusable.paneId, root);
    }
    setFilePreviewPath(reusable.tabId, reusable.paneId, rel);
    filesTargetSeq += 1;
    filesOpenTarget.value = {
      rootPath: root,
      relPath: rel,
      kind: "file",
      paneId: reusable.paneId,
      seq: filesTargetSeq,
    };
    const updated = tabById(reusable.tabId);
    if (updated !== undefined) {
      entry.activeTabId = updated.id;
      entry.focusedId = reusable.paneId;
      return updated.id;
    }
  }

  const tabId = openTool("files", workspace, enabled);
  if (tabId === null) return null;
  const tab = tabById(tabId);
  const pane = tab === undefined ? undefined : tabPanes(tab)[0];
  if (pane === undefined || pane.toolId !== "files") return tabId;
  if (pane.context.rootPath !== root) {
    setContextPath(tabId, pane.id, root);
  }
  setFilePreviewPath(tabId, pane.id, rel);
  filesTargetSeq += 1;
  filesOpenTarget.value = {
    rootPath: root,
    relPath: rel,
    kind: "file",
    paneId: pane.id,
    seq: filesTargetSeq,
  };
  return tabId;
}

/**
 * Opens or focuses a Files pane for `rootPath` and expands `relPath` in the
 * Explorer tree (used when Cmd/Ctrl+clicking a directory path in chat).
 */
export function openDirectoryInDrawer(
  rootPath: string,
  relPath: string,
  workspace: WorkspaceInfo | null,
  enabled: readonly string[],
): string | null {
  const entry = activeDockForWrite(workspace, enabled);
  if (!enabled.includes("files")) return null;
  const root = rootPath.trim();
  const rel = relPath.trim();
  if (root === "") return null;

  for (const tab of entry.tabs) {
    if (tab.layout === null) continue;
    for (const slot of leafSlots(tab.layout)) {
      if (
        slot.instance.toolId === "files" &&
        slot.instance.context.rootPath === root
      ) {
        filesTargetSeq += 1;
        filesOpenTarget.value = {
          rootPath: root,
          relPath: rel,
          kind: "dir",
          paneId: slot.instance.id,
          seq: filesTargetSeq,
        };
        entry.activeTabId = tab.id;
        entry.focusedId = slot.instance.id;
        return tab.id;
      }
    }
  }

  const tabId = openTool("files", workspace, enabled);
  if (tabId === null) return null;
  const tab = tabById(tabId);
  const pane = tab === undefined ? undefined : tabPanes(tab)[0];
  if (pane !== undefined && pane.toolId === "files") {
    if (pane.context.rootPath !== root) {
      setContextPath(tabId, pane.id, root);
    }
    filesTargetSeq += 1;
    filesOpenTarget.value = {
      rootPath: root,
      relPath: rel,
      kind: "dir",
      paneId: pane.id,
      seq: filesTargetSeq,
    };
  }
  return tabId;
}

/** S3: points one `Files` pane's preview at another file, or clears it. */
export function setFilePreviewPath(
  tabId: string,
  instanceId: string,
  relPath: string | null,
): void {
  const tab = tabById(tabId);
  if (tab === undefined || tab.layout === null) return;
  const layout = mapLeaves(tab.layout, (leaf) => {
    if (leaf.instance.id !== instanceId) return leaf;
    const instance = leaf.instance;
    if (instance.toolId !== "files") return leaf;
    return {
      kind: "leaf",
      instance: {
        ...instance,
        context: { ...instance.context, previewPath: relPath },
      },
    };
  });
  replaceTab(tab.id, { ...tab, layout });
}

/** Splits one pane in two inside its tab, respecting the singleton and pane caps. */
export function splitPane(
  tabId: string,
  instanceId: string,
  direction: SplitDirection,
): void {
  const entry = dockEntryContaining(tabId);
  const tab = entry?.tabs.find((candidate) => candidate.id === tabId);
  if (entry === undefined || tab === undefined || tab.layout === null) return;
  const slots = leafSlots(tab.layout);
  if (slots.length >= MAX_PANES) return;
  const slot = slots.find((candidate) => candidate.instance.id === instanceId);
  if (slot === undefined || slot.depth >= MAX_DEPTH) return;
  if (toolById(slot.instance.toolId)?.singleton === true) return;
  const twin = {
    ...slot.instance,
    id: nextInstanceId(),
    context:
      slot.instance.toolId === "files"
        ? { ...slot.instance.context, previewPath: null }
        : { ...slot.instance.context },
  } as ToolInstance;
  const layout = splitAt(tab.layout, instanceId, direction, twin);
  if (layout === null) return;
  replaceTab(tab.id, { ...tab, layout });
  entry.focusedId = twin.id;
}

/** Closes one pane and collapses its tab's tree around the gap. */
export function closePane(tabId: string, instanceId: string): void {
  const entry = dockEntryContaining(tabId);
  const tab = entry?.tabs.find((candidate) => candidate.id === tabId);
  if (entry === undefined || tab === undefined || tab.layout === null) return;
  if (tab.layout.kind === "leaf") return;
  const layout = mapLeaves(tab.layout, (leaf) =>
    leaf.instance.id === instanceId ? null : leaf,
  );
  replaceTab(tab.id, { ...tab, layout });
  if (entry.focusedId === instanceId) {
    entry.focusedId = leafSlots(layout)[0]?.instance.id ?? null;
  }
}

/** The folder one pane is pointed at, or `null` for a context-free tool. */
export function contextPath(instance: ToolInstance): string | null {
  switch (instance.toolId) {
    case "files":
      return instance.context.rootPath;
    case "terminal":
      return instance.context.cwd;
    default:
      return null;
  }
}

/** Points one pane at another folder (per-instance context). */
export function setContextPath(
  tabId: string,
  instanceId: string,
  path: string,
): void {
  const tab = tabById(tabId);
  if (tab === undefined || tab.layout === null) return;
  const trimmed = path.trim();
  if (trimmed === "") return;
  const layout = mapLeaves(tab.layout, (leaf) => {
    if (leaf.instance.id !== instanceId) return leaf;
    const instance = leaf.instance;
    if (instance.toolId === "files") {
      return {
        kind: "leaf",
        instance: {
          ...instance,
          context: { ...instance.context, rootPath: trimmed, previewPath: null },
        },
      };
    }
    if (instance.toolId === "terminal") {
      return {
        kind: "leaf",
        instance: { ...instance, context: { ...instance.context, cwd: trimmed } },
      };
    }
    return leaf;
  });
  replaceTab(tab.id, { ...tab, layout });
}

/** Marks one pane as the one a split starts from, and as the drawn-focused one. */
export function focusPane(instanceId: string): void {
  const entry = activeDockEntry();
  if (entry !== undefined) entry.focusedId = instanceId;
}

function clearBrowserRequestsFor(dock: DrawerDock): void {
  for (const pane of panesIn(dock)) {
    browserViewRequests.delete(pane.id);
  }
}

/**
 * Drops a removed workspace's persisted drawers (the workspace shell and every
 * session drawer of that workspace) so their hidden mounted panes unmount.
 */
export function forgetWorkspaceDock(path: string): void {
  const matches = (entry: DrawerDock) => (entry.workspace?.path ?? "") === path;
  const removed = drawerDocks.value.filter(matches);
  if (removed.length > 0) {
    for (const dock of removed) clearBrowserRequestsFor(dock);
    drawerDocks.value = drawerDocks.value.filter((entry) => !matches(entry));
  }
  if ((activeTarget?.workspace?.path ?? "") === path) activeTarget = null;
  if (activeDockEntry() === undefined) activeDockKeyRef.value = null;
}

/**
 * Drops a deleted chat session's drawer so its mounted panes (Terminal PTYs,
 * native Browser webviews, Document disk pollers) unmount immediately.
 */
export function forgetSessionDock(sessionId: string): void {
  const key = drawerDockKey(sessionId, null);
  const removed = drawerDocks.value.filter((entry) => entry.key === key);
  if (removed.length > 0) {
    for (const dock of removed) clearBrowserRequestsFor(dock);
    drawerDocks.value = drawerDocks.value.filter((entry) => entry.key !== key);
  }
  if (activeTarget?.key === key) activeTarget = null;
  if (activeDockKeyRef.value === key) activeDockKeyRef.value = null;
}

// ── per-session access for the terminal handoff ──────────────────────────────

/** The drawer entry for one session (or the active one when `sessionId` is absent). */
export function dockForSession(
  sessionId: string | null | undefined,
  workspace: WorkspaceInfo | null,
): DrawerDock | undefined {
  if (!sessionId) return activeDockEntry();
  return drawerDocks.value.find(
    (entry) => entry.key === drawerDockKey(sessionId, workspace),
  );
}

/** The focused pane of one drawer when it holds `toolId`. */
export function focusedPaneIn(
  dock: DrawerDock,
  toolId: ToolId,
): ToolInstance | undefined {
  const tab = dock.tabs.find((candidate) => candidate.id === dock.activeTabId);
  return tabPanes(tab).find(
    (instance) => instance.id === dock.focusedId && instance.toolId === toolId,
  );
}

/** Every pane instance of one drawer, in tab order. */
export function panesIn(dock: DrawerDock): ToolInstance[] {
  return dock.tabs.flatMap((tab) => tabPanes(tab));
}

/** Activates a tab inside one drawer without making that drawer active. */
export function activateTabInDock(dock: DrawerDock, tabId: string): void {
  activateTabIn(dock, tabId);
}

/** Focuses a pane inside one drawer without making that drawer active. */
export function focusPaneInDock(dock: DrawerDock, paneId: string): void {
  dock.focusedId = paneId;
}
