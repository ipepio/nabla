<script setup lang="ts">
// Browser pane: a real webview the APP owns, drawn as a child webview of the
// main window (`src-tauri/src/embed.rs`).
//
// WHY A CHILD WEBVIEW — an iframe cannot load the web: `X-Frame-Options` and CSP
// `frame-ancestors` refuse to be framed, so a pane built on one would be blank on
// most sites. An external Chromium (the previous shape of this tool) is a
// different product: it leaves the app window and the pane could only report it.
// A Tauri child webview keeps one window, one app UI, and one page the human
// reads while the session runs.
//
// THE PANE MUST RESERVE THE RECT — a child webview floats ABOVE the HTML. It is
// not a DOM node, it cannot be styled, clipped or scrolled by CSS, and anything
// the pane draws in its area is invisible. So the pane keeps two regions: a
// toolbar (address bar, Back/Forward/Reload, status) that is real HTML, and a
// BODY it leaves empty, whose measured `getBoundingClientRect()` is exactly what
// the webview is created with and moved to. `x`/`y`/`width`/`height` are LOGICAL
// pixels all the way through: CSS pixels in this webview are logical pixels, and
// Tauri's `LogicalPosition`/`LogicalSize` take them unchanged.
//
// ONE PANE, N TABS (`odd/tasks/drawer-responsiveness-oauth.md`, S3 and L3) — a page
// that calls `window.open` or clicks `target=_blank` gets a tab INSIDE this pane,
// next to the page that opened it: not a drawer tab, not a window of its own. Every
// tab is still one child webview of the main window, created by Rust on the
// page's request, reparented into it, and hidden until this pane places it. Only
// the DRAWN tab's view is visible and placed; the others keep their document,
// their history and their login, and come back when the human switches back.
//
//   - the page tab is the view this pane created (`embed_create`), the one the
//     agent drives, and the only tab that cannot be closed: it IS the pane;
//   - a popup tab arrives on `embed-popup` (or from `embed_popups` when a popup
//     landed while no listener was up) and takes the focus, because an auth window
//     is what the human has to act in;
//   - a popup cannot close itself: macOS never reports `window.close()` (there is
//     no `webViewDidClose:` in wry), so the strip's close button is the end of a
//     popup's life and it returns to the tab that opened it
//     (`docs/ai/browser-popups.md`);
//   - closing the page closes its popups (Rust cascades), so no hidden webview is
//     left holding a provider's session.
//
// KEEPING IT IN SYNC — the body rect changes for reasons the pane does not
// control: the drawer is dragged wider, the dock is re-split, the window is
// resized, an ancestor scrolls, a sidebar transition animates. A ResizeObserver
// on the body and on the pane root covers size changes; `resize` and a CAPTURE
// `scroll` listener cover position-only and scrolling changes (`scroll` does not
// bubble). All of them schedule ONE `embed_set_bounds` per animation FRAME, so a
// drag or a live window resize asks Rust once per frame instead of once per event
// burst, and the last frame wins. When the layout stops moving, one SETTLE pass
// places the view once more whether or not the rect changed: the bridge call is
// fire-and-forget (see `embed.rs`), so a placement the platform never applied is
// otherwise never retried, and the native view keeps the old rect while the pane
// believes it moved the view.
//
// WHO DRIVES IT — the app does, and only the app: Back, Forward, Reload (through
// `embed_eval`) and the address bar (through `embed_navigate`). An agent can drive
// the PAGE tab through the local MCP bridge; it cannot reach the child webviews
// from here, and a popup is never an agent target at all (Rust keeps it out of the
// list the bridge publishes). The pane says so in the footer rather than implying
// a capability that does not exist.
//
// PARKING — HTML visibility cannot hide a native child. An inactive drawer tab,
// collapsed drawer, modal or hidden host document parks layout work and hides
// the view natively. The engine can throttle rendering without losing forms,
// authentication, MCP access or the opener relationship of a popup.
//
// Everything else follows the component: unmount closes every view (closing the
// pane, quitting), a workspace switch closes them and rebuilds the page, and a
// create that answers after teardown closes the view it just made instead of
// leaking it.
//
// URL POLICY — `http`, `https` and `about:blank`, nothing else, and the check is
// LOCAL: a rejected address shows the message and never reaches Rust. A bare host
// (`example.com`, `localhost:1420`) gains `https://`, which is what a browser's
// address bar does; `file:`, `javascript:`, `data:` and every other scheme is
// refused with the same message. A popup request goes through the same policy in
// Rust before a webview exists, and no url of a popup is ever logged: a redirect
// can carry an authorization code.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import {
  ArrowLeftIcon,
  ArrowRightIcon,
  ExternalLinkIcon,
  RotateCwIcon,
} from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  commandErrorMessage,
  debugLog,
  embedClose,
  embedCreate,
  embedEval,
  embedNavigate,
  embedPopups,
  embedSetBounds,
  embedSetVisible,
  embedUrl,
  openExternalUrl,
  subscribeEmbedNav,
  subscribeEmbedPopup,
} from "@/contracts/commands";
import { browserSearchEngine, buildBrowserSearchUrl } from "@/lib/preferences";
import type {
  EmbedNavEvent,
  EmbedPopupTab,
  WorkspaceInfo,
} from "@/contracts/types";
import { t } from "@/lib/i18n";
import {
  activateTab,
  closeTab,
  emptyTabs,
  isPopupTab,
  openTab,
  stripItems,
  tabById,
  type BrowserTab,
  type BrowserTabState,
} from "./browser-tabs";
import BrowserTabs from "./BrowserTabs.vue";
import { browserActivity, visibilityRequests } from "./browser-activity";
import { browserViewRequests, clearBrowserViewRequest } from "./dock";

const props = defineProps<{
  workspace: WorkspaceInfo | null;
  /**
   * Whether this tab is drawn. Inactive tabs keep their native documents.
   */
  active?: boolean;
  /**
   * The drawer this pane lives in is on screen. `false` HIDES the child webviews
   * natively (CSS cannot) and `true` shows the drawn one again with the same page
   * loaded; absent means "on screen".
   */
  visible?: boolean;
  /** The session whose drawer owns this pane; tags the native views it creates. */
  sessionId?: string | null;
  /** This pane's dock instance id, the key for background view requests. */
  paneId?: string;
}>();

