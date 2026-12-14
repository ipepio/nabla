import test from "node:test";
import assert from "node:assert/strict";
import type { TranscriptDelta } from "../src/contracts/types.ts";
import { followSubagentTranscript } from "../src/lib/subagent-transcript.ts";

function delta(offset: number, texts: string[], reset = false): TranscriptDelta {
  return {
    cursor: { identity: "child", offset, observedLen: offset, revision: null, anchor: "a" },
    messages: texts.map((text) => ({ text, role: "assistant", at: null })),
    limit: 2,
    reset,
  };
}

test("an idle tick does not repaint; rolling the cap keeps the surviving id", async () => {
  const replies = [delta(20, ["one", "two"], true), delta(21, []), delta(31, ["three"]), delta(0, [], true)];
  const cursors: (number | undefined)[] = [];
  const frames: { id: string; text: string }[][] = [];
  const reader = followSubagentTranscript("7", async (_, cursor) => {
    cursors.push(cursor?.offset);
    return replies.shift()!;
  }, (messages) => frames.push(messages), () => {});
  for (let i = 0; i < 4; i++) await reader.refresh();
  assert.deepEqual(cursors, [undefined, 20, 21, 31]);
  assert.deepEqual(frames.map((frame) => frame.map((m) => m.text)), [["one", "two"], ["two", "three"], []]);
  assert.equal(frames[0][1].id, frames[1][0].id);
  assert.notEqual(frames[1][0].id, frames[1][1].id);
});

test("an in-flight tick drops duplicate polls but follows completion once more", async () => {
  const first = Promise.withResolvers<TranscriptDelta>();
  const offsets: (number | undefined)[] = [];
  const frames: string[][] = [];
  const reader = followSubagentTranscript("8", async (_, cursor) => {
    offsets.push(cursor?.offset);
    return offsets.length === 1 ? first.promise : delta(40, ["final"]);
  }, (messages) => frames.push(messages.map((m) => m.text)), () => {});
  const running = reader.refresh();
  await reader.refresh();
  await reader.refresh(true);
  await reader.refresh(true);
  assert.equal(offsets.length, 1);
  first.resolve(delta(20, ["working"], true));
  await running;
  assert.deepEqual(offsets, [undefined, 20]);
  assert.deepEqual(frames.at(-1), ["working", "final"]);
});

test("closing and reopening the same child ignores stale data, errors and loading events", async () => {
  const frames: string[] = [];
  const events: unknown[] = [];
  for (const fail of [false, true]) {
    const old = Promise.withResolvers<TranscriptDelta>();
    const open = (response: Promise<TranscriptDelta>) => followSubagentTranscript(
      "9", () => response, (messages) => frames.push(messages[0].text), (error) => events.push(error),
    );
    const previous = open(old.promise);
    const pending = previous.refresh();
    previous.close();
    await open(Promise.resolve(delta(50, ["new"], true))).refresh();
    if (fail) old.reject(new Error("stale"));
    else old.resolve(delta(10, ["old"], true));
    await pending;
  }
  assert.deepEqual(frames, ["new", "new"]);
  assert.deepEqual(events, [null, null]);
});

test("a transient error keeps the cursor and a replacement resets even with an identical last message", async () => {
  const offsets: (number | undefined)[] = [];
  const events: unknown[] = [];
  const frames: string[][] = [];
  const reader = followSubagentTranscript("10", async (_, cursor) => {
    offsets.push(cursor?.offset);
    if (offsets.length === 2) throw new Error("transient");
    return delta(10, [offsets.length === 1 ? "old" : "new", "same"], true);
  }, (messages) => frames.push(messages.map((m) => m.text)), (error) => events.push(error));
  for (let i = 0; i < 3; i++) await reader.refresh();
  assert.deepEqual(offsets, [undefined, 10, 10]);
  assert.deepEqual(frames, [["old", "same"], ["new", "same"]]);
  assert.ok(events[1] instanceof Error);
  assert.equal(events[2], null);
});
