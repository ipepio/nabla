<script setup lang="ts">
// Left drawer (specs S1-S6 of `odd/tasks/sidebar-rework.md`): the Nabla logo and
// the collapse control (the only one in the shell), the "New session" button
// (S2), the Workspaces header with its three actions (S3), the collapsible
// workspace list with each workspace's sessions (S4-S6) and the settings dialog
// in the footer.
//
// It owns the workspace data flow and the session *index* it shows; the
// selection is lifted to App.vue through `select`, which feeds ChatPanel, and the
// active session lives in the shared `src/lib/session-store.ts` (task N1).
// Preferences live in `components/settings/SettingsDialog.vue`, which the footer's
// gear button opens; the drawer only keeps the open flag.
import { computed, defineAsyncComponent, inject, onMounted, onUnmounted, ref, watch } from "vue";
import { REMOTE_DRAWER } from './remote/desktop-drawer';
import {
  ArrowDownToLineIcon,
  CheckIcon,
  CirclePlusIcon,
  ChevronRightIcon,
  FolderPlusIcon,
  PanelLeftIcon,
  RefreshCwIcon,
  SearchIcon,
  SettingsIcon,
  SlidersHorizontalIcon,
  MonitorSmartphoneIcon,
} from "@lucide/vue";
import { open as openFolderDialog } from "@tauri-apps/plugin-dialog";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarHeader,
  SidebarMenu,
  SidebarMenuItem,
  SidebarTrigger,
  useSidebar,
} from "@/components/ui/sidebar";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
const RemotePanel = defineAsyncComponent(() => import('@/components/remote/RemotePanel.vue'));
const RemoteWorkspaceGroups = defineAsyncComponent(() => import('@/components/remote/RemoteWorkspaceGroups.vue'));
const remote = inject(REMOTE_DRAWER)!;
const { remoteOpen, localsOpen, pins: remotePins, current: remoteSpace } = remote;
// Escape inside a question belongs to its own picker (back from a draft,
// or cancel the question), not to the containing dialog.
function keepQuestionOpen(event: KeyboardEvent) {
  if (event.target instanceof Element && event.target.closest('[data-nabla-question]')) event.preventDefault();
}
const SettingsDialog = defineAsyncComponent(
  () => import("@/components/settings/SettingsDialog.vue"),
);
const UpdateDialog = defineAsyncComponent(
  () => import("@/components/UpdateDialog.vue"),
);
import SessionsList from "@/components/sidebar/SessionsList.vue";
import { createWorkspaceSelection } from "@/components/sidebar/workspace-selection";
import WorkspaceRow from "@/components/sidebar/WorkspaceRow.vue";
import {
  applyPinnedOrder,
  movePinnedWorkspace,
  pinnedIdsOf,
  stepPinnedWorkspace,
  type DropPosition,
} from "@/components/sidebar/pinned-order";
import { useAppearance } from "@/lib/appearance";
import { themedBrand } from "@/lib/brand";
import { locale, t } from "@/lib/i18n";
import { CalendarClockIcon, InboxIcon } from "@lucide/vue";
import { sessionRefresh } from "@/lib/session-refresh";
import {
  applyUpdateCheckOutcome,
  beginUpdateCheck,
  canCheckForUpdate,
  idleUpdateCheck,
  type UpdateCheckOutcome,
  type UpdateCheckState,
} from "@/lib/update-check";
import {
  activeSession,
  activeSessionTitle,
  busyIds,
  enqueuePrompt,
  hibernateIdleSession,
  liveIds,
  newSession,
  recordSessionStatus,
  refreshLiveSessions,
  removeSession,
  selectSession,
  sendUserTurn,
  sessionGeneration,
} from "@/lib/session-store";
import {
  openSubagentId,
  isSubagentActive,
  subagentChildrenOf,
  openSubagentView,
  syncWorkspaceSubagents,
} from "@/lib/subagent-store";
import { forgetSessionDock, forgetWorkspaceDock } from "@/components/tools/dock";
import {
  addWorkspace,
  checkForUpdate,
  commandErrorMessage,
  deleteSession,
  listSessions,
  listSkills,
  listWorkspaces,
  removeWorkspace,
  renameSession,
  renameWorkspace,
  reorderPinnedWorkspaces,
  setWorkspacePinned,
  stopSession,
  subscribeWorkspacesChanged,
  touchWorkspace,
} from "../contracts/commands";
import type {
  SessionSummary,
  SubagentSession,
  UpdateInfo,
  WorkspaceInfo,
} from "../contracts/types";

const props = defineProps<{ activeWorkspaceId: number | null; taskWaiting?: Record<number, number>; pendingCount?: number }>();
const emit = defineEmits<{
  select: [workspace: WorkspaceInfo | null];
  tasks: [workspace: WorkspaceInfo];
  requests: [];
  showChat: [];
  sessionDeleted: [sessionId: string];
}>();

const workspaces = ref<WorkspaceInfo[]>([]);
const workspacesLoading = ref(false);
const search = ref("");
/** S3: the magnifier toggles the search field instead of it always taking room. */
const searchOpen = ref(false);
/**
 * S3: the sliders button toggles edit mode. This unit only stores the flag and
 * reflects it on the rows (their actions stay visible); the rename/delete
 * dialogs land in the next unit.
 */
const editMode = ref(false);
// The space whose pin request is in flight, so its button cannot double-fire.
const pinPendingId = ref<number | null>(null);
// A pinned-order write is in flight, so drag/menu moves cannot overlap.
const reorderingPinned = ref(false);
// The pinned row currently being dragged, for the row's visual state.
const draggingWorkspaceId = ref<number | null>(null);
const adding = ref(false);
/** A `start_session` call is in flight, so the button cannot spawn two pis. */
const creating = ref(false);
const workspaceError = ref<string | null>(null);

/**
 * L4: how often the drawer re-asks which sessions have a live process. The
 * stream already updates the list on every lifecycle event, so this is only a
 * slow safety net for a runtime that never reported one.
 */
const LIVE_POLL_MS = 5000;
let livePollHandle: number | null = null;

/**
 * S5: how often the open session lists re-read their index. A session finishing
 * a turn in another workspace — or one started elsewhere — changes `updated_at`
 * and therefore the order, and nothing in this drawer is told about it, so the
 * list has to ask. `list_sessions` is a SQLite read over an indexed table, so
 * this stays cheap; it is never shorter than the human can perceive.
 */
const SESSION_POLL_MS = 15_000;
let sessionPollHandle: number | null = null;

/** S5: ids of the workspaces whose session list is open. */
const expandedIds = ref<number[]>([]);
/** S5: the sessions of each workspace, keyed by workspace id. */
const sessionsByWorkspace = ref<Record<number, SessionSummary[]>>({});
/**
 * S5: how many `list_sessions` requests are still in flight per workspace. A
 * count, not a flag, so the indicator stays on for the whole burst instead of
 * flickering off between two requests of the same workspace.
 */
const sessionsPending = ref<Record<number, number>>({});
const sessionsErrors = ref<Record<number, string>>({});
/**
 * S5: per-workspace request sequence. Every fetch stamps a new number and a
 * response may only be applied while its number is still the newest one for
 * that workspace, so a slow older `list_sessions` can never overwrite the list
 * a newer request already landed (the stale-response race behind the reorder
 * that never showed up: send touches `updated_at`, the second response wins).
 */
const sessionRequestSequence = new Map<number, number>();
/**
 * A row action (pause / delete) that failed, per workspace. Kept apart from the
 * fetch error so the list still renders: an action must never break it.
 */
const sessionActionErrors = ref<Record<number, string>>({});

