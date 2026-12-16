import { test } from "node:test";
import assert from "node:assert/strict";
import { ref, watch } from "vue";
import { browserActivity, visibilityRequests } from "../src/components/tools/browser-activity.ts";

test("inactive panes park layout and modal observers; only the drawn pane wakes", () => {
  const drawn = ref(false);
  let minimized = false;
  let modal = false;
  let checkDocument: (() => void) | null = null;
  let checkOverlay: (() => void) | null = null;
  let starts = 0;
  let stops = 0;
  const pane = browserActivity(() => drawn.value, {
    visible: () => !minimized,
    covered: () => modal,
    onVisibility(cb) { checkDocument = cb; return () => { checkDocument = null; }; },
    onOverlay(cb) { checkOverlay = cb; return () => { checkOverlay = null; }; },
  });
  const stop = watch(pane.active, (yes) => { if (yes) starts++; else stops++; }, { flush: "sync" });
  pane.start();
  assert.equal(checkOverlay, null);
  drawn.value = true;
  assert.equal(pane.active.value, true);
  modal = true;
  checkOverlay!();
  assert.equal(pane.active.value, false);
  minimized = true;
  checkDocument!();
  assert.equal(checkOverlay, null);
  minimized = false;
  checkDocument!();
  assert.equal(pane.active.value, false, "never flash a view above a still-open dialog");
  modal = false;
  checkOverlay!();
  assert.equal(pane.active.value, true);
  drawn.value = false;
  assert.equal(checkOverlay, null);
  for (let i = 0; i < 10; i++) { minimized = !minimized; checkDocument!(); }
  assert.deepEqual([starts, stops], [2, 2]);
  drawn.value = true;
  pane.stop();
  assert.equal(checkOverlay, null);
  assert.equal(checkDocument, null);
  assert.equal(pane.active.value, false);
  stop();
});

test("only exposed children need hiding; rapid hide/show converges on newest state", async () => {
  const calls: string[] = [];
  let resume!: () => void;
  const first = new Promise<void>((done) => { resume = done; });
  const native = visibilityRequests(async (id, show) => {
    calls.push(`${id}:${show}`);
    if (calls.length === 1) await first;
  });
  const hide = native.set("a", false);
  const show = native.set("a", true);
  resume();
  await Promise.all([hide, show]);
  assert.deepEqual(calls, ["a:false", "a:true"]);
  for (const id of ["a", "b", "c"]) await native.set(id, false);
  await native.set("c", true);
  calls.length = 0;
  await Promise.all(["a", "b", "c"].map((id) => native.set(id, false)));
  assert.deepEqual(calls, ["c:false"]);
  native.forget("c");
  await native.set("c", false);
  assert.equal(calls.length, 2);
});

test("failed native hides may be retried", async () => {
  let calls = 0;
  const native = visibilityRequests(async () => { if (!calls++) throw new Error("transient"); });
  await assert.rejects(native.set("a", false));
  await native.set("a", false);
  assert.equal(calls, 2);
});
