// The tools drawer's visibility belongs to the chat, not to the app (issues #2
// and #3).
//
// The dock's tabs stay workspace-scoped: switching chats must not reset them.
// What changes with the chat is only whether the drawer is shown, so this suite
// exercises the state a writable computed reads and writes in `App.vue`. A chat
// that never wrote a value is closed, and the no-session shell keeps its own
// fallback so opening the drawer before the first selection cannot leak into the
// first chat.
import { test } from "node:test";
import assert from "node:assert/strict";

import {
  toolsDrawerVisible,
  writeToolsDrawerVisible,
} from "../src/lib/tools-drawer-visibility.ts";

/** The two stores `App.vue` keeps: one map and one fallback value. */
function harness() {
  const bySession = new Map<string, boolean>();
  let fallback = false;

  return {
    read(sessionId: string | null): boolean {
      return toolsDrawerVisible(bySession, sessionId, fallback);
    },
    write(sessionId: string | null, open: boolean): void {
      const nextFallback = writeToolsDrawerVisible(bySession, sessionId, open);
      if (nextFallback !== null) fallback = nextFallback;
    },
  };
}

test("a chat that never opened the drawer starts closed", () => {
  const drawer = harness();

  assert.equal(drawer.read("10"), false);
});

test("opening the drawer in one chat does not open it in another (issue #2)", () => {
  const drawer = harness();
  drawer.write("10", true);

  assert.equal(drawer.read("10"), true);
  assert.equal(drawer.read("11"), false);
});

test("returning to a chat restores the side it was left on (issue #3)", () => {
  const drawer = harness();

  drawer.write("10", false);
  drawer.write("11", true);

  assert.equal(drawer.read("10"), false, "closed in A, still closed on return");
  assert.equal(drawer.read("11"), true, "open in B, still open on return");
});

test("rapid switching keeps each chat's last write", () => {
  const drawer = harness();

  drawer.write("10", true);
  drawer.write("11", false);
  drawer.write("10", false);
  drawer.write("11", true);

  assert.equal(drawer.read("10"), false);
  assert.equal(drawer.read("11"), true);

  drawer.write("10", true);
  assert.equal(drawer.read("10"), true);
  assert.equal(drawer.read("11"), true);
});

test("the no-session fallback is separate from every chat", () => {
  const drawer = harness();

  drawer.write(null, true);
  assert.equal(drawer.read(null), true);
  assert.equal(drawer.read("10"), false, "the first chat starts closed");

  drawer.write("10", true);
  drawer.write(null, false);
  assert.equal(drawer.read(null), false);
  assert.equal(drawer.read("10"), true, "the chat keeps its own state");
});
