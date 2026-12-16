// Shared provider-quota and local-usage snapshot (CodexBar-style usage popover).
//
// The snapshot is expensive to produce: Rust scans every recent session JSONL
// file and queries providers via HTTP or the enabled ACP CLIs. Re-running
// that scan every time the popover opens made opening it slow and repeated the
// same work across the header and the empty-state corner control. So the state
// lives here at module scope, like `provider-models.ts` and `mcp-servers.ts`:
//
// - One prefetch at app start fills the cache before the human asks for it.
// - One module-wide timer refreshes it every five minutes. A hidden document
//   schedules nothing and a visibility change re-checks whether a refresh is due,
//   so a minimized/background webview never polls unseen.
// - Opening the popover only calls `ensureUsageLoaded()`: a fresh snapshot is
//   reused, an in-flight read is joined, and a stale/cold cache is filled. The
//   manual Refresh action calls `refreshUsage()` and coalesces with any read
//   already on its way.
// - A failed read keeps the previous snapshot on screen and reports the error
//   beside it. Only a successful newer answer replaces it.
// - Account changes call `invalidateUsageSnapshot()`: the cache becomes stale,
//   any read started before the change is detached, and its late answer is
//   discarded instead of overwriting the new epoch. Callers then refresh.
//
// The snapshot stays in memory only: nothing here writes to localStorage,
// sessionStorage, SQLite or any other persistent copy.
import { ref } from "vue";
import { commandErrorMessage, getUsageSnapshot } from "../contracts/commands";
import type { UsageSnapshot } from "../contracts/types";

/** How often the visible app refreshes the snapshot in the background. */
export const USAGE_REFRESH_INTERVAL_MS = 5 * 60 * 1000;

/** The last good snapshot, or `null` before the first successful answer. */
export const usageSnapshot = ref<UsageSnapshot | null>(null);

/** Runtime ids, not model families, identify the source of a quota. A ChatGPT
 * plan, Codex, and an ACP login can all belong to different accounts. */
export function usageForProvider(snapshot: UsageSnapshot | null, id: string | null | undefined) {
  return {
    quota: snapshot?.quotas.find((quota) => quota.providerId === id) ?? null,
    local: snapshot?.local.filter((row) => row.provider === id) ?? [],
  };
}

/** A read is on its way; surfaces show progress without blanking the snapshot. */
export const usageLoading = ref(false);

/** Why the last read failed, `null` after a good one. */
export const usageError = ref<string | null>(null);

/** A successful answer has landed at least once in this app run. */
export const usageSettled = ref(false);

/** The cached snapshot may predate an account/config change or a failure. */
export const usageStale = ref(true);

/** Cache epoch: bumped by invalidation so older replies can never land. */
let generation = 0;

/** The read currently coalescing callers, or `null` when idle. */
interface InFlightUsageRead {
  generation: number;
  promise: Promise<UsageSnapshot | null>;
}
let inFlight: InFlightUsageRead | null = null;

/** When the last read actually started, used to resume after being hidden. */
let lastAttemptMs = 0;

/**
 * Merges a successful snapshot with the previous same-epoch one when a provider
 * failed transiently (`status === "error"`): its last good windows stay on
 * screen, marked stale and carrying the provider error, instead of collapsing to
 * an empty card. Providers absent from the new snapshot are never carried over,
 * and invalidation clears the previous snapshot, so a signed-out account cannot
 * be resurrected here.
 */
function mergePartialFailure(
  previous: UsageSnapshot | null,
  next: UsageSnapshot,
): { snapshot: UsageSnapshot; error: string | null } {
  const failed: string[] = [];
  let preserved = false;
  const elapsedSecs =
    previous !== null &&
    Number.isFinite(previous.fetchedAt) &&
    Number.isFinite(next.fetchedAt)
      ? Math.max(0, next.fetchedAt - previous.fetchedAt)
      : 0;

  const quotas = next.quotas.map((quota) => {
    if (quota.status !== "error") return quota;
    failed.push(quota.error ?? `${quota.name} quota failed`);
    const prior = previous?.quotas.find(
      (candidate) => candidate.providerId === quota.providerId,
    );
    if (
      prior === undefined ||
      prior.windows.length === 0 ||
      quota.windows.length > 0
    ) {
      return quota;
    }
    preserved = true;
    const windows = prior.windows.map((win) =>
      win.resetInSecs === null
        ? win
        : { ...win, resetInSecs: Math.max(0, win.resetInSecs - elapsedSecs) },
    );
    return { ...quota, plan: quota.plan ?? prior.plan, windows };
  });

  return {
    snapshot: preserved ? { ...next, quotas } : next,
    error: failed.length > 0 ? failed.join("; ") : null,
  };
}

function startRead(): Promise<UsageSnapshot | null> {
  const readGeneration = generation;
  lastAttemptMs = Date.now();
  usageLoading.value = true;
  usageError.value = null;

  const previous = usageSnapshot.value;
  let local = previous;
  let accepting = true;
  const received = new Map(previous?.quotas.map((q) => [q.providerId, q]));
  const promise = getUsageSnapshot((update) => {
    if (!accepting || readGeneration !== generation) return;
    if (update.kind === "local") {
      local = update.data;
      for (const q of local.quotas) received.set(q.providerId, q);
    } else {
      received.set(update.data.providerId, update.data);
    }
    if (!local) return;
    // Do not age a prior window repeatedly as independent replies arrive.
    usageSnapshot.value = mergePartialFailure(previous, {
      ...local, quotas: [...received.values()],
    }).snapshot;
  })
    .then((snapshot) => {
      accepting = false;
      // A newer epoch (account/config invalidation) already replaced this read:
      // its answer describes the previous state and must not land.
      if (readGeneration !== generation) return usageSnapshot.value;
      const merged = mergePartialFailure(previous, snapshot);
      usageSnapshot.value = merged.snapshot;
      usageError.value = merged.error;
      usageStale.value = merged.error !== null;
      usageSettled.value = true;
      return merged.snapshot;
    })
    .catch((cause: unknown) => {
      accepting = false;
      if (readGeneration !== generation) return usageSnapshot.value;
      // Keep the previous snapshot on screen; a transient failure is not proof
      // that the previous usage data stopped existing.
      usageError.value = commandErrorMessage(cause);
      usageStale.value = true;
      return usageSnapshot.value;
    })
    .finally(() => {
      // Only the current request may settle the loading flag; an invalidated
      // request finishing later must not clear a newer request's spinner.
      if (inFlight !== null && inFlight.promise === promise) {
        inFlight = null;
        usageLoading.value = false;
      }
    });

  const read: InFlightUsageRead = { generation: readGeneration, promise };
  inFlight = read;
  return promise;
}