const activity = browserActivity(() => props.active !== false && props.visible !== false);
const surfaceVisible = activity.active;
const visibility = visibilityRequests(embedSetVisible);

/** Maximum tabs + popups matching `MAX_VIEWS` in `src-tauri/src/embed.rs`. */
const MAX_BROWSER_TABS = 16;

/** What a fresh page view shows. The pane offers no generated start page: only
 *  the http(s) addresses Rust accepts, and a blank document until the human types. */
const START_URL = "about:blank";

/**
 * The fallback window when this webview has no `requestAnimationFrame`: one update
 * per ~30 ms. It is a fallback, never the normal path — a coalescer keyed on a
 * timer is exactly the "one update per event burst" shape that leaves a live
 * resize on a stale rect.
 */
const BOUNDS_FALLBACK_MS = 30;

/**
 * How long the layout must stay still before the settle pass runs: long enough for
 * the last frame of a drag or a window resize, short enough that the human never
 * sees the view on the previous rect.
 */
const SETTLE_MS = 160;

/**
 * A fallback that stays inside the url policy: the authority a human types
 * without a scheme (`example.com`, `example.com:8080`, `[::1]:1420`) is accepted
 * and gets `https://`, while `javascript:alert(1)`, `data:…`, `file:///…` and
 * `mailto:…` fail this test and are refused with the message below instead of
 * being turned into a nonsense host.
 */
const IMPLICIT_HOST = /^(\[[0-9a-fA-F:.]+\]|[A-Za-z0-9][A-Za-z0-9.-]*)(:\d{1,5})?$/;

/** `null` for anything that is not `http`, `https` or `about:blank`. */
function parseHttp(raw: string): string | null {
  try {
    const parsed = new URL(raw);
    return parsed.protocol === "http:" || parsed.protocol === "https:"
      ? parsed.toString()
      : null;
  } catch {
    return null;
  }
}

/**
 * The url to hand Rust for what the human typed, or `null` when it is not a
 * navigation at all: empty, or a disallowed scheme (`file:`, `javascript:`, etc.).
 *
 * When the input does not look like a URL or host (e.g. contains spaces or has no
 * dot/port and is not `localhost`), falls back to the configured default search
 * engine (`browserSearchEngine`) unless search fallback is disabled (`"none"`).
 */
function normalizeAddress(raw: string): string | null {
  const trimmed = raw.trim();
  if (trimmed === "") return null;
  if (trimmed.toLowerCase() === START_URL) return START_URL;
  const direct = parseHttp(trimmed);
  if (direct !== null) return direct;
  // An explicit non-http(s) scheme (`file:`, `javascript:`, `data:`, `mailto:`) is always refused.
  if (trimmed.includes("://") || /^(javascript|data|file|mailto|vbscript):/i.test(trimmed)) {
    return null;
  }
  const hasSpaces = /\s/.test(trimmed);
  if (!hasSpaces) {
    const authority = trimmed.split("/")[0] ?? "";
    const looksLikeHost =
      IMPLICIT_HOST.test(authority) &&
      (authority.includes(".") ||
        authority.includes(":") ||
        authority.toLowerCase() === "localhost");
    if (looksLikeHost) {
      return parseHttp(`https://${trimmed}`);
    }
  }
  return buildBrowserSearchUrl(trimmed, browserSearchEngine.value);
}

function openCurrentExternally(): void {
  const target = currentUrl.value;
  if (target && target !== START_URL) {
    void openExternalUrl(target);
  }
}

/** The two nodes whose geometry the drawn view follows. */
const rootEl = ref<HTMLElement | null>(null);
const bodyEl = ref<HTMLElement | null>(null);

/** The strip (see `browser-tabs.ts`): one or more page tabs plus any popups. */
const tabs = ref<BrowserTabState>(emptyTabs());
/** True once at least one tab exists in the pane. */
const hasTabs = computed(() => tabs.value.tabs.length > 0);
/** The last url of every view, from `embed-nav` and `embed_url`. */
const urls = ref<Record<string, string>>({});
/** The view the pane last asked the platform to SHOW. */
let shownView: string | null = null;
/**
 * Monotonic generation counter incremented on every hide/close/show transition.
 * Prevents an in-flight `placeAndShow()` from re-showing a webview after the
 * drawer closed, a modal opened, or the tab switched.
 */
let visibilitySeq = 0;

const creating = ref(false);
const navigating = ref(false);

/** The tab in front: the only view that is placed and shown. */
const activeViewId = computed(() => tabs.value.activeId);

/** What the drawn tab is showing, as far as this pane knows. */
const currentUrl = computed(() => {
  const id = activeViewId.value;
  return id === null ? START_URL : (urls.value[id] ?? START_URL);
});

/**
 * What the address bar holds while the human edits it. Kept apart from the page's
 * url so a navigation the page starts on its own (`embed-nav`) never overwrites
 * what is being typed; the field re-syncs when it loses focus.
 */
const draft = ref("");
const addressFocused = ref(false);

/** One localized sentence for the last failure, shown in the status row. */
const status = ref<string | null>(null);

/** The address bar is empty: the hint, not an error, is what it deserves. */
const draftEmpty = computed(() => draft.value.trim() === "");

/** Non-empty and unusable: the one case where the scheme message belongs. */
const addressInvalid = computed(
  () => !draftEmpty.value && normalizeAddress(draft.value) === null,
);

/** Go is offered only when there is somewhere to go and a view to go there in. */
const canGo = computed(
  () =>
    activeViewId.value !== null &&
    !creating.value &&
    !navigating.value &&
    !draftEmpty.value,
);

/** The drawn view has not been sent anywhere yet: the toolbar shows the hint. */
const showingBlank = computed(
  () => currentUrl.value === "" || currentUrl.value === START_URL,
);

/** The host of a url, for a tab label: no host, no label. */
function hostOf(raw: string): string | null {
  try {
    const parsed = new URL(raw);
    return parsed.host === "" ? null : parsed.host;
  } catch {
    return null;
  }
}

/**
 * The text of one tab: the host of the loaded page when available, otherwise
 * "New tab" for a blank page tab or `#<n>` for a blank popup.
 */