// The brand mark is theme-aware: the white-on-dark variant on the dark palette
// and its black-on-light sibling otherwise, so a theme switch switches the logo
// too. `logoFailed` keeps the ∇ fallback while an asset is missing (S7).
const logoFailed = ref(false);
const { isDark } = useAppearance();
// Referenced as a runtime URL (not a static asset import) because Vite fails the
// build for a missing asset, and the file is expected to be missing at first.
const logoSource = computed(() => themedBrand("mark", isDark.value));
// Wordmark only (no mark): the header composes mark + wordmark side by side, so
// it must never show the combined asset (that would duplicate the mark).
const wordmarkFailed = ref(false);
const wordmarkSource = computed(() => themedBrand("wordmark", isDark.value));
// `SidebarTrigger` renders a fixed icon, so the collapsed state needs the raw
// toggle: there the app mark *is* the expand control.
const { toggleSidebar } = useSidebar();

// S1 of `settings-dialog.md`: the drawer's gear button opens the two-pane
// settings dialog, which owns the preference reads and writes. Mounted lazily
// on first open so the settings bundle is never parsed during app startup.
const settingsOpen = ref(false);
const settingsLoaded = ref(false);
function openSettings() {
  settingsLoaded.value = true;
  settingsOpen.value = true;
}

const isMac =
  typeof navigator !== "undefined" &&
  /mac/i.test(navigator.platform || navigator.userAgent);
const newSessionShortcut = isMac ? "⌘ N" : "Ctrl+N";

const selection = createWorkspaceSelection({
  current: () => props.activeWorkspaceId,
  focus: handleSelectWorkspace,
  rows: sessionsFor,
  // A pending count can include superseded reads. Give a new selection its
  // own winning request; the expansion watcher skips it while it is in flight.
  request: id => { void loadSessions(id); },
});
const { openingWorkspaceId, retrySessionLookup } = selection;
watch(remote.active, selected => { if (selected) selection.cancel(); });
const lookupFailed = computed(() => {
  const id = openingWorkspaceId.value;
  return id !== null && !sessionsLoadingFor(id) && sessionsErrors.value[id] !== undefined;
});
watch(() => props.activeWorkspaceId, id => {
  if (id !== openingWorkspaceId.value) selection.cancel();
});
defineExpose({ openSettings, handleNewSession, openingWorkspaceId, lookupFailed, retrySessionLookup });
// S6 (next unit): the ⋯ menu's edit item opens this read-only placeholder.
const editOpen = ref(false);
const editingWorkspace = ref<WorkspaceInfo | null>(null);
const editWorkspaceName = ref("");
const savingWorkspaceRename = ref(false);

/**
 * `add_workspace` rejects with a plain Display string. The one rejection worth
 * translating is the store's UNIQUE constraint on `path`: the raw SQLite text
 * ("store sqlite error: UNIQUE constraint failed: workspaces.path") tells a user
 * nothing about what to do next.
 */
function addErrorMessage(cause: unknown): string {
  const message = commandErrorMessage(cause);
  // The SQLite rejection is the only one this path translates; the rest are
  // backend messages rendered as they arrive.
  if (message.includes("UNIQUE constraint failed")) {
    return t("sidebar.duplicatePath");
  }
  return message;
}

/**
 * S3/S4: the search text narrows the loaded list by name or by path. The order
 * stays the server's (pinned rows in their slots, unpinned by recency).
 */
const visibleWorkspaces = computed<WorkspaceInfo[]>(() => {
  const query = search.value.trim().toLowerCase();
  if (query === "") return workspaces.value;
  return workspaces.value.filter(
    (workspace) =>
      workspace.name.toLowerCase().includes(query) ||
      workspace.path.toLowerCase().includes(query),
  );
});

/**
 * v7: reordering only makes sense over the full, unfiltered list. A search
 * result is a subset, so its indices do not describe the pinned slots and a
 * move there would be ambiguous; the menu/drag affordances stay off until the
 * search is cleared.
 */
const pinnedReorderEnabled = computed(() => search.value.trim() === "");

async function refreshWorkspaces() {
  workspacesLoading.value = true;
  try {
    workspaces.value = await listWorkspaces();
    workspaceError.value = null;
    // Keep the selection valid and current: drop it if the active row
    // disappeared (otherwise the chat would hold a deleted workspace), and
    // re-emit the refreshed row so pinned/lastUsedAt changes reach App.vue.
    const active = workspaces.value.find((w) => w.id === props.activeWorkspaceId);
    emit("select", active ?? workspaces.value[0] ?? null);
  } catch (cause) {
    workspaceError.value = commandErrorMessage(cause);
  } finally {
    workspacesLoading.value = false;
  }
}

/**
 * S8: selecting is also a usage signal. The selection lands immediately, then
 * `touch_workspace` records it and the refresh re-sorts the unpinned rows by
 * recency; pinned rows stay in their slots.
 */
async function handleSelectWorkspace(workspace: WorkspaceInfo) {
  emit("select", workspace);
  try {
    await touchWorkspace(workspace.id);
    await refreshWorkspaces();
  } catch (cause) {
    workspaceError.value = commandErrorMessage(cause);
  }
}

/**
 * S5: a row click selects the workspace and opens its most recent session when
 * it has one (preferring a live session if any, else the newest by `updatedAt`);
 * when the workspace has no sessions yet, no session is selected so the chat
 * lands on the New Session screen.
 */
function handleActivateWorkspace(workspace: WorkspaceInfo) {
  if (consumeSuppressedActivation()) return;
  const switching = !!remoteSpace.value || workspace.id !== props.activeWorkspaceId;
  emit('showChat');
  if (switching) {
    if (!isExpanded(workspace.id)) {
      expandedIds.value = [...expandedIds.value, workspace.id];
    }
    selection.open(workspace);
    return;
  }
  toggleExpanded(workspace.id);
  if (isExpanded(workspace.id)) selection.open(workspace);
  else selection.cancel();
}

function isExpanded(workspaceId: number): boolean {
  return expandedIds.value.includes(workspaceId);
}

function toggleExpanded(workspaceId: number) {
  expandedIds.value = isExpanded(workspaceId)
    ? expandedIds.value.filter((id) => id !== workspaceId)
    : [...expandedIds.value, workspaceId];
}

/** S5: the cached sessions of a workspace, empty until its first fetch lands. */
function sessionsFor(workspaceId: number): SessionSummary[] {
  const cached = sessionsByWorkspace.value[workspaceId] ?? [];
  // Defensive ordering: the query already sorts by activity, but sorting here
  // too means any refresh — poll, send or turn end — lands in the right order
  // even if a response arrives out of band. `updatedAt` is ISO-8601, so the
  // string comparison is the chronological one.
  return cached.toSorted((a, b) => {
    if (a.updatedAt === b.updatedAt) return b.id - a.id;
    return a.updatedAt < b.updatedAt ? 1 : -1;
  });
}

function sessionActionErrorFor(workspaceId: number): string | null {
  return sessionActionErrors.value[workspaceId] ?? null;
}

/** One row action failed: say so under the rows instead of throwing. */
function setSessionActionError(workspaceId: number, message: string | null) {
  const next = { ...sessionActionErrors.value };
  if (message === null) {
    delete next[workspaceId];
  } else {
    next[workspaceId] = message;
  }
  sessionActionErrors.value = next;
}

function sessionsLoadingFor(workspaceId: number): boolean {
  return (sessionsPending.value[workspaceId] ?? 0) > 0;
}

/** One more request is in flight: the indicator stays on until the last lands. */
function markSessionRequestStarted(workspaceId: number) {
  sessionsPending.value = {
    ...sessionsPending.value,
    [workspaceId]: (sessionsPending.value[workspaceId] ?? 0) + 1,
  };
}