/**
 * Forces a read (or joins one already in flight). The result never rejects: a
 * failure is reported through `usageError` while the previous snapshot remains.
 */
export function refreshUsage(): Promise<UsageSnapshot | null> {
  if (inFlight !== null) return inFlight.promise;
  return startRead();
}

/**
 * Reads only when the cache is not fresh. Opening the popover uses this so a
 * fresh snapshot costs no scan, a cold cache fills, and an in-flight prefetch is
 * joined instead of duplicated.
 */
export function ensureUsageLoaded(): Promise<UsageSnapshot | null> {
  if (inFlight !== null) return inFlight.promise;
  if (usageSettled.value && !usageStale.value) {
    return Promise.resolve(usageSnapshot.value);
  }
  return startRead();
}

/**
 * Marks the cached snapshot stale after an account or provider-usage change.
 * Any read from the old epoch is detached and ignored when it settles; the
 * previous account's data must disappear immediately, even if the next read fails.
 * Callers follow this with `refreshUsage()`.
 */
export function invalidateUsageSnapshot(): void {
  generation += 1;
  usageSnapshot.value = null;
  usageSettled.value = false;
  usageStale.value = true;
  usageError.value = null;
  if (inFlight !== null) {
    inFlight = null;
    usageLoading.value = false;
  }
}

/** True while the webview can be seen; Node tests without a DOM count as visible. */
function isDocumentVisible(): boolean {
  return typeof document === "undefined" || document.visibilityState !== "hidden";
}

let pollingStarted = false;
let pollTimer: ReturnType<typeof setTimeout> | null = null;
let visibilityListenerAttached = false;

function clearPollTimer(): void {
  if (pollTimer === null) return;
  clearTimeout(pollTimer);
  pollTimer = null;
}

function schedulePoll(delay: number): void {
  if (!pollingStarted || pollTimer !== null || !isDocumentVisible()) return;
  pollTimer = setTimeout(() => {
    pollTimer = null;
    void runPollTick();
  }, Math.max(0, delay));
}

async function runPollTick(): Promise<void> {
  if (!pollingStarted) return;
  // The visibility handler normally cancels the timer while hidden; this guard
  // also covers the timer firing in the same tick the document becomes hidden.
  if (!isDocumentVisible()) return;
  await refreshUsage();
  schedulePoll(USAGE_REFRESH_INTERVAL_MS);
}

function handleVisibilityChange(): void {
  if (!pollingStarted) return;
  if (!isDocumentVisible()) {
    clearPollTimer();
    return;
  }
  if (pollTimer !== null) return;
  const elapsed =
    lastAttemptMs === 0
      ? Number.POSITIVE_INFINITY
      : Date.now() - lastAttemptMs;
  // A failed read marks the cache stale; retrying on every visibility bounce
  // would hammer a failing provider. Only an invalidation (no error) retries
  // immediately; a failure waits for the normal interval from its attempt.
  const invalidated =
    usageStale.value && usageError.value === null && usageSettled.value === false;
  if (lastAttemptMs === 0 || elapsed >= USAGE_REFRESH_INTERVAL_MS || invalidated) {
    void runPollTick();
  } else {
    schedulePoll(USAGE_REFRESH_INTERVAL_MS - elapsed);
  }
}

/**
 * Starts the one background timer. Idempotent: repeated calls never create a
 * second timer or visibility listener. A hidden document schedules no timer.
 */
export function startUsagePolling(): void {
  if (!pollingStarted) {
    pollingStarted = true;
    if (
      !visibilityListenerAttached &&
      typeof document !== "undefined" &&
      typeof document.addEventListener === "function"
    ) {
      document.addEventListener("visibilitychange", handleVisibilityChange);
      visibilityListenerAttached = true;
    }
  }
  schedulePoll(USAGE_REFRESH_INTERVAL_MS);
}

/**
 * Stops the background timer and removes its visibility listener. The app keeps
 * it running for its lifetime; tests and Vite HMR dispose use this to avoid a
 * timer outliving the module copy that started it.
 */
export function stopUsagePolling(): void {
  pollingStarted = false;
  clearPollTimer();
  if (
    visibilityListenerAttached &&
    typeof document !== "undefined" &&
    typeof document.removeEventListener === "function"
  ) {
    document.removeEventListener("visibilitychange", handleVisibilityChange);
    visibilityListenerAttached = false;
  }
}

/**
 * App-start prefetch: fills the cache without blocking the first paint and
 * ensures the single five-minute background timer is running.
 */
export function prefetchUsage(): Promise<UsageSnapshot | null> {
  startUsagePolling();
  return ensureUsageLoaded();
}

if (import.meta.hot) {
  import.meta.hot.dispose(() => {
    stopUsagePolling();
  });
}
