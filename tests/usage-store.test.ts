// Usage snapshot cache (phase 4): one shared snapshot, prefetched at app start,
// refreshed by one five-minute timer only while visible, coalescing concurrent
// requests, discarding stale replies, keeping previous data on errors, and
// invalidating on account changes. Nothing is persisted to web storage.
import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { registerHooks } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import type { UsageSnapshot } from "../src/contracts/types.ts";

const projectRoot = pathToFileURL(
  path.resolve(import.meta.dirname, "..") + path.sep,
).href;
const commandsStub = new URL("./support/commands-stub.ts", import.meta.url).href;

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (/^(\.\.?\/)+contracts\/commands$/.test(specifier) || specifier === "@/contracts/commands") {
      return nextResolve(commandsStub, context);
    }
    if (specifier.startsWith("@/")) {
      const mapped = new URL("src/" + specifier.slice(2), projectRoot);
      const target = existsSync(fileURLToPath(mapped)) ? mapped.href : `${mapped.href}.ts`;
      return nextResolve(target, context);
    }
    if (!path.extname(specifier) && specifier.startsWith(".")) {
      const candidate = new URL(specifier + ".ts", context.parentURL);
      if (existsSync(fileURLToPath(candidate))) {
        return nextResolve(candidate.href, context);
      }
    }
    return nextResolve(specifier, context);
  },
});

const {
  USAGE_REFRESH_INTERVAL_MS,
  ensureUsageLoaded,
  invalidateUsageSnapshot,
  prefetchUsage,
  refreshUsage,
  startUsagePolling,
  stopUsagePolling,
  usageError,
  usageForProvider,
  usageLoading,
  usageSettled,
  usageSnapshot,
  usageStale,
} = await import("../src/lib/usage-store.ts");
const {
  resetUsageSnapshotCalls,
  setUsageSnapshot,
  setUsageSnapshotError,
  setUsageSnapshotHandler,
  usageSnapshotCallCount,
} = await import("./support/commands-stub.ts");

function snapshot(fetchedAt: number, tokens = 10): UsageSnapshot {
  return {
    quotas: [],
    local: [],
    totalTodayTokens: tokens,
    totalWeekTokens: tokens,
    totalTodayCost: 0,
    totalWeekCost: 0,
    fetchedAt,
  };
}

const SNAP_A = snapshot(1_700_000_000, 100);
const SNAP_B = snapshot(1_700_000_300, 200);