function markSessionRequestSettled(workspaceId: number) {
  const remaining = (sessionsPending.value[workspaceId] ?? 1) - 1;
  const next = { ...sessionsPending.value };
  if (remaining > 0) {
    next[workspaceId] = remaining;
  } else {
    delete next[workspaceId];
  }
  sessionsPending.value = next;
}

/** The response's sequence is still the newest one requested for its workspace. */
function isLatestSessionRequest(workspaceId: number, sequence: number): boolean {
  return sessionRequestSequence.get(workspaceId) === sequence;
}

/**
 * S5: whether an incoming index is the one already on screen — same sessions,
 * in the same order, each with the same `updatedAt`. The poll runs every
 * `SESSION_POLL_MS`, so an answer that changes nothing must not touch the
 * reactive state: the rows keep their identity and do not re-render.
 *
 * `updatedAt` is part of the comparison because it is both the sort key and the
 * age label: a turn that completed without reordering the rows still moved it.
 */
function sameSessionList(current: SessionSummary[], next: SessionSummary[]): boolean {
  if (current.length !== next.length) return false;
  return current.every((session, index) => {
    const incoming = next[index];
    return (
      session.id === incoming.id &&
      session.updatedAt === incoming.updatedAt &&
      session.title === incoming.title
    );
  });
}

/**
 * S5: reads one workspace's session index. `list_sessions` is the only source;
 * the cache exists so the list keeps rendering while a refresh is in flight.
 *
 * Every call starts its own request — a refresh is never coalesced away or
 * dropped because another one was running — and the newest one always wins:
 * responses are applied only when they belong to the latest request of that
 * workspace, so the older, slower answer (the one carrying the pre-send order)
 * is discarded instead of overwriting it.
 */
async function loadSessions(workspaceId: number): Promise<SessionSummary[] | null> {
  const sequence = (sessionRequestSequence.get(workspaceId) ?? 0) + 1;
  sessionRequestSequence.set(workspaceId, sequence);
  markSessionRequestStarted(workspaceId);
  try {
    const list = await listSessions(workspaceId);
    // Late answer of a superseded request: the newer one already decided.
    if (!isLatestSessionRequest(workspaceId, sequence)) return null;
    // The cache of a collapsed (or removed) workspace was already dropped; a
    // leftover response must not refill it.
    if (!isExpanded(workspaceId)) return null;
    // The cache is only replaced once the answer is known, and only when it
    // differs: the list never empties while a fetch is in flight, and a poll
    // that returns the same index leaves the state (and the rendered rows) as
    // they were.
    if (!sameSessionList(sessionsByWorkspace.value[workspaceId] ?? [], list)) {
      sessionsByWorkspace.value = { ...sessionsByWorkspace.value, [workspaceId]: list };
    }
    // H4: the children of the chats just listed, so a delegating chat nests them
    // under its row (S2). This is the lazy trigger the sidebar owns: the visible
    // workspace's sessions are exactly the parents worth asking about, and the
    // shared store pushes the answer into every open row.
    void syncWorkspaceSubagents(
      workspaceId,
      list.map((session) => session.id),
    );
    if (sessionsErrors.value[workspaceId] !== undefined) {
      const settledErrors = { ...sessionsErrors.value };
      delete settledErrors[workspaceId];
      sessionsErrors.value = settledErrors;
    }
    if (openingWorkspaceId.value === workspaceId) selection.loaded(workspaceId, sessionsFor(workspaceId));
    return list;
  } catch (cause) {
    if (!isLatestSessionRequest(workspaceId, sequence)) return null;
    selection.loaded(workspaceId, null);
    if (!isExpanded(workspaceId)) return null;
    sessionsErrors.value = {
      ...sessionsErrors.value,
      [workspaceId]: commandErrorMessage(cause),
    };
    return null;
  } finally {
    // Only the last settled request turns the indicator off.
    markSessionRequestSettled(workspaceId);
  }
}

/**
 * S5: fetches every expanded workspace. Expanding and re-expanding both come
 * through here, which is why a re-expand refreshes instead of trusting the
 * cache: a session may have started while the row was closed.
 */
function syncSessions(ids: number[], previous: number[] = []) {
  const prevSet = new Set(previous);
  for (const id of ids) {
    // Only fetch newly expanded workspaces; already-open workspaces keep their
    // cached list instead of firing redundant IPCs whenever another row toggles.
    if (prevSet.has(id) || sessionsLoadingFor(id)) continue;
    void loadSessions(id);
  }
  // Collapsed rows drop their cache so a later expand cannot show a stale list.
  const keep = new Set(ids);
  if (openingWorkspaceId.value !== null && !keep.has(openingWorkspaceId.value)) selection.cancel();
  sessionsByWorkspace.value = Object.fromEntries(
    Object.entries(sessionsByWorkspace.value).filter(([key]) => keep.has(Number(key))),
  );
}

watch(expandedIds, syncSessions);

/**
 * S5: keeps every *open* session list current, so the drawer reorders on its
 * own while it is visible. It goes through `loadSessions`, which owns the
 * per-workspace sequence guard and the pending counter, so a poll answer is
 * never newer than the send-triggered refresh it races with and never runs on
 * top of a fetch already in flight.
 *
 * A hidden document is paused: the human cannot see the list, and coming back
 * refreshes once immediately instead of replaying the missed ticks.
 */
watch(localsOpen, open => { if (open) pollExpandedSessions(); });
function pollExpandedSessions() {
  if (!localsOpen.value || document.visibilityState !== "visible") return;
  for (const workspaceId of expandedIds.value) {
    // Nothing is open for this workspace when a fetch is already running; a
    // second request would only queue a redundant answer behind the first.
    if (sessionsLoadingFor(workspaceId)) continue;
    void loadSessions(workspaceId);
  }
}

/** Coming back from a hidden document refreshes once, right away. */
function handleVisibilityChange() {
  if (document.visibilityState === "visible") pollExpandedSessions();
}

// N1: a new session (from the button or from the composer's first send) changes
// what an open list must show, exactly like a finished turn does. The drawer used
// to answer every index change by dropping the whole cache and refetching every
// open workspace; it now asks the planner which open list actually changed (S2 of
// `drawer-responsiveness-oauth.md`).
//
// What is deliberately unchanged: the refresh still goes through `loadSessions`,
// which owns the per-workspace sequence guard, the pending counter and the
// replace-only-when-it-differs rule — so the rows on screen are kept while the
// re-read is in flight and replaced only when a different index lands. Nothing
// clears `sessionsByWorkspace` here any more: a turn landing in one workspace must
// not blank the rows of the others.
function applySessionRefresh() {
  const plan = sessionRefresh.takePlan(expandedIds.value);
  for (const workspaceId of plan.workspaces) void loadSessions(workspaceId);
}

// Activity (a prompt sent, a turn finished, a session created) arrives through
// the planner's signal; the index-shape counter is watched too, so a creation or a
// cleared selection still reaches the open lists.
watch(sessionRefresh.signal, applySessionRefresh);
watch(sessionGeneration, applySessionRefresh);

/** S2: creates a session for the selected workspace — the one creation path. */
async function handleNewSession() {
  if (remoteSpace.value) return remote.start(remoteSpace.value);
  const workspace = workspaces.value.find((w) => w.id === props.activeWorkspaceId);
  if (workspace === undefined || creating.value) return;
  localsOpen.value = true;
  selection.cancel();
  emit("showChat");
  creating.value = true;
  workspaceError.value = null;
  try {
    // Same usage signal the selection path records; the list itself is not
    // re-sorted under the pointer here, only on the next select or add.
    // Capture the selection at the click, not after a slow usage write. A
    // later navigation must win even if both destinations have no session.
    void touchWorkspace(workspace.id).catch(cause => {
      if (props.activeWorkspaceId === workspace.id) workspaceError.value = commandErrorMessage(cause);
    });
    await newSession(workspace.id, () => !remoteSpace.value && props.activeWorkspaceId === workspace.id);
    // S5: open the row so the session it just created is visible.
    if (!isExpanded(workspace.id)) {
      expandedIds.value = [...expandedIds.value, workspace.id];
    }
  } catch (cause) {
    workspaceError.value = commandErrorMessage(cause);
  } finally {
    creating.value = false;
  }
}