function tabLabel(tab: BrowserTab): string {
  const host = hostOf(urls.value[tab.id] ?? "");
  if (host !== null) return host;
  if (tab.openerId === null) return t("tools.browser.newTab");
  const popups = tabs.value.tabs.filter((candidate) => candidate.openerId !== null);
  return `#${popups.findIndex((candidate) => candidate.id === tab.id) + 1}`;
}

/** Always render the strip once mounted so the `+` new-tab button is always reachable. */
const strip = computed(() => stripItems(tabs.value, tabLabel));

const canAddTab = computed(
  () => !creating.value && tabs.value.tabs.length < MAX_BROWSER_TABS,
);

/** Set on unmount: a late answer must never touch a torn-down pane. */
let disposed = false;

/** The `embed-nav` unsubscribe, once the listener is up. */
let unsubscribeNav: (() => void) | null = null;
/** The `embed-popup` unsubscribe, once the listener is up. */
let unsubscribePopup: (() => void) | null = null;

/**
 * One rect of this pane, in viewport pixels (this webview's CSS pixels ARE the
 * logical pixels the platform places the child webview in, so no conversion is
 * involved: `embed.rs` normalizes it to whole units once).
 */
interface PaneRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** The pending coalesced bounds update (one per animation frame), if any. */
let frameHandle: number | null = null;
/** Whether `frameHandle` came from `setTimeout` (this webview has no `rAF`). */
let frameIsTimer = false;
/** One `embed_set_bounds` at a time; a request during flight re-runs afterwards. */
let boundsInFlight = false;
let boundsAgain = false;
/** The pending settle pass, if any (see `scheduleSettle`). */
let settleTimer: number | null = null;

/**
 * The rect this pane HANDED to the bridge for one view, and which view it was for;
 * `null` before the first one and after every teardown. Deliberately not called
 * "applied": `embed_set_bounds` is fire-and-forget, so this is what was asked for,
 * not what the platform did.
 */
let sentRect: PaneRect | null = null;
let sentRectView: string | null = null;

let resizeObserver: ResizeObserver | null = null;
let reconcileTimer: number | null = null;
const RECONCILE_MS = 1000;

/**
 * How long a layout TRANSITION keeps the rect sampled. A transition animates the
 * body rect without resizing anything the observers can see (the sidebar
 * collapsing shifts this pane sideways at a constant width), and it does report
 * `transitionrun`/`transitionend`, so the pane samples for a little longer than
 * any of them runs instead of polling forever.
 */
const TRANSITION_BURST_MS = 500;
/**
 * The only transitions that can move or resize this pane. A button fading its
 * background is a `transitionrun` too, and sampling the rect for half a second
 * every time the pointer crosses a row would be pure noise.
 */
const GEOMETRY_PROPERTY =
  /(^|\-)(width|height|top|right|bottom|left|inset|margin|padding|size|translate|transform|flex|grid|gap)/;
/** A transition is running: its end, in `performance.now()` milliseconds. */
let burstEnds = 0;
let burstTimer: number | null = null;

function nextFrame(): Promise<void> {
  return new Promise((resolve) => {
    if (typeof requestAnimationFrame === "undefined") {
      resolve();
      return;
    }
    requestAnimationFrame(() => resolve());
  });
}

/**
 * The body rect in logical pixels, rounded to whole units, so a sub-pixel wobble
 * does not count as a move and the "nothing changed" check stays meaningful.
 * `null` when there is nothing to cover: unmounted, or the pane is collapsed to
 * zero.
 */
function bodyRect(): PaneRect | null {
  const element = bodyEl.value;
  if (element === null) return null;
  const rect = element.getBoundingClientRect();
  const width = Math.round(rect.width);
  const height = Math.round(rect.height);
  if (width < 1 || height < 1) return null;
  const x = Math.round(rect.left);
  const y = Math.round(rect.top);
  // Off-screen or collapsed outside the viewport: never leave a floating view there.
  if (
    typeof window !== "undefined" &&
    (x >= window.innerWidth || y >= window.innerHeight || x + width <= 0 || y + height <= 0)
  ) {
    return null;
  }
  return { x, y, width, height };
}

/**
 * The platform answer that means the id no longer names a live webview.
 *
 * `EmbedError::UnknownView` renders as `embed: no embedded browser <id> is open`,
 * and both `embed_set_bounds` and `embed_set_visible` answer exactly that when the
 * registry entry is gone or the webview vanished under it.
 *
 * The match is deliberately NARROW — `no embedded browser`, not `embed:` and not
 * every rejection — because a placement failure, a platform error or a refused
 * call is a different thing that belongs in the status row: rebuilding the view
 * there would throw away the page the human was reading to hide a problem that has
 * nothing to do with the id.
 *
 * The honest alternative is a typed rejection across the bridge — a `kind` field
 * on the error the pane could switch on — which would make a substring match
 * unnecessary. Until the contract carries one, the message is the only signal
 * available here, so the narrowest string that identifies this case is the one used.
 */
const DEAD_VIEW_MESSAGE = "no embedded browser";

/** Whether one bridge failure says the view this pane holds is gone. */
function isDeadView(cause: unknown): boolean {
  return commandErrorMessage(cause).includes(DEAD_VIEW_MESSAGE);
}

/** Records the url one view is showing. */
function urlTo(viewId: string, url: string): void {
  urls.value = { ...urls.value, [viewId]: url };
}

/** Forgets everything known about one view. */
function urlForget(viewId: string): void {
  visibility.forget(viewId);
  if (urls.value[viewId] === undefined) return;
  const next = { ...urls.value };
  delete next[viewId];
  urls.value = next;
}

