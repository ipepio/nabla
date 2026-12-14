// Sidebar batching (H4 of `odd/tasks/subagent-helpers.md`).
//
// The sidebar reads every visible chat of a workspace in one go, and that must be
// one typed IPC: Rust scans the extension's manifest directory once per batch
// (`subagent_sessions_batch`, pinned by
// `subagent_sessions_batch_scans_the_manifests_once_for_many_parents`). The
// individual read stays for cards and expanded rows, a chat that leaves the list
// takes its cached children with it, one parent's failure must not blank the
// others, and an older answer must never overwrite a newer one.
//
// `src/lib/subagent-store.ts` is a real store with a command seam, so the seam is
// resolved to `tests/support/commands-stub.ts` (see that file): no Tauri, no pi.
import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { registerHooks } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const projectRoot = pathToFileURL(
  path.resolve(import.meta.dirname, "..") + path.sep,
).href;
const commandsStub = new URL("./support/commands-stub.ts", import.meta.url).href;

// `subagent-store` runs in a webview and starts its single interval through
// `window`; Node has no window. Polling is not what this file pins, but a child
// reported as running does start the timer, so provide the two calls it uses —
// the teardown below prunes every chat and stops it again.
const timerHost = globalThis as unknown as {
  window?: {
    setInterval: (handler: () => void, ms: number) => number;
    clearInterval: (handle: number) => void;
  };
};
timerHost.window ??= {
  setInterval: (handler, ms) => globalThis.setInterval(handler, ms) as unknown as number,
  clearInterval: (handle) => globalThis.clearInterval(handle),
};

/** Node refuses a JSON module import without the attribute; the bundler accepts it. */
function withJsonAttribute(resolved: import("node:module").ResolveFnOutput) {
  if (!resolved.url.endsWith(".json")) return resolved;
  return { ...resolved, importAttributes: { type: "json" } };
}

registerHooks({
  resolve(specifier, context, nextResolve) {
    // The store's only connection to Rust: replaced by the test double so the
    // batch's own behavior can be observed without a bridge. Checked first,
    // because the relative form would otherwise resolve to the real seam.
    if (/^(\.\.?\/)+contracts\/commands$/.test(specifier) || specifier === "@/contracts/commands") {
      return nextResolve(commandsStub, context);
    }
    // Notifications need the native plugin, which has no place in a headless
    // test; the batch never depends on one firing.
    if (specifier === "./notifications") {
      return {
        url:
          "data:text/javascript," +
          encodeURIComponent(
            "export async function sendAppNotification() { return false; }",
          ),
        shortCircuit: true,
      };
    }
    // The bundle aliases `@/` to `src/` and drops the extension; both are applied
    // here exactly as Vite does.
    if (specifier.startsWith("@/")) {
      const mapped = new URL("src/" + specifier.slice(2), projectRoot);
      const target = existsSync(fileURLToPath(mapped)) ? mapped.href : `${mapped.href}.ts`;
      return withJsonAttribute(nextResolve(target, context));
    }
    if (!path.extname(specifier) && specifier.startsWith(".")) {
      const candidate = new URL(specifier + ".ts", context.parentURL);
      if (existsSync(fileURLToPath(candidate))) {
        return withJsonAttribute(nextResolve(candidate.href, context));
      }
    }
    return withJsonAttribute(nextResolve(specifier, context));
  },
});

const {
  closeSubagentView,
  openSubagentView,
  subagentTranscript,
  loadSubagentChildren,
  subagentChildrenError,
  subagentChildrenOf,
  syncWorkspaceSubagents,
} = await import("../src/lib/subagent-store.ts");
const {
  resetSubagentCalls,
  resetTranscriptReads,
  transcriptReadCount,
  setSessionTranscript,
  setSubagentBatchError,
  setSubagentBatchHandler,
  setSubagentChildren,
  setSubagentGroups,
  subagentBatchCallCount,
  subagentSingleCallCount,
} = await import("./support/commands-stub.ts");

/** One child exactly as Rust answers it, with every field the store compares. */
function child(
  sessionId: number,
  options: { agent?: string; status?: string } = {},
): Record<string, unknown> {
  return {
    sessionId,
    name: "review",
    agent: options.agent ?? "reviewer",
    sessionPath: `/data/sessions/subagents/${sessionId}.jsonl`,
    status: options.status ?? "running",
    startedAt: "2026-07-01T10:00:00Z",
    endedAt: null,
  };
}

/** One batch entry: a requested chat, its children and its own error. */
function group(
  parentSessionId: number,
  children: Record<string, unknown>[],
  error: string | null = null,
): Record<string, unknown> {
  return { parentSessionId, children, error };
}

test("a workspace sync is one batch IPC for every chat", async () => {
  resetSubagentCalls();
  setSubagentGroups([
    group(101, [child(1, { status: "running" })]),
    group(102, [child(2, { agent: "tester", status: "done" })]),
  ]);

  await syncWorkspaceSubagents(1, [101, 102]);

  assert.equal(subagentBatchCallCount(), 1, "the whole sidebar is one batch");
  assert.equal(subagentSingleCallCount(), 0, "no per-chat IPC when the batch answers");
  assert.deepEqual(
    subagentChildrenOf("101").map((entry) => entry.sessionId),
    [1],
  );
  assert.deepEqual(
    subagentChildrenOf("102").map((entry) => entry.sessionId),
    [2],
  );
  assert.equal(subagentChildrenError("101"), null);
});