/**
 * L4: selecting a session in the list makes it the active session and focuses
 * its workspace, so the chat is never showing one workspace while its session
 * belongs to another. The store does the rest — opening the process on demand
 * when it is not live (S3), reusing it when it is (S5) and seeding the
 * transcript from pi's file. Any session that was running before keeps running
 * (S4): this path never stops anything.
 */
function handleOpenSession(workspace: WorkspaceInfo, session: SessionSummary) {
  emit("showChat");
  selection.open(workspace, session);
}

/** S3: pin/unpin one row; the refreshed server list is the source of truth. */
async function handleTogglePin(workspace: WorkspaceInfo) {
  if (pinPendingId.value !== null) return;
  pinPendingId.value = workspace.id;
  workspaceError.value = null;
  try {
    await setWorkspacePinned(workspace.id, !workspace.pinned);
    await refreshWorkspaces();
  } catch (cause) {
    workspaceError.value = commandErrorMessage(cause);
  } finally {
    pinPendingId.value = null;
  }
}

/** v7: a pinned row can be dragged/moved only over the full list. */
function workspaceCanReorder(workspace: WorkspaceInfo): boolean {
  return pinnedReorderEnabled.value && workspace.pinned;
}

/** Whether `workspace` has a pinned neighbour in that direction. */
function workspaceCanMove(
  workspace: WorkspaceInfo,
  direction: "up" | "down",
): boolean {
  if (!workspaceCanReorder(workspace)) return false;
  const ids = pinnedIdsOf(workspaces.value);
  const index = ids.indexOf(workspace.id);
  if (index === -1) return false;
  return direction === "up" ? index > 0 : index < ids.length - 1;
}

/**
 * v7: persists one new pinned ID sequence. The optimistic list already applies
 * it to the pinned slots so the row moves under the pointer; the command's
 * answer replaces it with the store's truth. A failed write rolls the list back.
 */
async function commitPinnedOrder(nextPinnedIds: number[] | null) {
  if (
    nextPinnedIds === null ||
    reorderingPinned.value ||
    !pinnedReorderEnabled.value
  ) {
    return;
  }
  const previous = workspaces.value;
  workspaces.value = applyPinnedOrder(previous, nextPinnedIds);
  reorderingPinned.value = true;
  workspaceError.value = null;
  try {
    const next = await reorderPinnedWorkspaces(nextPinnedIds);
    workspaces.value = next;
    const active = next.find((workspace) => workspace.id === props.activeWorkspaceId);
    emit("select", active ?? next[0] ?? null);
  } catch (cause) {
    workspaces.value = previous;
    workspaceError.value = commandErrorMessage(cause);
  } finally {
    reorderingPinned.value = false;
  }
}

function handleMovePinnedUp(workspace: WorkspaceInfo) {
  void commitPinnedOrder(
    stepPinnedWorkspace(workspaces.value, workspace.id, "up"),
  );
}

function handleMovePinnedDown(workspace: WorkspaceInfo) {
  void commitPinnedOrder(
    stepPinnedWorkspace(workspaces.value, workspace.id, "down"),
  );
}

const DRAG_THRESHOLD_PX = 4;
interface PinnedDrag {
  id: number;
  startX: number;
  startY: number;
  moved: boolean;
}
let pinnedDrag: PinnedDrag | null = null;
/** Set when a drag ends, so its trailing click does not select or expand a row. */
let suppressWorkspaceActivate = false;
let suppressActivateTimer: number | null = null;

function stopPinnedDrag() {
  window.removeEventListener("pointermove", handlePinnedDragMove);
  window.removeEventListener("pointerup", handlePinnedDragEnd);
  window.removeEventListener("pointercancel", handlePinnedDragCancel);
  pinnedDrag = null;
  draggingWorkspaceId.value = null;
  document.body.style.userSelect = "";
}

/** A drag only matters once the pointer left its click slop. */
function handlePinnedDragStart(workspace: WorkspaceInfo, event: PointerEvent) {
  if (!workspaceCanReorder(workspace) || event.button !== 0) return;
  stopPinnedDrag();
  pinnedDrag = {
    id: workspace.id,
    startX: event.clientX,
    startY: event.clientY,
    moved: false,
  };
  window.addEventListener("pointermove", handlePinnedDragMove);
  window.addEventListener("pointerup", handlePinnedDragEnd);
  window.addEventListener("pointercancel", handlePinnedDragCancel);
}

function handlePinnedDragMove(event: PointerEvent) {
  const drag = pinnedDrag;
  if (drag === null) return;
  if (!drag.moved) {
    const distance = Math.hypot(
      event.clientX - drag.startX,
      event.clientY - drag.startY,
    );
    if (distance < DRAG_THRESHOLD_PX) return;
    drag.moved = true;
    draggingWorkspaceId.value = drag.id;
    document.body.style.userSelect = "none";
  }
  event.preventDefault();
}

function handlePinnedDragCancel() {
  stopPinnedDrag();
}

/**
 * The pinned row under the pointer, with the row's midpoint deciding whether
 * the drop lands before or after it. Unpinned rows are never drop targets:
 * reordering must not pull an unpinned row into the pinned slots.
 */
function pinnedDropTargetAt(
  clientX: number,
  clientY: number,
): { id: number; position: DropPosition } | null {
  const element = document.elementFromPoint(clientX, clientY);
  const row = element?.closest<HTMLElement>("[data-workspace-id]");
  if (!row) return null;
  const id = Number(row.dataset.workspaceId);
  const workspace = workspaces.value.find((item) => item.id === id);
  if (workspace === undefined || !workspace.pinned) return null;
  const rect = row.getBoundingClientRect();
  const position: DropPosition =
    clientY < rect.top + rect.height / 2 ? "before" : "after";
  return { id, position };
}

function handlePinnedDragEnd(event: PointerEvent) {
  const drag = pinnedDrag;
  const moved = drag?.moved === true;
  if (drag !== null && moved) {
    // The click that follows pointerup is the end of this drag, not a row click.
    suppressWorkspaceActivate = true;
    if (suppressActivateTimer !== null) {
      window.clearTimeout(suppressActivateTimer);
    }
    suppressActivateTimer = window.setTimeout(() => {
      suppressWorkspaceActivate = false;
      suppressActivateTimer = null;
    }, 0);

    const target = pinnedDropTargetAt(event.clientX, event.clientY);
    if (target !== null && target.id !== drag.id) {
      void commitPinnedOrder(
        movePinnedWorkspace(
          workspaces.value,
          drag.id,
          target.id,
          target.position,
        ),
      );
    }
  }
  stopPinnedDrag();
}

function consumeSuppressedActivation(): boolean {
  if (!suppressWorkspaceActivate) return false;
  suppressWorkspaceActivate = false;
  if (suppressActivateTimer !== null) {
    window.clearTimeout(suppressActivateTimer);
    suppressActivateTimer = null;
  }
  return true;
}

/**
 * Per-session "Pause": the existing `stop_session`. The row, its transcript and
 * its index entry stay; only the pi process goes, so re-selecting the session
 * opens it again on the same file.
 */
async function handlePauseSession(
  workspace: WorkspaceInfo,
  session: SessionSummary,
) {
  setSessionActionError(workspace.id, null);
  try {
    await stopSession(workspace.id, session.id);
    recordSessionStatus(String(session.id), "stopped", null);
    await refreshLiveSessions();
  } catch (cause) {
    setSessionActionError(workspace.id, commandErrorMessage(cause));
  }
}

