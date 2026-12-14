import assert from "node:assert/strict";
import test from "node:test";
import { createDocumentSync } from "../src/components/tools/document-sync.ts";

const current = () => true;
const path = "/notes/a.md";

test("40 idle ticks over a minute need only two unconditional reads", async () => {
  let now = 0;
  let fullReads = 0;
  const sync = createDocumentSync(async (_, revision) => {
    if (revision === "v1") return null;
    fullReads++;
    return { content: "original", revision: "v1" };
  }, () => now);
  sync.reset("v1");
  for (let tick = 1; tick <= 40; tick++) {
    now = tick * 1500;
    await sync.poll(path, current, () => {});
  }
  assert.equal(fullReads, 2);
});

test("coalesces overlapping reads and verifies on focus even with equal metadata", async () => {
  const seen: (string | null)[] = [];
  const applied: string[] = [];
  const sync = createDocumentSync(async (_, revision) => {
    seen.push(revision);
    return revision ? null : { content: "changed", revision: "v1" };
  });
  sync.reset("v1");
  const apply = (text: string) => applied.push(text);
  await Promise.all([sync.poll(path, current, apply), sync.poll(path, current, apply, true)]);
  assert.deepEqual(seen, ["v1"]);
  await sync.poll(path, current, apply);
  assert.deepEqual(seen, ["v1", null]);
  assert.deepEqual(applied, ["changed"]);
});

test("a save or document switch invalidates an in-flight answer and its revision", async () => {
  const seen: (string | null)[] = [];
  const applied: string[] = [];
  const sync = createDocumentSync(async (file, revision) => {
    seen.push(revision);
    return { content: file, revision: "v2" };
  });
  const apply = (value: string) => applied.push(value);
  sync.reset("v1");
  const late = sync.poll(path, current, apply);
  sync.reset();
  await late;
  await sync.poll("b.md", current, apply);
  assert.deepEqual(seen, ["v1", null]);
  assert.deepEqual(applied, ["b.md"]);
});

test("a hidden pane cannot consume a change; transient errors force a fresh read", async () => {
  const seen: (string | null)[] = [];
  const applied: string[] = [];
  const sync = createDocumentSync(async (_, revision) => {
    seen.push(revision);
    if (seen.length === 2) throw new Error("file being replaced");
    return { content: "new", revision: "v2" };
  });
  sync.reset("v1");
  const apply = (value: string) => applied.push(value);
  await sync.poll(path, () => false, apply);
  await sync.poll(path, current, apply);
  await sync.poll(path, current, apply);
  assert.deepEqual(seen, ["v1", "v1", null]);
  assert.deepEqual(applied, ["new"]);
});