/**
 * Drops the page view the platform says is gone, and rebuilds it once if the pane
 * is drawn.
 *
 * Clearing `pageViewId` is what heals the pane, and it heals three things at once:
 * the placeholder (`v-if="pageViewId === null && !creating"`) becomes visible
 * again, so the body stops reserving gray space for a webview nobody paints; the
 * bounds loop stops, because `syncBounds` returns early on a null id and the
 * pending frame then finds nothing to place; and the toolbar controls go back to
 * disabled instead of calling into a dead id.
 *
 * The rebuild is ONE attempt through the existing `createView`, never a retry loop:
 * `createView` bails out while a view exists or while one is being built, so a
 * second failure lands in its own `catch` — the placeholder and the creation error,
 * which is the honest state. A pane that is not drawn, or whose drawer is collapsed,
 * has no view by design (see the teardown note), so nothing is rebuilt there and
 * the watcher that owns that state builds it when it comes back.
 *
 * The new page view starts at `START_URL`, because the page went away with the
 * webview: there is nothing left to restore, and its popups went with it — a tab
 * must never outlive the tab that opened it.
 *
 * The CLOSE comes before the id is forgotten, and it is the whole point of this
 * path for an orphan: "no embedded browser <id>" is what the platform says both
 * for a webview that is gone and for one the registry no longer holds (the MCP
 * driver evicts an entry it believes is dead). The first case costs a no-op; the
 * second is a live child webview still floating above the app with nobody able to
 * close it — the opaque rectangle over the chat. `embed_close` closes by LABEL for
 * exactly that case, and it takes the page's popups with it.
 */
async function healDeadPane(): Promise<void> {
  if (!hasTabs.value) return;
  status.value = null;
  await closeAllViews();
  debugLog("browser pane: dropping dead pane views (closed by label)");
  if (disposed || !surfaceVisible.value) return;
  void createTab();
}

/**
 * Handles a view the platform reports as gone. If other page tabs survive, only
 * that tab (and its popups) is removed; if it was the sole remaining page tab,
 * the pane rebuilds a fresh tab when visible.
 */
function forgetView(viewId: string): void {
  if (tabById(tabs.value, viewId) === null) return;
  const result = closeTab(tabs.value, viewId);
  if (result.closed.length === 0) {
    healDeadPane();
    return;
  }
  tabs.value = result.state;
  if (shownView === viewId) shownView = null;
  for (const gone of result.closed) urlForget(gone);
  debugLog(`browser pane: tab ${viewId} is gone`);
}

/** The rect handed to the platform for one view, or `null` when none was. */
function sentFor(viewId: string): PaneRect | null {
  return sentRectView === viewId ? sentRect : null;
}

/**
 * Applies the body rect to the DRAWN view now, serialized: a second request while
 * one is in flight is remembered and re-run afterwards rather than stacked, so a
 * drag cannot leave the webview on a stale rect because the newest call resolved
 * first.
 */
async function syncBounds(): Promise<void> {
  const id = activeViewId.value;
  if (id === null || disposed || creating.value || !surfaceVisible.value) return;
  if (boundsInFlight) {
    boundsAgain = true;
    return;
  }
  const rect = bodyRect();
  // Collapsed (e.g. `hidden md:flex` when window narrows) or off-screen:
  // hide the native child webview immediately so it never stays sticky on screen.
  if (rect === null) {
    if (shownView === id) {
      visibilitySeq += 1;
      shownView = null;
      sentRect = null;
      sentRectView = null;
      void hideView(id);
    }
    return;
  }
  // If the view was hidden while collapsed and now has a valid rect again, show it.
  if (shownView !== id) {
    void placeAndShow(id);
    return;
  }
  // Already asked for: a colour transition or a scroll that moved nothing must
  // not cost a bridge call. The settle pass clears this once, so the LAST rect of
  // a gesture is always placed again even if this shortcut would have skipped it.
  const sent = sentFor(id);
  if (sent !== null && sameRect(sent, rect)) return;
  boundsInFlight = true;
  try {
    await embedSetBounds(id, rect.x, rect.y, rect.width, rect.height);
    sentRect = rect;
    sentRectView = id;
  } catch (cause) {
    if (!disposed) {
      // A view that is gone is not a layout failure: healing it is what stops the
      // pane repeating this error over an empty rect forever.
      if (isDeadView(cause)) {
        forgetView(id);
      } else {
        status.value = t("tools.browser.layoutError", {
          message: commandErrorMessage(cause),
        });
      }
    }
  } finally {
    boundsInFlight = false;
    if (boundsAgain) {
      boundsAgain = false;
      scheduleBounds();
    }
  }
}

/** Two rects describe the same rectangle, for the "nothing moved" shortcut. */
function sameRect(a: PaneRect, b: PaneRect): boolean {
  return (
    a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height
  );
}

/**
 * Coalesces every layout signal into ONE update per animation frame, and arms the
 * settle pass behind it.
 *
 * Per FRAME and not per event burst: a drag and a live window resize emit several
 * events per frame, and a timer-keyed coalescer (the shape this pane had) drops
 * every event that arrives while its timer runs — which is how the last frame of a
 * resize reached the platform only if the timing happened to line up.
 */
function scheduleBounds(): void {
  if (disposed || !surfaceVisible.value) return;
  scheduleFrame();
  scheduleSettle();
}

/** Runs `syncBounds` on the next frame, at most one queued frame at a time. */
function scheduleFrame(): void {
  if (disposed || frameHandle !== null) return;
  if (typeof requestAnimationFrame === "undefined") {
    frameIsTimer = true;
    frameHandle = window.setTimeout(runFrame, BOUNDS_FALLBACK_MS);
    return;
  }
  frameIsTimer = false;
  frameHandle = requestAnimationFrame(runFrame);
}

function runFrame(): void {
  frameHandle = null;
  void syncBounds();
}

/** Drops a queued frame; the next signal starts a new one. */
function cancelFrame(): void {
  if (frameHandle === null) return;
  if (frameIsTimer) {
    window.clearTimeout(frameHandle);
  } else if (typeof cancelAnimationFrame !== "undefined") {
    cancelAnimationFrame(frameHandle);
  }
  frameHandle = null;
}

/**
 * The settle pass: one UNCONDITIONAL placement once the layout stops moving.
 *
 * `embed_set_bounds` is fire-and-forget across the bridge (`src-tauri/src/embed.rs`):
 * the command answers as soon as the placement is queued, and the platform's own
 * failures are logged inside the framework, never returned. So a placement that did
 * not land is indistinguishable from one that did, nothing is left to re-schedule,
 * and the native view keeps the previous rect while the pane believes it moved the
 * view — the stale rectangle this pane used to show. One extra placement per
 * settled layout is the only recovery that contract allows, and it costs a single
 * call per gesture.
 */