/**
 * Per-session "Delete", after the list's own confirmation: Rust stops any live
 * process, archives the transcript and drops the index row; the store forgets
 * the session and the list is re-read from the index. On failure the message
 * lands under the rows — the list itself never breaks.
 */
async function handleDeleteSession(
  workspace: WorkspaceInfo,
  session: SessionSummary,
) {
  setSessionActionError(workspace.id, null);
  try {
    await deleteSession(session.id);
    const id = String(session.id);
    forgetSessionDock(id);
    emit("sessionDeleted", id);
    removeSession(session.id);
    await loadSessions(workspace.id);
  } catch (cause) {
    setSessionActionError(workspace.id, commandErrorMessage(cause));
  }
}

async function handleRenameSession(
  workspace: WorkspaceInfo,
  payload: { session: SessionSummary; title: string },
) {
  setSessionActionError(workspace.id, null);
  const trimmed = payload.title.trim();
  if (trimmed === "") return;
  try {
    await renameSession(payload.session.id, trimmed);
    if (activeSession.value?.sessionId === String(payload.session.id)) {
      activeSessionTitle.value = trimmed;
    }
    await loadSessions(workspace.id);
  } catch (cause) {
    setSessionActionError(workspace.id, commandErrorMessage(cause));
  }
}

/**
 * H4 of `odd/tasks/subagent-helpers.md`: a child row opens the read-only view of
 * that child — never a conversation, and never through `selectSession` for the
 * child itself (a child is not a chat Nabla runs; selecting it would spawn a pi for
 * its file).
 *
 * The parent chat is focused only when its pi is already live, and that is the
 * reason for the guard below: selecting a stopped session spawns one, and a click on
 * a child must not be a spawn path. When the parent is not live the view still opens
 * and the back control returns to whatever chat is on screen.
 */
function handleOpenSubagent(
  workspace: WorkspaceInfo,
  opened: { child: SubagentSession; parent: SessionSummary },
) {
  const parent = opened.parent;
  const child = opened.child;
  emit('showChat');
  selection.cancel();
  if (workspace.id !== props.activeWorkspaceId) void handleSelectWorkspace(workspace);
  const parentId = String(parent.id);
  if (activeSession.value?.sessionId !== parentId && liveIds.value.includes(parentId)) {
    // Selection lands synchronously. Do not wait for transcript loading before
    // opening the child, or an older click could cover a subsequent selection.
    void selectSession(parent);
  }
  openSubagentView(child, parentId, workspace.id);
}

/**
 * S3: the header's folder button. The native folder picker is the whole add
 * flow; cancelling the dialog is not an error, so it silently does nothing. The
 * name is never sent: the store derives it from the path (S6's default).
 */
async function handleBrowseFolder() {
  if (adding.value) return;
  workspaceError.value = null;
  let selected: string | string[] | null;
  try {
    selected = await openFolderDialog({
      directory: true,
      multiple: false,
      title: t("sidebar.chooseFolder"),
    });
  } catch (cause) {
    workspaceError.value = commandErrorMessage(cause);
    return;
  }
  const path = Array.isArray(selected) ? selected[0] : selected;
  if (!path) return;
  await addWorkspaceAndSelect(path, null);
}

/** Create the row, refresh, and select it — adding a workspace is an intent. */
async function addWorkspaceAndSelect(path: string, name: string | null) {
  adding.value = true;
  workspaceError.value = null;
  try {
    const created = await addWorkspace(path, name);
    await refreshWorkspaces();
    const added = workspaces.value.find((w) => w.id === created.id) ?? created;
    localsOpen.value = true;
    emit('showChat');
    emit("select", added);
  } catch (cause) {
    workspaceError.value = addErrorMessage(cause);
  } finally {
    adding.value = false;
  }
}

async function handleRemoveWorkspace(workspace: WorkspaceInfo) {
  workspaceError.value = null;
  try {
    await removeWorkspace(workspace.id);
    forgetWorkspaceDock(workspace.path);
    // The row is gone: drop its cached sessions and its expansion as well.
    expandedIds.value = expandedIds.value.filter((id) => id !== workspace.id);
    delete sessionsByWorkspace.value[workspace.id];
    delete sessionsErrors.value[workspace.id];
    // Its revision cannot describe anything any more, so a re-created workspace
    // never inherits the activity of the row that was removed.
    sessionRefresh.forget(workspace.id);
    // H4: its children go with it. An empty list prunes every parent the store was
    // holding for this workspace, so nothing keeps polling children nobody lists.
    void syncWorkspaceSubagents(workspace.id, []);
    // `refreshWorkspaces` replaces the selection when the active row is gone.
    await refreshWorkspaces();
  } catch (cause) {
    workspaceError.value = commandErrorMessage(cause);
  }
}

/**
 * S6: the ⋯ menu's edit item. Rename/alias and the delete confirmation are the
 * next unit's work; until then this opens a read-only dialog that shows exactly
 * what the store holds, so nothing is silently pretended.
 */
const WorktreesDialog = defineAsyncComponent(
  () => import("./sidebar/WorktreesDialog.vue"),
);
const worktreesOpen = ref(false);
const worktreesWorkspace = ref<WorkspaceInfo | null>(null);
let unsubscribeWorkspacesChanged: (() => void) | null = null;
let sidebarDisposed = false;

function openWorktreesDialog(workspace: WorkspaceInfo) {
  worktreesWorkspace.value = workspace;
  worktreesOpen.value = true;
}

async function handleOpenWorktreeWorkspace(payload: {
  workspace: WorkspaceInfo;
  startDockerSkill?: boolean;
}) {
  await refreshWorkspaces();
  const found =
    workspaces.value.find((w) => w.id === payload.workspace.id) ??
    payload.workspace;
  emit('showChat');
  emit("select", found);
  if (!expandedIds.value.includes(found.id)) {
    expandedIds.value = [...expandedIds.value, found.id];
  }
  if (!payload.startDockerSkill) return;

  try {
    const skills = await listSkills(found.id);
    const dockerSkill = skills.find((s) => s.name === "worktree-docker");
    const prompt =
      dockerSkill?.prompt ??
      "Use `skill_get` to load `worktree-docker` and follow it to start an isolated Docker Compose preview for this worktree and open it in Nabla's Browser.";
    const started = await newSession(found.id);
    if (started.status === "spawning") {
      enqueuePrompt(started.sessionId, prompt, found.id, [], "/worktree-docker");
    } else {
      await sendUserTurn(started.sessionId, found.id, prompt, [], "/worktree-docker");
    }
  } catch (cause) {
    workspaceError.value = commandErrorMessage(cause);
  }
}

function handleWorktreeRemoved(payload: { path: string; workspaceId: number | null }) {
  forgetWorkspaceDock(payload.path);
  if (payload.workspaceId !== null) {
    expandedIds.value = expandedIds.value.filter((id) => id !== payload.workspaceId);
    delete sessionsByWorkspace.value[payload.workspaceId];
    delete sessionsErrors.value[payload.workspaceId];
    sessionRefresh.forget(payload.workspaceId);
    void syncWorkspaceSubagents(payload.workspaceId, []);
  }
  void refreshWorkspaces();
}

function openEditDialog(workspace: WorkspaceInfo) {
  editingWorkspace.value = workspace;
  editWorkspaceName.value = workspace.name;
  editOpen.value = true;
}

async function handleSaveWorkspaceRename() {
  const ws = editingWorkspace.value;
  const next = editWorkspaceName.value.trim();
  if (!ws || next === "" || savingWorkspaceRename.value) return;
  savingWorkspaceRename.value = true;
  workspaceError.value = null;
  try {
    await renameWorkspace(ws.id, next);
    await refreshWorkspaces();
    editOpen.value = false;
  } catch (cause) {
    workspaceError.value = commandErrorMessage(cause);
  } finally {
    savingWorkspaceRename.value = false;
  }
}

