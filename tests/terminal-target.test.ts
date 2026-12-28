import { test } from "node:test";
import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { nextTick, ref } from "vue";

registerHooks({
  resolve(id, ctx, next) {
    if (id.startsWith("./") && !id.includes(".ts") && !id.includes(".vue")) return next(id + ".ts", ctx);
    if (id.endsWith(".vue")) return { url: "stub:" + id, shortCircuit: true };
    return next(id, ctx);
  },
  load(url, ctx, next) {
    if (url.startsWith("stub:")) return { format: "module", source: "export default {}", shortCircuit: true };
    return next(url, ctx);
  },
});
const dock = await import("../src/components/tools/dock.ts");
const { bindTerminal, resolveTerminal } = await import("../src/components/tools/terminal-target.ts");
const enabled = ["files", "terminal"];
function fixture(path: string) {
  const workspace = { path };
  dock.applyDock(workspace, enabled);
  const visible = ref(false);
  const request = (intent, sessionId = null, timeout = 100) => resolveTerminal(
    { intent, sessionId }, workspace, enabled,
    () => { visible.value = true; }, () => visible.value, timeout,
  );
  return { workspace, request, visible };
}

test("open and write reuse the selected split, never the first PTY; named stale writes fail", async () => {
  const { workspace, request } = fixture("/two");
  const tab = dock.openTool("terminal", workspace, enabled);
  const first = dock.focusedId.value;
  const one = bindTerminal(first, () => {});
  one.set("one");
  dock.splitPane(tab, first, "row");
  let focus = 0;
  const two = bindTerminal(dock.focusedId.value, () => { focus++; });
  two.set("two");
  assert.equal((await request("list")).sessionId, "two");
  assert.equal((await request("read")).sessionId, "two");
  assert.equal((await request("open")).sessionId, "two");
  assert.equal((await request("write")).sessionId, "two");
  assert.equal(await request("write", "one"), null);
  assert.equal(await request("write", "missing"), null);
  assert.equal(focus, 2);
  assert.equal(dock.tabs.value.length, 1);
  assert.equal((await request("open", "one")).sessionId, "one");
  assert.equal(dock.focusedId.value, first);
  one.dispose(); two.dispose();
});

test("no selected terminal: open once, wait for that exact mount; hidden tabs are not defaults", async () => {
  const { request, workspace } = fixture("/new");
  dock.openTool("terminal", workspace, enabled);
  const old = bindTerminal(dock.focusedId.value, () => {});
  old.set("old");
  dock.openTool("files", workspace, enabled);
  assert.equal((await request("read")).sessionId, null);
  assert.equal(dock.tabs.value.length, 2);
  const opening = request("open");
  const writing = request("write");
  await nextTick();
  assert.equal(dock.tabs.value.length, 3);
  const fresh = bindTerminal(dock.focusedId.value, () => {});
  fresh.set("new");
  for (const result of await Promise.all([opening, writing])) assert.equal(result.sessionId, "new");
  old.dispose(); fresh.dispose();
});

test("a close, workspace switch, failed or slow mount cannot redirect a pending write", async () => {
  const { request, visible } = fixture("/closing");
  const writing = request("write");
  await nextTick();
  const pane = bindTerminal(dock.focusedId.value, () => {});
  visible.value = false;
  pane.set("too-late");
  assert.equal(await writing, null);
  pane.dispose();
  const second = request("write");
  await nextTick();
  dock.applyDock({ path: "/elsewhere" }, enabled);
  assert.equal(await second, null);
  const another = fixture("/timeout");
  assert.equal(await another.request("write", null, 1), null);
  const disabled = await resolveTerminal({ intent: "write", sessionId: null }, { path: "/disabled" }, [],
    () => assert.fail("must not open"), () => true);
  assert.equal(disabled, null);
});

test("a background session's terminal request resolves in its own drawer", async () => {
  const wsA = { path: "/session-a" };
  const wsB = { path: "/session-b" };
  const both = ["files", "terminal"];
  dock.applyDock(wsA, both, "A");
  dock.openTool("terminal", wsA, both);
  const aPane = bindTerminal(dock.focusedId.value, () => {});
  aPane.set("pty-a");

  // B is the drawer on screen, with its own terminal.
  dock.applyDock(wsB, both, "B");
  dock.openTool("terminal", wsB, both);
  const bPane = bindTerminal(dock.focusedId.value, () => {});
  bPane.set("pty-b");

  const request = (intent: string, sessionId: string | null = null) =>
    resolveTerminal(
      { intent, sessionId, drawerSessionId: "A", workspace: wsA },
      wsB, both,
      () => { throw new Error("a background request must not reveal the drawer"); },
      () => true,
      100,
    );

  assert.equal((await request("list")).sessionId, "pty-a");
  assert.equal((await request("write", "pty-a")).sessionId, "pty-a");
  assert.equal((await request("write", "pty-b")), null);
  // B stayed the active drawer; A's focused terminal did not change.
  assert.equal(dock.activeDockKey.value, "session:B");
  assert.equal((await request("list")).workspaceSessions.includes("pty-b"), false);
  aPane.dispose();
  bPane.dispose();
});

test("a background session with no drawer yet can open a terminal on write without touching the visible drawer", async () => {
  const wsBg = { path: "/session-bg-fresh" };
  const wsVisible = { path: "/session-visible" };
  const both = ["files", "terminal"];

  dock.applyDock(wsVisible, both, "visible-chat");
  dock.openTool("files", wsVisible, both);
  const visibleTabsBefore = dock.tabs.value.map((t) => t.id);

  // `bg-fresh` has never opened its drawer yet; a `write` without sessionId
  // must create its own background dock and terminal without revealing the screen.
  const writing = resolveTerminal(
    { intent: "write", sessionId: null, drawerSessionId: "bg-fresh", workspace: wsBg },
    wsVisible, both,
    () => { throw new Error("must not reveal the visible drawer"); },
    () => true,
    200,
  );
  await nextTick();
  const bgDock = dock.dockForSession("bg-fresh", wsBg);
  assert.ok(bgDock !== undefined);
  const bgPane = dock.focusedPaneIn(bgDock, "terminal");
  assert.ok(bgPane !== undefined);
  const binding = bindTerminal(bgPane.id, () => {
    throw new Error("must not steal keyboard focus from the visible session");
  });
  binding.set("pty-bg-fresh");

  const reply = await writing;
  assert.equal(reply?.sessionId, "pty-bg-fresh");
  assert.equal(dock.activeDockKey.value, "session:visible-chat");
  assert.deepEqual(dock.tabs.value.map((t) => t.id), visibleTabsBefore);
  binding.dispose();
  dock.forgetSessionDock("bg-fresh");
});