function deferred<T>(): {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (reason?: unknown) => void;
} {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function resetStore(): void {
  stopUsagePolling();
  invalidateUsageSnapshot();
  resetUsageSnapshotCalls();
  usageSnapshot.value = null;
  usageError.value = null;
  usageLoading.value = false;
  usageSettled.value = false;
  usageStale.value = true;
}

test("usage tabs and header scope local tokens and plan limits to exact runtime ids", () => {
  const data = snapshot(1_700_000_000);
  for (const id of ["openai", "openai-codex", "acp:codex", "anthropic", "acp:claude-code", "acp:antigravity", "gemini"]) {
    data.local.push({
      provider: id, model: "shared", todayTokens: 10, weekTokens: 20, monthTokens: 30,
      todayCost: 0, weekCost: 0, monthCost: 0, turns: 1,
    });
    const direct = id === "openai";
    data.quotas.push({
      providerId: id, name: id, plan: null, status: direct ? "local_only" : "ok", error: null,
      windows: direct ? [] : [{ label: "5h", usedPercent: 70, resetAt: null, resetInSecs: 60 }],
    });
  }
  for (const { providerId } of data.quotas) {
    const scoped = usageForProvider(data, providerId);
    assert.deepEqual(scoped.local.map((row) => row.provider), [providerId]);
    assert.equal(scoped.quota?.providerId, providerId);
  }
  assert.deepEqual(usageForProvider(data, "openai").quota?.windows, []);
  assert.equal(usageForProvider(data, "other-openai").quota, null);
  assert.deepEqual(usageForProvider(null, "openai").local, []);
});

test("local and provider progress arrive independently and cannot outlive a read", async () => {
  resetStore();
  const stub = await import("./support/commands-stub.ts");
  const pending = deferred<UsageSnapshot>();
  setUsageSnapshotHandler(() => pending.promise);
  const read = refreshUsage();
  const publish = stub.usageProgress!;
  const quota = { providerId: "p", status: "ok", windows: [] };
  publish({ kind: "quota", data: quota });
  publish({ kind: "local", data: SNAP_A });
  assert.equal(usageSnapshot.value?.totalTodayTokens, 100);
  assert.equal(usageSnapshot.value?.quotas[0]?.providerId, "p");
  assert.equal(usageLoading.value, true);
  publish({ kind: "quota", data: { ...quota, providerId: "other" } });
  assert.equal(usageSnapshot.value?.quotas.length, 2);
  invalidateUsageSnapshot();
  publish({ kind: "local", data: SNAP_B });
  pending.resolve(SNAP_A);
  await read;
  assert.equal(usageSnapshot.value, null);
});

test("a successful refresh stores the shared snapshot and marks it fresh", async () => {
  resetStore();
  setUsageSnapshot(SNAP_A);

  await refreshUsage();

  assert.deepEqual(usageSnapshot.value, SNAP_A);
  assert.equal(usageError.value, null);
  assert.equal(usageLoading.value, false);
  assert.equal(usageSettled.value, true);
  assert.equal(usageStale.value, false);
  assert.equal(usageSnapshotCallCount(), 1);
});

test("opening reuses a fresh snapshot instead of scanning again", async () => {
  resetStore();
  setUsageSnapshot(SNAP_A);

  await ensureUsageLoaded();
  await ensureUsageLoaded();
  await ensureUsageLoaded();

  assert.equal(usageSnapshotCallCount(), 1);
  assert.deepEqual(usageSnapshot.value, SNAP_A);
});

test("account invalidation marks the cache stale and the next open refetches", async () => {
  resetStore();
  setUsageSnapshot(SNAP_A);
  await ensureUsageLoaded();

  invalidateUsageSnapshot();
  assert.equal(usageStale.value, true);
  // Never show the previous account's quota in the new account.
  assert.equal(usageSnapshot.value, null);

  setUsageSnapshot(SNAP_B);
  await ensureUsageLoaded();

  assert.equal(usageSnapshotCallCount(), 2);
  assert.deepEqual(usageSnapshot.value, SNAP_B);
  assert.equal(usageStale.value, false);
});

test("concurrent refreshes and opens coalesce into one scan", async () => {
  resetStore();
  const pending = deferred<UsageSnapshot>();
  setUsageSnapshotHandler(() => pending.promise);

  const p1 = refreshUsage();
  const p2 = refreshUsage();
  const p3 = ensureUsageLoaded();
  const p4 = refreshUsage();

  assert.equal(usageSnapshotCallCount(), 1);
  assert.equal(usageLoading.value, true);

  pending.resolve(SNAP_A);
  await Promise.all([p1, p2, p3, p4]);

  assert.equal(usageSnapshotCallCount(), 1);
  assert.deepEqual(usageSnapshot.value, SNAP_A);
  assert.equal(usageLoading.value, false);
});

test("a failed refresh keeps the previous snapshot and reports the error", async () => {
  resetStore();
  setUsageSnapshot(SNAP_A);
  await refreshUsage();

  setUsageSnapshotError("provider scan failed");
  await refreshUsage();

  assert.deepEqual(usageSnapshot.value, SNAP_A);
  assert.equal(usageError.value, "provider scan failed");
  assert.equal(usageStale.value, true);
  assert.equal(usageLoading.value, false);
  assert.equal(usageSnapshotCallCount(), 2);

  setUsageSnapshot(SNAP_B);
  await refreshUsage();

  assert.deepEqual(usageSnapshot.value, SNAP_B);
  assert.equal(usageError.value, null);
  assert.equal(usageStale.value, false);
});

test("an invalidated stale reply cannot overwrite the newer epoch", async () => {
  resetStore();
  const first = deferred<UsageSnapshot>();
  const second = deferred<UsageSnapshot>();
  let call = 0;
  setUsageSnapshotHandler(() => {
    call += 1;
    return call === 1 ? first.promise : second.promise;
  });

  const oldRead = refreshUsage();
  invalidateUsageSnapshot();
  const newRead = refreshUsage();
  assert.equal(usageSnapshotCallCount(), 2);

  second.resolve(SNAP_B);
  await newRead;
  assert.deepEqual(usageSnapshot.value, SNAP_B);

  first.resolve(SNAP_A);
  await oldRead;

  assert.deepEqual(usageSnapshot.value, SNAP_B);
  assert.equal(usageError.value, null);
  assert.equal(usageLoading.value, false);
});

test("a late rejection from an invalidated epoch cannot set the error", async () => {
  resetStore();
  const first = deferred<UsageSnapshot>();
  const second = deferred<UsageSnapshot>();
  let call = 0;
  setUsageSnapshotHandler(() => {
    call += 1;
    return call === 1 ? first.promise : second.promise;
  });

  const oldRead = refreshUsage();
  invalidateUsageSnapshot();
  const newRead = refreshUsage();

  second.resolve(SNAP_B);
  await newRead;

  first.reject(new Error("old account failed"));
  await oldRead;

  assert.deepEqual(usageSnapshot.value, SNAP_B);
  assert.equal(usageError.value, null);
  assert.equal(usageLoading.value, false);
});

test("prefetch starts one five-minute timer and a hidden document does not poll", async () => {
  resetStore();
  const scheduled = new Map<number, { fn: () => void; delay: number }>();
  let nextTimerId = 0;
  const realSetTimeout = globalThis.setTimeout;
  const realClearTimeout = globalThis.clearTimeout;
  const globalRecord = globalThis as unknown as Record<string, unknown>;
  const hadDocument = "document" in globalRecord;
  const previousDocument = globalRecord.document;

  let visibility: "visible" | "hidden" = "visible";
  const listeners = new Set<() => void>();
  const fakeDocument = {
    get visibilityState() {
      return visibility;
    },
    addEventListener(type: string, fn: () => void) {
      if (type === "visibilitychange") listeners.add(fn);
    },
    removeEventListener(type: string, fn: () => void) {
      if (type === "visibilitychange") listeners.delete(fn);
    },
  };
  const setVisibility = (next: "visible" | "hidden"): void => {
    visibility = next;
    for (const listener of [...listeners]) listener();
  };

  globalRecord.document = fakeDocument;
  globalThis.setTimeout = ((fn: () => void, delay?: number) => {
    const id = ++nextTimerId;
    scheduled.set(id, { fn, delay: Number(delay ?? 0) });
    return id as unknown as ReturnType<typeof setTimeout>;
  }) as typeof setTimeout;
  globalThis.clearTimeout = ((id: unknown) => {
    scheduled.delete(Number(id));
  }) as typeof clearTimeout;

  try {
    setUsageSnapshot(SNAP_A);
    await prefetchUsage();

    assert.equal(usageSnapshotCallCount(), 1);
    assert.equal(scheduled.size, 1);
    const firstTimer = [...scheduled.values()][0]!;
    assert.equal(firstTimer.delay, USAGE_REFRESH_INTERVAL_MS);

    // Calling start/prefetch again never creates a second timer or a new scan.
    startUsagePolling();
    await prefetchUsage();
    assert.equal(scheduled.size, 1);
    assert.equal(usageSnapshotCallCount(), 1);

    // The visible timer tick refreshes and arms the single next timer.
    const firstEntry = [...scheduled.entries()][0]!;
    scheduled.delete(firstEntry[0]);
    setUsageSnapshot(SNAP_B);
    firstEntry[1].fn();
    await new Promise<void>((resolve) => realSetTimeout(resolve, 0));
    assert.equal(usageSnapshotCallCount(), 2);
    assert.deepEqual(usageSnapshot.value, SNAP_B);
    assert.equal(scheduled.size, 1);
    assert.equal([...scheduled.values()][0]!.delay, USAGE_REFRESH_INTERVAL_MS);

    // Hidden: the scheduled timer is cancelled and a tick that slips through
    // performs no scan and schedules nothing.
    setVisibility("hidden");
    assert.equal(scheduled.size, 0);

    // Make a timer exist, then fire it while hidden without a visibility event.
    setVisibility("visible");
    assert.equal(scheduled.size, 1);
    const hiddenTimerEntry = [...scheduled.entries()][0]!;
    visibility = "hidden";
    scheduled.delete(hiddenTimerEntry[0]);
    hiddenTimerEntry[1].fn();
    await new Promise<void>((resolve) => realSetTimeout(resolve, 0));
    assert.equal(usageSnapshotCallCount(), 2);
    assert.equal(scheduled.size, 0);

    // Becoming visible again resumes on schedule without an immediate scan.
    setVisibility("visible");
    assert.equal(scheduled.size, 1);
    assert.equal(usageSnapshotCallCount(), 2);
    const resumed = [...scheduled.values()][0]!;
    assert.ok(resumed.delay > 0 && resumed.delay <= USAGE_REFRESH_INTERVAL_MS);

    stopUsagePolling();
    assert.equal(scheduled.size, 0);
    assert.equal(listeners.size, 0);
  } finally {
    stopUsagePolling();
    globalThis.setTimeout = realSetTimeout;
    globalThis.clearTimeout = realClearTimeout;
    if (hadDocument) {
      globalRecord.document = previousDocument;
    } else {
      delete globalRecord.document;
    }
  }
});

function quotaSnapshot(
  fetchedAt: number,
  quotas: UsageSnapshot["quotas"],
): UsageSnapshot {
  return { ...snapshot(fetchedAt, 50), quotas };
}

test("a partial provider failure preserves same-account windows and marks it stale", async () => {
  resetStore();
  const goodOpenAI: UsageSnapshot["quotas"][number] = {
    providerId: "openai",
    name: "ChatGPT / Codex",
    plan: "Plus",
    windows: [
      {
        label: "5h",
        usedPercent: 20,
        resetAt: null,
        resetInSecs: 600,
      },
    ],
    status: "ok",
    error: null,
  };
  const first = quotaSnapshot(1_700_000_000, [goodOpenAI]);
  const failed = quotaSnapshot(1_700_000_120, [
    {
      providerId: "openai",
      name: "ChatGPT / Codex",
      plan: null,
      windows: [],
      status: "error",
      error: "quota endpoint timed out",
    },
  ]);
  setUsageSnapshot(first);
  await refreshUsage();

  setUsageSnapshot(failed);
  await refreshUsage();

  const quota = usageSnapshot.value?.quotas[0];
  assert.equal(quota?.status, "error");
  assert.equal(quota?.error, "quota endpoint timed out");
  assert.equal(quota?.plan, "Plus");
  assert.equal(quota?.windows.length, 1);
  assert.equal(quota?.windows[0]?.usedPercent, 20);
  // The cached countdown ages with the snapshot age.
  assert.equal(quota?.windows[0]?.resetInSecs, 480);
  assert.equal(usageError.value, "quota endpoint timed out");
  assert.equal(usageStale.value, true);
  assert.equal(usageSettled.value, true);
  assert.equal(usageLoading.value, false);

  const recovered = quotaSnapshot(1_700_000_240, [
    { ...goodOpenAI, windows: [{ ...goodOpenAI.windows[0]!, usedPercent: 25 }] },
  ]);
  setUsageSnapshot(recovered);
  await refreshUsage();
  assert.equal(usageSnapshot.value?.quotas[0]?.windows[0]?.usedPercent, 25);
  assert.equal(usageError.value, null);
  assert.equal(usageStale.value, false);
});

test("invalidation prevents a partial failure from resurrecting signed-out quotas", async () => {
  resetStore();
  const claude: UsageSnapshot["quotas"][number] = {
    providerId: "claude",
    name: "Claude",
    plan: "Pro",
    windows: [
      {
        label: "5h",
        usedPercent: 35,
        resetAt: null,
        resetInSecs: 300,
      },
    ],
    status: "ok",
    error: null,
  };
  setUsageSnapshot(quotaSnapshot(1_700_000_000, [claude]));
  await refreshUsage();

  invalidateUsageSnapshot();
  assert.equal(usageSnapshot.value, null);

  setUsageSnapshot(
    quotaSnapshot(1_700_000_120, [
      {
        providerId: "claude",
        name: "Claude",
        plan: null,
        windows: [],
        status: "error",
        error: "not signed in",
      },
    ]),
  );
  await ensureUsageLoaded();

  const quota = usageSnapshot.value?.quotas[0];
  assert.equal(quota?.providerId, "claude");
  assert.deepEqual(quota?.windows, []);
  assert.equal(quota?.error, "not signed in");
  assert.equal(usageError.value, "not signed in");
  assert.equal(usageStale.value, true);
});

test("a failed read does not retry on every visibility bounce", async () => {
  resetStore();
  const scheduled = new Map<number, { fn: () => void; delay: number }>();
  let nextTimerId = 0;
  const realSetTimeout = globalThis.setTimeout;
  const realClearTimeout = globalThis.clearTimeout;
  const globalRecord = globalThis as unknown as Record<string, unknown>;
  const hadDocument = "document" in globalRecord;
  const previousDocument = globalRecord.document;
  let visibility: "visible" | "hidden" = "visible";
  const listeners = new Set<() => void>();
  const fakeDocument = {
    get visibilityState() {
      return visibility;
    },
    addEventListener(type: string, fn: () => void) {
      if (type === "visibilitychange") listeners.add(fn);
    },
    removeEventListener(type: string, fn: () => void) {
      if (type === "visibilitychange") listeners.delete(fn);
    },
  };
  const setVisibility = (next: "visible" | "hidden"): void => {
    visibility = next;
    for (const listener of [...listeners]) listener();
  };

  globalRecord.document = fakeDocument;
  globalThis.setTimeout = ((fn: () => void, delay?: number) => {
    const id = ++nextTimerId;
    scheduled.set(id, { fn, delay: Number(delay ?? 0) });
    return id as unknown as ReturnType<typeof setTimeout>;
  }) as typeof setTimeout;
  globalThis.clearTimeout = ((id: unknown) => {
    scheduled.delete(Number(id));
  }) as typeof clearTimeout;

  try {
    setUsageSnapshotError("provider scan failed");
    await prefetchUsage();
    assert.equal(usageSnapshotCallCount(), 1);
    assert.equal(usageError.value, "provider scan failed");
    assert.equal(usageStale.value, true);
    assert.equal(scheduled.size, 1);

    for (let bounce = 0; bounce < 4; bounce += 1) {
      setVisibility("hidden");
      assert.equal(scheduled.size, 0);
      setVisibility("visible");
      assert.equal(usageSnapshotCallCount(), 1);
      assert.equal(scheduled.size, 1);
      const delay = [...scheduled.values()][0]!.delay;
      assert.ok(delay > 0 && delay <= USAGE_REFRESH_INTERVAL_MS);
    }
  } finally {
    stopUsagePolling();
    globalThis.setTimeout = realSetTimeout;
    globalThis.clearTimeout = realClearTimeout;
    if (hadDocument) {
      globalRecord.document = previousDocument;
    } else {
      delete globalRecord.document;
    }
  }
});

test("usage snapshots stay in memory and never touch web storage", async () => {
  resetStore();
  const touched: string[] = [];
  const globalRecord = globalThis as unknown as Record<string, unknown>;
  const previousDescriptor = Object.getOwnPropertyDescriptor(
    globalRecord,
    "localStorage",
  );
  Object.defineProperty(globalRecord, "localStorage", {
    configurable: true,
    writable: true,
    value: {
      getItem(key: string) {
        touched.push(`get:${key}`);
        return null;
      },
      setItem(key: string) {
        touched.push(`set:${key}`);
      },
      removeItem(key: string) {
        touched.push(`remove:${key}`);
      },
    },
  });

  try {
    setUsageSnapshot(SNAP_A);
    await refreshUsage();
    assert.deepEqual(usageSnapshot.value, SNAP_A);
    assert.deepEqual(touched, []);
  } finally {
    if (previousDescriptor !== undefined) {
      Object.defineProperty(globalRecord, "localStorage", previousDescriptor);
    } else {
      delete globalRecord.localStorage;
    }
  }
});
