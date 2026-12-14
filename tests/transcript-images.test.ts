import test from "node:test";
import assert from "node:assert/strict";
import { createImageCompactor, type TranscriptImage } from "../src/lib/transcript-images.ts";

function fixture() {
  const bytes = Buffer.alloc(96 * 1024, 0x7f);
  const image = { data: bytes.toString("base64"), mimeType: "image/png" };
  const prompt = { text: "please inspect", images: [image, image] as TranscriptImage[] };
  const answer = { text: "answer", reasoning: "kept" };
  const buffer = { busy: false, queue: [] as unknown[], transcript: [prompt, answer] };
  const callbacks: (() => void)[] = [];
  let inactive = true;
  const compact = createImageCompactor(
    () => inactive ? buffer : undefined,
    (step) => callbacks.push(step),
  );
  return { bytes, image, prompt, answer, buffer, callbacks, compact, activate: () => { inactive = false; } };
}

test("inactive display copies compact one at a time without changing bytes or the wire payload", async () => {
  const f = fixture();
  f.compact("1");
  f.compact("1");
  assert.equal(f.callbacks.length, 1);
  f.callbacks.shift()!();
  assert.equal(f.prompt.images[1], f.image);
  while (f.callbacks.length) f.callbacks.shift()!();
  for (const image of f.prompt.images) {
    assert.ok(image instanceof Blob);
    assert.equal(image.type, "image/png");
    assert.deepEqual(Buffer.from(await image.arrayBuffer()), f.bytes);
    assert.ok(image.size < f.image.data.length);
  }
  assert.equal(f.image.data, f.bytes.toString("base64"));
  assert.equal(f.answer.reasoning, "kept");
  assert.equal(f.prompt.text, "please inspect");
});

test("returning to the session before the next idle slice stops compaction", () => {
  const f = fixture();
  f.compact("1");
  f.callbacks.shift()!();
  f.activate();
  f.callbacks.shift()!();
  assert.equal(f.prompt.images[1], f.image);
  f.compact("1");
  assert.equal(f.callbacks.length, 0);
});

test("busy and queued sessions, small images and malformed data stay untouched", () => {
  for (const reason of ["busy", "queue", "small", "malformed"]) {
    const f = fixture();
    f.compact("1");
    if (reason === "busy") f.buffer.busy = true;
    if (reason === "queue") f.buffer.queue.push(f.image);
    if (reason === "small") f.image.data = "AA==";
    if (reason === "malformed") f.image.data = "!".repeat(65536);
    while (f.callbacks.length) f.callbacks.shift()!();
    assert.deepEqual(f.prompt.images, [f.image, f.image]);
    if (reason === "queue") assert.equal(f.buffer.queue[0], f.image);
  }
});