function scheduleSettle(): void {
  if (disposed) return;
  if (settleTimer !== null) window.clearTimeout(settleTimer);
  settleTimer = window.setTimeout(() => {
    settleTimer = null;
    // A transition burst is still moving the pane: let it finish first, so the
    // settle pass places the FINAL rect and not one frame of the animation.
    if (performance.now() < burstEnds) {
      scheduleSettle();
      return;
    }
    // Forgetting what was sent is what makes this pass unconditional: the rect may
    // be exactly the one above, and that is the case this pass exists for.
    sentRect = null;
    sentRectView = null;
    void syncBounds();
  }, SETTLE_MS);
}

/**
 * One layout signal from an observer. A size change is also the moment a page view
 * that could not be built (the pane was collapsed to zero when it mounted) has
 * somewhere to live, so creation is retried here.
 */
function onLayoutSignal(): void {
  if (disposed) return;
  if (!hasTabs.value && !creating.value && surfaceVisible.value) {
    void createTab();
  }
  scheduleBounds();
}

/** Samples the rect while a transition runs, so the drawn view follows it. */
function burstTick(): void {
  if (disposed || !surfaceVisible.value) {
    burstTimer = null;
    return;
  }
  scheduleBounds();
  if (performance.now() < burstEnds) {
    burstTimer = window.setTimeout(burstTick, BOUNDS_FALLBACK_MS);
  } else {
    burstTimer = null;
  }
}

function onTransitionSignal(event: TransitionEvent): void {
  if (disposed) return;
  if (!GEOMETRY_PROPERTY.test(event.propertyName)) return;
  // Chained transitions (the sidebar, then the row that contains this pane)
  // extend the window instead of starting a second sampler.
  burstEnds = performance.now() + TRANSITION_BURST_MS;
  if (burstTimer === null) burstTick();
}

function onAncestorScroll(event: Event): void {
  const target = event.target;
  // Ignore scrolls inside unrelated panes (chat transcript, sidebar, file tree):
  // only an ancestor containing `bodyEl` can move the embedded webview's rect.
  if (
    target instanceof Node &&
    bodyEl.value !== null &&
    target !== document &&
    !target.contains(bodyEl.value)
  ) {
    return;
  }
  scheduleBounds();
}

function watchLayout(): void {
  unwatchLayout();
  if (typeof ResizeObserver !== "undefined") {
    resizeObserver = new ResizeObserver(onLayoutSignal);
    if (bodyEl.value !== null) resizeObserver.observe(bodyEl.value);
    // The pane root too: dragging the drawer or re-splitting the dock changes our
    // position, and the body alone would only report the width it lost.
    if (rootEl.value !== null) resizeObserver.observe(rootEl.value);
    if (document.documentElement !== null) {
      resizeObserver.observe(document.documentElement);
    }
  }
  // Lightweight position-drift reconciliation: catches layout shifts that move
  // `bodyEl` without resizing it (e.g. toggling the left sidebar, dock splits,
  // or responsive CSS breakpoints). Zero IPC cost when nothing moved.
  reconcileTimer = window.setInterval(() => {
    if (
      disposed ||
      document.visibilityState !== "visible" ||
      creating.value ||
      !surfaceVisible.value ||
      activeViewId.value === null
    ) {
      return;
    }
    void syncBounds();
  }, RECONCILE_MS);
  window.addEventListener("resize", onLayoutSignal);
  // Capture: `scroll` does not bubble, and an ancestor scrolling moves the body
  // rect without resizing it.
  window.addEventListener("scroll", onAncestorScroll, true);
  // Capture again: a transition inside any ancestor moves this pane, and the
  // observers above only report size changes.
  for (const type of ["transitionrun", "transitionend"] as const) {
    document.addEventListener(type, onTransitionSignal, true);
  }
}

function unwatchLayout(): void {
  if (resizeObserver !== null) {
    resizeObserver.disconnect();
    resizeObserver = null;
  }
  burstEnds = 0;
  boundsAgain = false;
  if (reconcileTimer !== null) {
    window.clearInterval(reconcileTimer);
    reconcileTimer = null;
  }
  window.removeEventListener("resize", onLayoutSignal);
  window.removeEventListener("scroll", onAncestorScroll, true);
  for (const type of ["transitionrun", "transitionend"] as const) {
    document.removeEventListener(type, onTransitionSignal, true);
  }
  if (burstTimer !== null) {
    window.clearTimeout(burstTimer);
    burstTimer = null;
  }
  // A queued frame or settle pass would measure a pane that is going away.
  cancelFrame();
  if (settleTimer !== null) {
    window.clearTimeout(settleTimer);
    settleTimer = null;
  }
}

/** Every navigation of every view arrives here; only this pane's tabs are kept. */
function handleNav(event: EmbedNavEvent): void {
  if (disposed) return;
  if (!tabs.value.tabs.some((tab) => tab.id === event.viewId)) return;
  urlTo(event.viewId, event.url);
}

/**
 * A page asked for a new window and got a hidden child webview: it becomes a tab of
 * this pane and takes the focus (see the module note).
 *
 * A popup whose opener is not a tab here is CLOSED instead of drawn: the pane has
 * nowhere to return to, and a hidden webview nobody draws would hold a provider's
 * session until the app quits.
 */
function handlePopup(popup: EmbedPopupTab): void {
  if (disposed) return;
  // Multiple workspaces may keep their own BrowserTool mounted simultaneously:
  // ignore popups whose opener does not belong to THIS pane instead of closing
  // another workspace's popup.
  if (tabById(tabs.value, popup.openerId) === null) return;
  const result = openTab(tabs.value, {
    id: popup.viewId,
    openerId: popup.openerId,
  });
  if (!result.opened) {
    return;
  }
  tabs.value = result.state;
  void embedUrl(popup.viewId)
    .then((url) => {
      if (!disposed) urlTo(popup.viewId, url);
    })
    .catch(() => {});
  debugLog(`browser pane: popup ${popup.viewId} opened a tab of ${popup.openerId}`);
}

/**
 * Adopts the popups that were opened while no listener was up (a dev reload, a
 * pane rebuilt from its tab). The event is the live signal; this is the catch-up.
 */
async function adoptPendingPopups(): Promise<void> {
  if (!hasTabs.value) return;
  const pending = await embedPopups().catch(() => [] as EmbedPopupTab[]);
  for (const popup of pending) {
    if (disposed) return;
    handlePopup(popup);
  }
}