// ── In-app GitHub Releases updater ─────────────────────────────────────────
const updateInfo = ref<UpdateInfo | null>(null);
const updateAvailable = computed(() => updateInfo.value?.available === true);
// Issue #6: a network failure ends an attempt, it does not close the action.
// The state module keeps `checking` the only disabled state and remembers the
// failure so the button can offer the retry instead of looking inert.
const updateCheck = ref<UpdateCheckState>(idleUpdateCheck());
const checkingUpdate = computed(() => updateCheck.value.checking);
const updateError = computed(() => updateCheck.value.error);
const upToDateFlash = ref(false);
const updateDialogOpen = ref(false);
let updateBootTimer: number | null = null;
let updatePollTimer: number | null = null;
let upToDateTimer: number | null = null;

const updateTooltip = computed(() => {
  if (checkingUpdate.value) return "Checking for updates…";
  if (updateAvailable.value && updateInfo.value) {
    return `Update available: v${updateInfo.value.latestVersion}`;
  }
  if (updateError.value !== null) {
    return `Update check failed: ${updateError.value} — click to retry`;
  }
  if (upToDateFlash.value && updateInfo.value) {
    return `Up to date (v${updateInfo.value.currentVersion})`;
  }
  return "Check for updates";
});

async function runUpdateCheck(interactive: boolean): Promise<void> {
  if (!canCheckForUpdate(updateCheck.value)) return;
  updateCheck.value = beginUpdateCheck();
  // The flash belongs to the previous answer; a retry must show the spinner.
  upToDateFlash.value = false;
  if (upToDateTimer !== null) {
    window.clearTimeout(upToDateTimer);
    upToDateTimer = null;
  }

  let outcome: UpdateCheckOutcome;
  try {
    outcome = { ok: true, info: await checkForUpdate() };
  } catch (cause) {
    // The failure settles the attempt either way. A manual check surfaces the
    // message next to the retry; the silent background poll keeps quiet.
    outcome = { ok: false, error: commandErrorMessage(cause) };
  }
  updateCheck.value = applyUpdateCheckOutcome(outcome, interactive);
  if (!outcome.ok) return;

  updateInfo.value = outcome.info;
  if (outcome.info.available && interactive) {
    updateDialogOpen.value = true;
  } else if (!outcome.info.available && interactive) {
    upToDateFlash.value = true;
    upToDateTimer = window.setTimeout(() => {
      upToDateFlash.value = false;
    }, 3500);
  }
}

function handleUpdateClick(): void {
  if (updateAvailable.value) {
    updateDialogOpen.value = true;
    return;
  }
  // Idle, up to date or failed: the click always starts a whole new check, which
  // is the retry after a network error and needs no restart.
  void runUpdateCheck(true);
}

/** The inline retry next to a failed check; the icon button does the same. */
function retryUpdateCheck(): void {
  void runUpdateCheck(true);
}

onMounted(() => {
  void refreshWorkspaces();
  // The persisted theme is applied by the chat panel at startup (its settings
  // load calls `setMode`); this drawer only opens the settings dialog.
  // L4: which sessions have a live process. Events keep this current (the store
  // updates it on every lifecycle frame); the interval only covers the case the
  // drawer needs after a process started or died while it was not listening.
  void refreshLiveSessions();
  livePollHandle = window.setInterval(() => {
    if (document.visibilityState !== "visible") return;
    void refreshLiveSessions().then(() => hibernateIdleSession((id) =>
      subagentChildrenOf(id).some((child) => isSubagentActive(child.status)),
    ));
  }, LIVE_POLL_MS);
  // S5: the open session lists follow their index on their own (a turn landing
  // in another workspace reorders them), paused while the window is hidden.
  document.addEventListener("visibilitychange", handleVisibilityChange);
  sessionPollHandle = window.setInterval(pollExpandedSessions, SESSION_POLL_MS);
  // Silent background update check (6s after startup + every 6h).
  updateBootTimer = window.setTimeout(() => {
    void runUpdateCheck(false);
  }, 6000);
  updatePollTimer = window.setInterval(() => {
    void runUpdateCheck(false);
  }, 6 * 60 * 60 * 1000);
  void subscribeWorkspacesChanged((payload) => {
    if (payload.removedPath) {
      forgetWorkspaceDock(payload.removedPath);
    }
    void refreshWorkspaces();
  }).then((unlisten) => {
    if (sidebarDisposed) {
      unlisten();
      return;
    }
    unsubscribeWorkspacesChanged = unlisten;
  });
});

onUnmounted(() => {
  selection.cancel();
  sidebarDisposed = true;
  stopPinnedDrag();
  if (suppressActivateTimer !== null) {
    window.clearTimeout(suppressActivateTimer);
    suppressActivateTimer = null;
  }
  if (unsubscribeWorkspacesChanged !== null) {
    unsubscribeWorkspacesChanged();
    unsubscribeWorkspacesChanged = null;
  }
  if (livePollHandle !== null) {
    window.clearInterval(livePollHandle);
    livePollHandle = null;
  }
  if (sessionPollHandle !== null) {
    window.clearInterval(sessionPollHandle);
    sessionPollHandle = null;
  }
  if (updateBootTimer !== null) {
    window.clearTimeout(updateBootTimer);
    updateBootTimer = null;
  }
  if (updatePollTimer !== null) {
    window.clearInterval(updatePollTimer);
    updatePollTimer = null;
  }
  if (upToDateTimer !== null) {
    window.clearTimeout(upToDateTimer);
    upToDateTimer = null;
  }
  document.removeEventListener("visibilitychange", handleVisibilityChange);
});
</script>