test("a later batch carries the live status of the same child", async () => {
  resetSubagentCalls();
  setSubagentGroups([group(111, [child(11, { status: "running" })])]);
  await syncWorkspaceSubagents(2, [111]);
  assert.equal(subagentChildrenOf("111")[0]?.status, "running");

  setSubagentGroups([group(111, [child(11, { status: "done" })])]);
  await syncWorkspaceSubagents(2, [111]);

  assert.equal(subagentChildrenOf("111")[0]?.status, "done");
  assert.equal(subagentBatchCallCount(), 2);
  assert.equal(subagentSingleCallCount(), 0);
});

test("a chat that left the list takes its cached children with it", async () => {
  resetSubagentCalls();
  setSubagentGroups([group(121, [child(21)]), group(122, [child(22)])]);
  await syncWorkspaceSubagents(3, [121, 122]);
  assert.equal(subagentChildrenOf("122").length, 1);

  resetSubagentCalls();
  setSubagentGroups([group(121, [])]);
  await syncWorkspaceSubagents(3, [121]);

  assert.equal(subagentBatchCallCount(), 1);
  assert.deepEqual(subagentChildrenOf("122"), []);
  assert.deepEqual(subagentChildrenOf("121"), []);
});

test("an emptied workspace asks Rust nothing", async () => {
  resetSubagentCalls();

  await syncWorkspaceSubagents(4, []);

  assert.equal(subagentBatchCallCount(), 0);
  assert.equal(subagentSingleCallCount(), 0);
});

test("one parent's error leaves the other parents' children intact", async () => {
  resetSubagentCalls();
  setSubagentGroups([group(131, [child(31)]), group(132, [], "unknown session 132")]);

  await syncWorkspaceSubagents(5, [131, 132]);

  assert.equal(subagentChildrenOf("131").length, 1);
  assert.equal(subagentChildrenError("131"), null);
  assert.equal(subagentChildrenError("132"), "unknown session 132");
  assert.equal(subagentBatchCallCount(), 1);
});

test("a failed batch lands on every parent it asked for", async () => {
  resetSubagentCalls();
  setSubagentBatchError("manifest directory unreadable");

  await syncWorkspaceSubagents(6, [133, 134]);

  assert.equal(subagentChildrenError("133"), "manifest directory unreadable");
  assert.equal(subagentChildrenError("134"), "manifest directory unreadable");
});

test("a card still reads its own chat with the individual command", async () => {
  resetSubagentCalls();
  setSubagentChildren([child(41)]);

  await loadSubagentChildren(7, [141], { force: true });

  assert.equal(subagentSingleCallCount(), 1);
  assert.equal(subagentBatchCallCount(), 0);
  assert.deepEqual(
    subagentChildrenOf("141").map((entry) => entry.sessionId),
    [41],
  );
});

test("an older batch cannot overwrite a newer answer", async () => {
  resetSubagentCalls();
  const gates: Array<() => void> = [];
  const answers = [
    [group(151, [child(51, { status: "running" })])],
    [group(151, [child(51, { status: "done" })])],
  ];
  setSubagentBatchHandler(
    () =>
      new Promise((resolve) => {
        const index = gates.length;
        gates.push(() => resolve(answers[index]));
      }),
  );

  const older = syncWorkspaceSubagents(8, [151]);
  const newer = syncWorkspaceSubagents(8, [151]);
  assert.equal(gates.length, 2, "both reads reached the seam");

  // The newer answer lands first; the older one arrives afterwards and must be
  // dropped instead of restoring the pre-finish status.
  gates[1]!();
  await newer;
  assert.equal(subagentChildrenOf("151")[0]?.status, "done");

  gates[0]!();
  await older;
  assert.equal(
    subagentChildrenOf("151")[0]?.status,
    "done",
    "the older snapshot is dropped",
  );
  assert.equal(subagentBatchCallCount(), 2);
});

test("a forced post-delete refresh supersedes a pending workspace batch", async () => {
  resetSubagentCalls();
  let release!: () => void;
  setSubagentBatchHandler(() => new Promise((resolve) => {
    release = () => resolve([group(161, [child(61)])]);
  }));
  const older = syncWorkspaceSubagents(9, [161]);
  setSubagentChildren([]);
  const refresh = loadSubagentChildren(9, [161], { force: true });
  release();
  await Promise.all([older, refresh]);
  assert.equal(subagentSingleCallCount(), 1);
  assert.deepEqual(subagentChildrenOf("161"), []);
});

test("a sidebar completion refreshes the open child after the last regular poll", async () => {
  resetSubagentCalls();
  resetTranscriptReads();
  setSubagentChildren([child(71)]);
  setSessionTranscript([{ role: "assistant", text: "working", at: null }]);
  await loadSubagentChildren(10, [171]);
  openSubagentView(subagentChildrenOf("171")[0], "171", 10);
  try {
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(subagentTranscript.value[0].text, "working");
    setSessionTranscript([{ role: "assistant", text: "finished", at: null }]);
    setSubagentGroups([group(171, [child(71, { status: "done" })])]);
    await syncWorkspaceSubagents(10, [171]);
    assert.equal(subagentTranscript.value[0].text, "finished");
    assert.equal(transcriptReadCount(), 2);
  } finally {
    closeSubagentView();
    await syncWorkspaceSubagents(10, []);
  }
});

// The interval lives exactly while some child runs. Pruning every chat the tests
// populated stops it, so the test process is not kept alive by a timer (which is
// the store's own rule: nothing polls once nothing lists).
test.after(async () => {
  for (const workspaceId of [1, 2, 3, 4, 5, 6, 7, 8, 9]) {
    await syncWorkspaceSubagents(workspaceId, []);
  }
});