/** Hides one view without closing it; a view that is gone is forgotten instead. */
async function hideView(viewId: string): Promise<void> {
  try {
    await visibility.set(viewId, false);
  } catch (cause) {
    if (!disposed && isDeadView(cause)) forgetView(viewId);
  }
}

/**
 * Places one view on the body rect and SHOWS it, in that order.
 *
 * The placement comes first because the platform still holds whatever rect the view
 * had while it was hidden or absent: showing it before would flash the page at the
 * old position. Two placements, one frame apart, because `syncBounds` is
 * serialized — a call that lands while another is in flight is remembered and
 * re-run, not applied now — so the second pass is what guarantees the rect is on
 * the platform before the page becomes visible. Nothing is reloaded: the same view,
 * the same document.
 */
async function placeAndShow(viewId: string): Promise<void> {
  if (disposed || !surfaceVisible.value) return;
  const seq = ++visibilitySeq;
  const stale = () =>
    disposed ||
    seq !== visibilitySeq ||
    activeViewId.value !== viewId ||
    !surfaceVisible.value;
  await nextTick();
  await nextFrame();
  if (stale()) return;
  const rect = bodyRect();
  if (rect === null) {
    void hideView(viewId);
    return;
  }
  // Place directly before showing so the view never flashes at a stale rect.
  try {
    await embedSetBounds(viewId, rect.x, rect.y, rect.width, rect.height);
    sentRect = rect;
    sentRectView = viewId;
  } catch (cause) {
    if (!disposed && isDeadView(cause)) {
      forgetView(viewId);
      return;
    }
  }
  await nextFrame();
  if (stale()) return;
  const settledRect = bodyRect();
  if (settledRect === null) {
    void hideView(viewId);
    return;
  }
  if (!sameRect(rect, settledRect)) {
    try {
      await embedSetBounds(
        viewId,
        settledRect.x,
        settledRect.y,
        settledRect.width,
        settledRect.height,
      );
      sentRect = settledRect;
      sentRectView = viewId;
    } catch {
      // keep going; settle pass will retry if needed
    }
  }
  if (stale()) return;
  try {
    await visibility.set(viewId, true);
    if (stale()) {
      // A newer placement of this same tab may already be visible.
      if (!disposed && (!surfaceVisible.value || activeViewId.value !== viewId)) {
        void hideView(viewId);
      }
      return;
    }
    shownView = viewId;
  } catch (cause) {
    if (disposed) return;
    if (isDeadView(cause)) {
      forgetView(viewId);
      return;
    }
    status.value = t("tools.browser.createError", {
      message: commandErrorMessage(cause),
    });
  }
}

/** Hides every tab's view (the drawer is going away or covered by a modal). */
async function hideAllViews(): Promise<void> {
  visibilitySeq += 1;
  const ids = tabs.value.tabs.map((tab) => tab.id);
  shownView = null;
  sentRect = null;
  sentRectView = null;
  // Enqueue every hide before a rapid wake can enqueue the next show.
  await Promise.all(ids.map(hideView));
}

/**
 * Creates a new top-level browser tab over the measured body rect and focuses
 * it. Used both for the pane's initial tab and when the user clicks `+`.
 */
async function createTab(initialTarget: string = START_URL): Promise<void> {
  if (
    creating.value ||
    disposed ||
    !surfaceVisible.value ||
    tabs.value.tabs.length >= MAX_BROWSER_TABS
  ) {
    return;
  }
  creating.value = true;
  status.value = null;
  const previousActive = shownView;
  try {
    await nextTick();
    // One frame past `nextTick`: the drawer animates open and the dock settles
    // its split, and the rect read on the first tick is the pre-animation one.
    await nextFrame();
    if (disposed || !surfaceVisible.value) return;
    const rect = bodyRect();
    if (rect === null) return;

    // Hide the previously visible tab before creating the new sibling webview
    // so two native webviews never stack on screen.
    if (previousActive !== null) {
      visibilitySeq += 1;
      shownView = null;
      await hideView(previousActive);
    }

    const id = await embedCreate(
      rect.x,
      rect.y,
      rect.width,
      rect.height,
      initialTarget,
      props.sessionId ?? null,
    );
    if (disposed) {
      void embedClose(id).catch(() => {});
      return;
    }
    if (!surfaceVisible.value) void hideView(id);
    const initialUrl = await embedUrl(id).catch(() => initialTarget);
    if (disposed) {
      void embedClose(id).catch(() => {});
      return;
    }
    const opened = openTab(tabs.value, { id, openerId: null });
    if (!opened.opened) {
      void embedClose(id).catch(() => {});
      return;
    }
    tabs.value = opened.state;
    urlTo(id, initialUrl);
    sentRect = rect;
    sentRectView = id;
    if (props.paneId) clearBrowserViewRequest(props.paneId);

    // If the user switched drawer tabs or opened a modal while `embedCreate`
    // was in flight, keep the new tab alive but immediately hide it natively.
    if (!surfaceVisible.value) {
      shownView = null;
      void hideView(id);
    }
    debugLog(
      `browser pane: created tab ${id} at ${rect.width}x${rect.height} @${rect.x},${rect.y}`,
    );
    void adoptPendingPopups();
  } catch (cause) {
    if (disposed) return;
    // Restore previous tab if creating a new one failed.
    if (previousActive !== null && surfaceVisible.value) {
      void placeAndShow(previousActive);
    }
    status.value = t("tools.browser.createError", {
      message: commandErrorMessage(cause),
    });
  } finally {
    if (!disposed) creating.value = false;
  }
}

/**
 * Creates the pane's page view while the pane is off screen: an agent in a
 * background session needs a view to drive, but nothing must appear over the
 * human's current drawer. The view is born at 1x1 and hidden natively; when the
 * human switches to this session, the visible watcher places and shows the SAME
 * view (same document, same history).
 */