<template>
  <Sidebar collapsible="icon">
    <SidebarHeader class="gap-3 overflow-x-hidden px-3 py-3">
      <div class="flex items-center gap-2">
        <!-- Expanded header, one row: [mark] [wordmark] [collapse control].
             The drawer is still the only place with a collapse control (S8). -->
        <div
          class="flex min-w-0 flex-1 items-center gap-2 group-data-[collapsible=icon]:hidden"
        >
          <!-- Brand mark (S7), no text: the wordmark asset sits next to it. -->
          <img
            v-if="!logoFailed"
            :src="logoSource"
            alt=""
            aria-hidden="true"
            class="size-6 shrink-0 rounded-md object-contain"
            @error="logoFailed = true"
          />
          <!-- Nabla glyph fallback: the del operator, the app's namesake. -->
          <span
            v-else
            aria-hidden="true"
            class="text-lg leading-none font-semibold text-primary select-none"
            >∇</span
          >

          <!-- Wordmark only, centered in the gap between mark and trigger, so the
               row never repeats the mark twice. -->
          <span class="flex min-w-0 flex-1 items-center justify-center">
            <img
              v-if="!wordmarkFailed"
              :src="wordmarkSource"
              alt="Nabla"
              class="h-3 w-auto shrink-0 object-contain"
              @error="wordmarkFailed = true"
            />
            <span v-else class="truncate text-xs font-semibold">Nabla</span>
          </span>

          <SidebarTrigger class="shrink-0" />
        </div>

        <!-- Collapsed: the app mark *is* the expand control, so the rail gains
             no extra chrome beyond the logo. -->
        <Button
          variant="ghost"
          size="icon-sm"
          class="group/expand mx-auto hidden group-data-[collapsible=icon]:flex"
          :aria-label="t('sidebar.expand')"
          @click="toggleSidebar"
        >
          <!-- Brand-first at rest; the expand affordance appears on hover and on
               keyboard focus, so the control stays discoverable without the rail
               losing its logo. -->
          <img
            v-if="!logoFailed"
            :src="logoSource"
            alt="Nabla"
            class="size-6 rounded-md object-contain group-hover/expand:hidden group-focus-visible/expand:hidden"
            @error="logoFailed = true"
          />
          <span
            v-else
            aria-hidden="true"
            class="text-lg leading-none font-semibold group-hover/expand:hidden group-focus-visible/expand:hidden"
            >∇</span
          >
          <PanelLeftIcon
            class="hidden group-hover/expand:block group-focus-visible/expand:block"
          />
        </Button>
      </div>

      <!-- S2: New session, full width, just under the header. It creates the
           session for the selected workspace through the shared store, so the
           chat follows it; collapsed, the label gives way to the icon. -->
      <Button
        variant="secondary"
        class="h-9 w-full min-w-0 justify-start gap-2 rounded-lg border border-border bg-secondary px-3 text-xs font-semibold text-secondary-foreground transition-colors hover:border-primary/40 hover:bg-accent group-data-[collapsible=icon]:size-8 group-data-[collapsible=icon]:justify-center group-data-[collapsible=icon]:self-center group-data-[collapsible=icon]:p-0"
        :disabled="remoteSpace ? !remote.control(remoteSpace) || !!remote.starting.value : activeWorkspaceId === null || creating"
        :aria-label="remoteSpace ? t('remote.drawer.new', { name: remoteSpace.name }) : t('sidebar.newSession')"
        @click="handleNewSession"
      >
        <CirclePlusIcon class="size-4 shrink-0 text-primary" aria-hidden="true" />
        <span class="min-w-0 truncate group-data-[collapsible=icon]:hidden">
          {{ t(remoteSpace ? 'remote.drawer.newShort' : 'sidebar.newSession') }}
        </span>
        <kbd
          v-if="!remoteSpace"
          class="ms-auto shrink-0 rounded border border-border bg-card px-1.5 py-0.5 font-mono text-[10px] font-medium text-muted-foreground group-data-[collapsible=icon]:hidden"
        >
          {{ newSessionShortcut }}
        </kbd>
      </Button>
      <Button variant="ghost" size="sm"
        class="relative w-full justify-start gap-2 text-xs group-data-[collapsible=icon]:size-8 group-data-[collapsible=icon]:justify-center group-data-[collapsible=icon]:p-0"
        :aria-label="`${locale === 'es' ? 'Solicitudes pendientes' : 'Pending requests'}: ${pendingCount ?? 0}`"
        @click="emit('requests')">
        <InboxIcon class="size-4 shrink-0" />
        <span class="truncate group-data-[collapsible=icon]:hidden">{{ locale === 'es' ? 'Solicitudes pendientes' : 'Pending requests' }}</span>
        <span v-if="pendingCount" class="ml-auto rounded-full bg-primary px-1.5 text-[10px] font-semibold text-primary-foreground group-data-[collapsible=icon]:absolute group-data-[collapsible=icon]:-top-1 group-data-[collapsible=icon]:-right-1">{{ pendingCount }}</span>
      </Button>
    </SidebarHeader>

    <!-- S1: no separator between the header and the content. -->
    <SidebarContent class="px-2 py-2">
      <!-- S3: section title on the left, the three actions on the right. -->
      <div
        class="flex min-w-0 items-center justify-between gap-1 px-1.5 pt-2 pb-1.5 group-data-[collapsible=icon]:hidden"
      >
        <button type="button" class="flex min-w-0 items-center gap-1 py-1 text-[10px] font-bold tracking-widest text-muted-foreground uppercase hover:text-foreground"
          :aria-expanded="localsOpen" @click="localsOpen = !localsOpen">
          <ChevronRightIcon class="size-3 shrink-0" :class="{ 'rotate-90': localsOpen }" />
          <span class="truncate">{{ t(remotePins.length ? 'remote.drawer.local' : 'sidebar.workspaces') }}</span>
        </button>
        <div class="flex shrink-0 items-center gap-0.5">
          <!-- Search: toggles the field below instead of it always taking room. -->
          <Button
            variant="ghost"
            size="icon-xs"
            class="text-muted-foreground"
            :aria-label="t('sidebar.search')"
            :aria-pressed="searchOpen"
            :aria-expanded="searchOpen"
            @click="searchOpen = !searchOpen || !localsOpen; localsOpen = true"
          >
            <SearchIcon />
          </Button>
          <!-- Edit mode: the flag this unit stores; rows keep their actions
               visible while it is on (the dialogs come next). -->
          <Button
            variant="ghost"
            size="icon-xs"
            :class="editMode ? 'text-foreground' : 'text-muted-foreground'"
            :aria-label="t('sidebar.editMode')"
            :aria-pressed="editMode"
            @click="editMode = !editMode || !localsOpen; localsOpen = true"
          >
            <SlidersHorizontalIcon />
          </Button>
          <!-- Add folder: the native picker, the whole add flow (S3). -->
          <Button
            variant="ghost"
            size="icon-xs"
            class="text-muted-foreground"
            :aria-label="t('sidebar.addWorkspace')"
            :disabled="adding"
            @click="handleBrowseFolder"
          >
            <FolderPlusIcon />
          </Button>
        </div>
      </div>

      <div v-if="searchOpen && localsOpen" class="px-2 pb-1 group-data-[collapsible=icon]:hidden">
        <div class="relative">
          <SearchIcon
            aria-hidden="true"
            class="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground"
          />
          <Input
            v-model="search"
            :aria-label="t('sidebar.search')"
            :placeholder="t('sidebar.searchPlaceholder')"
            class="h-8 pl-7 text-xs"
          />
        </div>
      </div>

      <!-- S5: the collapsible list. The divider that used to sit here was
           removed: the section header already separates the groups. -->
      <div v-show="localsOpen" class="flex shrink-0 flex-col gap-1 px-0.5 pb-1">
        <p
          v-if="workspaces.length === 0 && !workspacesLoading"
          class="px-2 py-1 text-xs text-muted-foreground group-data-[collapsible=icon]:hidden"
        >
          {{ t("sidebar.empty") }}
        </p>
        <!-- Search came back empty: distinct from "no workspaces". -->
        <p
          v-else-if="!workspacesLoading && visibleWorkspaces.length === 0"
          class="px-2 py-1 text-xs text-muted-foreground group-data-[collapsible=icon]:hidden"
        >
          {{ t("sidebar.emptySearch") }}
        </p>

        <SidebarMenu class="gap-1.5">
          <SidebarMenuItem
            v-for="workspace in visibleWorkspaces"
            :key="workspace.id"
            :data-workspace-id="workspace.id"
            class="overflow-hidden rounded-lg border border-sidebar-border bg-card/60 transition-colors group-data-[collapsible=icon]:border-transparent group-data-[collapsible=icon]:bg-transparent"
            :class="[
              !remoteSpace && workspace.id === activeWorkspaceId ? 'border-border bg-card' : '',
              draggingWorkspaceId === workspace.id ? 'opacity-60' : '',
            ]"
          >
            <WorkspaceRow
              :workspace="workspace"
              :active="!remoteSpace && workspace.id === activeWorkspaceId"
              :expanded="isExpanded(workspace.id)"
              :edit-mode="editMode"
              :pin-pending="pinPendingId === workspace.id"
              :can-reorder="workspaceCanReorder(workspace)"
              :can-move-up="workspaceCanMove(workspace, 'up')"
              :can-move-down="workspaceCanMove(workspace, 'down')"
              :dragging="draggingWorkspaceId === workspace.id"
              @activate="handleActivateWorkspace(workspace)"
              @toggle-pin="handleTogglePin(workspace)"
              @move-up="handleMovePinnedUp(workspace)"
              @move-down="handleMovePinnedDown(workspace)"
              @drag-start="handlePinnedDragStart(workspace, $event)"
              @worktrees="openWorktreesDialog(workspace)"
              @edit="openEditDialog(workspace)"
              @remove="handleRemoveWorkspace(workspace)"
            />
            <!-- S5: its sessions, lazily fetched and cached per workspace. -->
            <button
              v-if="isExpanded(workspace.id) || taskWaiting?.[workspace.id]"
              type="button"
              class="flex w-full items-center gap-2 rounded-md py-1.5 pr-3 pl-6 text-xs text-muted-foreground hover:bg-accent hover:text-foreground"
              @click="selection.cancel(); emit('tasks', workspace)"
            >
              <CalendarClockIcon class="size-3.5" />
              {{ locale === 'es' ? 'Tareas' : 'Tasks' }}
              <span v-if="taskWaiting?.[workspace.id]" class="ml-auto text-warning">{{ taskWaiting[workspace.id] }}</span>
            </button>
            <SessionsList
              v-if="isExpanded(workspace.id)"
              :sessions="sessionsFor(workspace.id)"
              :loading="sessionsLoadingFor(workspace.id)"
              :error="sessionsErrors[workspace.id] ?? null"
              :active-session-id="remoteSpace ? null : activeSession?.sessionId ?? null"
              :live-session-ids="liveIds"
              :busy-session-ids="busyIds"
              :open-subagent-id="openSubagentId"
              :action-error="sessionActionErrorFor(workspace.id)"
              @select="handleOpenSession(workspace, $event)"
              @forked="handleOpenSession(workspace, $event); loadSessions(workspace.id)"
              @pause="handlePauseSession(workspace, $event)"
              @rename="handleRenameSession(workspace, $event)"
              @delete="handleDeleteSession(workspace, $event)"
              @open-subagent="handleOpenSubagent(workspace, $event)"
            />
          </SidebarMenuItem>
        </SidebarMenu>
      </div>

      <RemoteWorkspaceGroups v-if="remotePins.length" />
      <Alert v-if="workspaceError" variant="destructive" class="mx-2 mb-2">
        <AlertDescription>{{ workspaceError }}</AlertDescription>
      </Alert>
    </SidebarContent>

    <SidebarFooter class="overflow-x-hidden px-2.5 py-2.5">
      <Button variant="ghost" class="h-8 justify-start gap-2 text-xs text-muted-foreground" :aria-label="t('remote.title')" @click="remoteOpen=true">
        <MonitorSmartphoneIcon /><span class="truncate group-data-[collapsible=icon]:hidden">{{ t('remote.title') }}</span>
      </Button>
      <Dialog v-model:open="remoteOpen">
        <DialogContent class="flex h-[88dvh] w-[94vw] flex-col overflow-hidden p-4 sm:max-w-5xl" @escape-key-down="keepQuestionOpen">
          <DialogTitle class="text-sm">{{ t('remote.title') }}</DialogTitle>
          <DialogDescription class="sr-only">{{ t('remote.help') }}</DialogDescription>
          <RemotePanel v-if="remoteOpen" />
        </DialogContent>
      </Dialog>
      <!-- Issue #6: a failed check is a state to retry from, so the footer keeps
           the reason visible (hover alone is not an offer) and its retry is the
           same check path, not a restart. Hidden in the icon rail, where the
           update button itself is hidden too. -->
      <Alert
        v-if="updateError"
        variant="destructive"
        class="mb-2 group-data-[collapsible=icon]:hidden"
      >
        <AlertDescription class="space-y-2 text-xs">
          <span class="block break-words">Update check failed: {{ updateError }}</span>
          <Button
            type="button"
            variant="outline"
            size="sm"
            :disabled="checkingUpdate"
            @click="retryUpdateCheck"
          >
            Try again
          </Button>
        </AlertDescription>
      </Alert>
      <!-- S1 of `settings-dialog.md`: the gear opens the two-pane settings
           dialog; the icon-only update button sits on the right (hidden when
           collapsed, where a dot on the Settings icon signals an available update). -->
      <div class="flex min-w-0 items-center gap-1">
        <Button
          variant="ghost"
          class="h-8 min-w-0 flex-1 justify-start gap-2 rounded-lg text-xs text-muted-foreground hover:bg-secondary hover:text-foreground"
          :aria-label="t('sidebar.settings')"
          @click="openSettings"
        >
          <span class="relative inline-flex shrink-0">
            <SettingsIcon />
            <span
              v-if="updateAvailable"
              class="hidden group-data-[collapsible=icon]:block absolute -top-0.5 -right-0.5 size-2 rounded-full bg-primary ring-2 ring-sidebar"
              aria-hidden="true"
            />
          </span>
          <span class="min-w-0 truncate group-data-[collapsible=icon]:hidden">
            {{ t("sidebar.settings") }}
          </span>
        </Button>

        <Tooltip>
          <TooltipTrigger as-child>
            <Button
              variant="ghost"
              size="icon-sm"
              class="relative shrink-0 rounded-lg group-data-[collapsible=icon]:hidden"
              :class="
                updateAvailable
                  ? 'border border-primary/40 bg-primary/15 text-primary hover:bg-primary/25 hover:text-primary'
                  : updateError
                    ? 'text-destructive hover:bg-secondary hover:text-destructive'
                    : 'text-muted-foreground hover:bg-secondary hover:text-foreground'
              "
              :disabled="checkingUpdate"
              :aria-label="updateTooltip"
              @click="handleUpdateClick"
            >
              <ArrowDownToLineIcon v-if="updateAvailable" class="size-3.5" />
              <CheckIcon v-else-if="upToDateFlash" class="size-3.5 text-primary" />
              <RefreshCwIcon
                v-else
                class="size-3.5"
                :class="checkingUpdate ? 'animate-spin' : ''"
              />
              <span
                v-if="updateAvailable"
                class="nabla-status-pulse absolute -top-0.5 -right-0.5 size-2 rounded-full bg-primary"
                aria-hidden="true"
              />
            </Button>
          </TooltipTrigger>
          <TooltipContent side="top">
            {{ updateTooltip }}
          </TooltipContent>
        </Tooltip>
      </div>
      <SettingsDialog v-if="settingsLoaded" v-model:open="settingsOpen" />
      <UpdateDialog v-model:open="updateDialogOpen" :info="updateInfo" />
      <WorktreesDialog
        v-model:open="worktreesOpen"
        :workspace="worktreesWorkspace"
        :registered-workspaces="workspaces"
        @open-workspace="handleOpenWorktreeWorkspace"
        @worktree-removed="handleWorktreeRemoved"
        @refresh="void refreshWorkspaces()"
      />

      <!-- S6: read-only placeholder behind the row menu's "Edit workspace".
           Alias editing and the delete confirmation are the next unit. -->
      <Dialog v-model:open="editOpen">
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{{ t("workspace.edit") }}</DialogTitle>
            <DialogDescription class="break-all font-mono text-xs">
              {{ editingWorkspace?.path }}
            </DialogDescription>
          </DialogHeader>

          <form class="grid gap-3" @submit.prevent="handleSaveWorkspaceRename">
            <div class="grid gap-1.5">
              <label class="text-xs font-medium" for="workspace-rename-input">
                {{ t("common.name") }}
              </label>
              <Input
                id="workspace-rename-input"
                v-model="editWorkspaceName"
                type="text"
                autocomplete="off"
                class="h-9 text-sm"
              />
            </div>

            <DialogFooter>
              <DialogClose as-child>
                <Button type="button" variant="outline">
                  {{ t("common.cancel") }}
                </Button>
              </DialogClose>
              <Button
                type="submit"
                :disabled="!editWorkspaceName.trim() || savingWorkspaceRename"
              >
                {{ t("workspace.rename.save") }}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>
    </SidebarFooter>
  </Sidebar>
</template>