async function createBackgroundTab(): Promise<void> {
  if (
    creating.value ||
    disposed ||
    surfaceVisible.value ||
    hasTabs.value ||
    tabs.value.tabs.length >= MAX_BROWSER_TABS
  ) {
    return;
  }
  creating.value = true;
  status.value = null;
  try {
    // Born natively hidden in Rust before `mark_ready`, avoiding any 1x1 flash
    // on the visible drawer and avoiding a post-create hide that could race
    // with the user switching to this session while `embedCreate` is in flight.
    const id = await embedCreate(
      0,
      0,
      1,
      1,
      START_URL,
      props.sessionId ?? null,
      true,
    );
    if (disposed) {
      void embedClose(id).catch(() => {});
      return;
    }
    const initialUrl = await embedUrl(id).catch(() => START_URL);
    if (disposed) {
      void embedClose(id).catch(() => {});
      return;
    }
    const opened = openTab(tabs.value, { id, openerId: null });
    if (!opened.opened) {
      void embedClose(id).catch(() => {});
      return;
    }
    tabs.value = opened.state;
    urlTo(id, initialUrl);
    if (props.paneId) clearBrowserViewRequest(props.paneId);
    debugLog(`browser pane: created hidden tab ${id} for a background session`);
    void adoptPendingPopups();
  } catch (cause) {
    if (!disposed) {
      status.value = t("tools.browser.createError", {
        message: commandErrorMessage(cause),
      });
    }
  } finally {
    if (!disposed) creating.value = false;
  }
}

/** A background agent asked this pane for a view and none exists yet. */
function maybeCreateHiddenTab(): void {
  if (disposed) return;
  if (hasTabs.value || surfaceVisible.value || creating.value) return;
  if (!props.paneId || !browserViewRequests.has(props.paneId)) return;
  void createBackgroundTab();
}

/** Opens a new blank browser tab when the user clicks `+` in the strip. */
function openNewTab(): void {
  void createTab(START_URL);
}

/**
 * Closes every view this pane holds and forgets the whole strip.
 *
 * Page tabs go first so Rust cascades their popups, followed by any remaining
 * popup labels for idempotent cleanup.
 */
async function closeAllViews(): Promise<void> {
  visibilitySeq += 1;
  const pages = tabs.value.tabs.filter((tab) => !isPopupTab(tab)).map((t) => t.id);
  const popups = tabs.value.tabs.filter(isPopupTab).map((t) => t.id);
  tabs.value = emptyTabs();
  visibility.clear();
  urls.value = {};
  shownView = null;
  sentRect = null;
  sentRectView = null;
  for (const page of pages) {
    debugLog(`browser pane: closing ${page}`);
    try {
      await embedClose(page);
    } catch {
      // A view that is already gone is the outcome teardown wanted.
    }
  }
  for (const popup of popups) {
    void embedClose(popup).catch(() => {});
  }
}

/**
 * Draws another tab: the pane places its view and shows it, and hides the one that
 * was drawn. A tab that is not there changes nothing.
 */
function drawTab(id: string): void {
  tabs.value = activateTab(tabs.value, id);
}

/**
 * Closes a tab by hand (any popup, or any page tab while another page tab
 * remains). Its native webview and any popups it opened are closed, and focus
 * moves to the opener or adjacent tab.
 */
async function closeBrowserTab(id: string): Promise<void> {
  const result = closeTab(tabs.value, id);
  if (result.closed.length === 0) return;
  tabs.value = result.state;
  for (const gone of result.closed) {
    if (shownView === gone) shownView = null;
    urlForget(gone);
    try {
      await embedClose(gone);
    } catch {
      // Already gone is what a close wants.
    }
  }
  debugLog(`browser pane: closed tab ${id}`);
}

/**
 * Navigates the drawn tab to what the address bar holds. The url is validated HERE
 * first, so a refused scheme shows its message and never crosses the bridge.
 */
async function go(): Promise<void> {
  if (draftEmpty.value) return;
  const target = normalizeAddress(draft.value);
  if (target === null) {
    status.value = t("tools.browser.urlInvalid");
    return;
  }
  const id = activeViewId.value;
  if (id === null || navigating.value) return;
  status.value = null;
  navigating.value = true;
  try {
    await embedNavigate(id, target);
    // The event confirms it; setting it now keeps the toolbar honest even if the
    // page is slow to report. `embed-nav` overwrites this with the real url.
    urlTo(id, target);
  } catch (cause) {
    if (disposed) return;
    status.value = t("tools.browser.navigateError", {
      message: commandErrorMessage(cause),
    });
  } finally {
    if (!disposed) navigating.value = false;
  }
}

/**
 * Runs one page-level control inside the drawn tab. Back, Forward and Reload have
 * no command of their own, so they are `history.back()`, `history.forward()` and
 * `location.reload()` evaluated in the page.
 */
async function control(script: string): Promise<void> {
  const id = activeViewId.value;
  if (id === null) return;
  status.value = null;
  try {
    await embedEval(id, script);
  } catch (cause) {
    if (disposed) return;
    const message = commandErrorMessage(cause);
    // A reload (or a history step that leaves the document) tears down the JS
    // context before the evaluation can answer, so Rust reports its own timeout.
    // The page did what was asked; calling that a failure would be a lie.
    if (message.includes("did not answer")) return;
    status.value = t("tools.browser.controlError", { message });
  }
}

/** Subscribes to the streams this pane needs, then builds the page view. */
async function start(): Promise<void> {
  try {
    const offNav = await subscribeEmbedNav(handleNav);
    if (disposed) {
      offNav();
      return;
    }
    unsubscribeNav = offNav;
    const offPopup = await subscribeEmbedPopup(handlePopup);
    if (disposed) {
      offPopup();
      return;
    }
    unsubscribePopup = offPopup;
  } catch (cause) {
    if (!disposed) {
      status.value = t("tools.browser.syncError", {
        message: commandErrorMessage(cause),
      });
    }
  }
  if (!disposed) activity.start();
  maybeCreateHiddenTab();
}

/**
 * Rebuilds the pane for another folder. A workspace switch keeps this component
 * mounted (its tool context carries no path), so the views are closed here instead
 * of surviving into the next workspace's session.
 */
async function reset(): Promise<void> {
  if (disposed) return;
  await closeAllViews();
  draft.value = "";
  status.value = null;
  await createTab();
}

// The address bar follows the drawn page, unless the human is typing in it.
watch(
  currentUrl,
  (url) => {
    if (addressFocused.value) return;
    draft.value = url === START_URL ? "" : url;
  },
  { immediate: true },
);

// A workspace switch closes the views and builds a fresh page for the new folder.
watch(
  () => props.workspace?.path ?? null,
  (next, previous) => {
    if (next === previous) return;
    void reset();
  },
);

/**
 * The drawn tab changed. The tab that was drawn is hidden (never closed: it comes
 * back with its document intact) and the new one is placed and shown.
 */
watch(
  activeViewId,
  (id, previous) => {
    if (disposed) return;
    if (previous !== null && previous !== id && shownView === previous) {
      shownView = null;
      void hideView(previous);
    }
    if (id === null) return;
    void placeAndShow(id);
  },
  { flush: "post" },
);

// A background session's agent asked for a view while this pane is parked.
watch(
  () => (props.paneId ? browserViewRequests.has(props.paneId) : false),
  () => maybeCreateHiddenTab(),
);

/**
 * Unified visibility watcher covering drawer tab switches (Browser -> Files ->
 * Browser), drawer collapse/reopen, and modal overlays.
 *
 * Views are ALWAYS hidden natively rather than closed so switching to Files,
 * Terminal, Changes, or Document and returning to Browser preserves every open
 * tab, page, scroll position, and sign-in session.
 */
watch(
  surfaceVisible,
  (visible) => {
    if (disposed) return;
    if (!visible) {
      unwatchLayout();
      if (hasTabs.value) {
        debugLog(`browser pane: hiding ${tabs.value.tabs.length} view(s)`);
        void hideAllViews();
      }
      return;
    }
    watchLayout();
    sentRect = null;
    sentRectView = null;
    if (!hasTabs.value) {
      void createTab();
      return;
    }
    if (props.paneId) clearBrowserViewRequest(props.paneId);
    debugLog(`browser pane: revealing ${tabs.value.tabs.length} view(s)`);
    const id = activeViewId.value;
    if (id !== null) void placeAndShow(id);
  },
  { flush: "post" },
);

onMounted(() => {
  void start();
});

onBeforeUnmount(() => {
  disposed = true;
  if (props.paneId) clearBrowserViewRequest(props.paneId);
  activity.stop();
  unwatchLayout();
  if (unsubscribeNav !== null) {
    unsubscribeNav();
    unsubscribeNav = null;
  }
  if (unsubscribePopup !== null) {
    unsubscribePopup();
    unsubscribePopup = null;
  }
  // Every view this pane owns goes: the page, and the popup tabs it opened. The
  // page close cascades in Rust, and the popup labels are closed too — closing by
  // label is what reaches a view the registry no longer holds.
  void closeAllViews();
});
</script>

<template>
  <div ref="rootEl" class="flex min-h-0 flex-1 flex-col">
    <!-- Internal browser tab strip: supports multiple page tabs (`+` button)
         plus any popups opened by a page. -->
    <BrowserTabs
      :items="strip"
      :can-add="canAddTab"
      @select="drawTab"
      @close="closeBrowserTab"
      @new-tab="openNewTab"
    />

    <!-- Toolbar: real HTML, and the only part of this pane the webview never
         covers. Back/Forward/Reload act on the drawn tab, the field navigates. -->
    <div class="flex shrink-0 items-center gap-1 border-b px-1.5 py-1">
      <Button
        variant="ghost"
        size="icon-xs"
        :disabled="activeViewId === null"
        :aria-label="t('tools.browser.back')"
        :title="t('tools.browser.back')"
        @click="control('history.back()')"
      >
        <ArrowLeftIcon />
      </Button>
      <Button
        variant="ghost"
        size="icon-xs"
        :disabled="activeViewId === null"
        :aria-label="t('tools.browser.forward')"
        :title="t('tools.browser.forward')"
        @click="control('history.forward()')"
      >
        <ArrowRightIcon />
      </Button>
      <Button
        variant="ghost"
        size="icon-xs"
        :disabled="activeViewId === null"
        :aria-label="t('tools.browser.reload')"
        :title="t('tools.browser.reload')"
        @click="control('location.reload()')"
      >
        <RotateCwIcon />
      </Button>

      <form class="flex min-w-0 flex-1 items-center gap-1" @submit.prevent="go">
        <Input
          v-model="draft"
          class="h-7 min-w-0 flex-1 text-xs"
          type="text"
          inputmode="url"
          autocomplete="off"
          spellcheck="false"
          :placeholder="t('tools.browser.addressPlaceholder')"
          :aria-label="t('tools.browser.address')"
          :aria-invalid="addressInvalid"
          @focus="addressFocused = true"
          @blur="addressFocused = false"
        />
        <Button type="submit" size="xs" class="shrink-0" :disabled="!canGo">
          {{ t("tools.browser.go") }}
        </Button>
      </form>
      <Button
        variant="ghost"
        size="icon-xs"
        :disabled="currentUrl === START_URL"
        title="Open in system browser"
        aria-label="Open in system browser"
        @click="openCurrentExternally"
      >
        <ExternalLinkIcon />
      </Button>
    </div>

    <!-- Status: one line, in the pane's voice. The failure first, because it is
         the only thing the human has to act on. -->
    <p
      v-if="status"
      class="shrink-0 border-b px-2 py-1 text-xs text-destructive"
    >
      {{ status }}
    </p>
    <p
      v-else-if="creating"
      class="shrink-0 border-b px-2 py-1 text-xs text-muted-foreground"
    >
      {{ t("tools.browser.starting") }}
    </p>
    <p
      v-else-if="showingBlank"
      class="shrink-0 border-b px-2 py-1 text-xs text-muted-foreground"
    >
      {{ t("tools.browser.hint") }}
    </p>
    <p
      v-else
      class="shrink-0 truncate border-b px-2 py-1 text-xs text-muted-foreground"
      :title="currentUrl"
    >
      {{ currentUrl }}
    </p>

    <!-- BODY: the rect every child webview of this pane covers. Nothing here is
         visible under a live view, so the pane keeps one placeholder for the state
         where there is no webview at all. -->
    <div ref="bodyEl" class="relative min-h-0 flex-1 overflow-hidden">
      <p
        v-if="!hasTabs && !creating"
        class="flex h-full items-center justify-center p-4 text-center text-xs text-muted-foreground"
      >
        {{ status ?? t("tools.browser.hint") }}
      </p>
    </div>

    <!-- The honest half: the app drives these views, and the agent drives the page
         tab through a local MCP bridge. A popup is never an agent target. -->
    <p class="shrink-0 border-t px-2 py-1.5 text-xs text-muted-foreground">
      {{ t("tools.browser.agentNote") }}
    </p>
  </div>
</template>
