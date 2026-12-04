import assert from "node:assert/strict";
import test from "node:test";
import { limitToolImages, TOOL_IMAGE_BUDGET } from "../resources/nabla-tool-image-context.ts";
import type { ContextEvent } from "@earendil-works/pi-coding-agent";

type Messages = ContextEvent["messages"];

const image = (size: number) => ({
  type: "image" as const,
  mimeType: "image/png",
  data: "A".repeat(size),
});
const result = (id: string, ...content: Array<ReturnType<typeof image> | { type: "text"; text: string }>) => ({
  role: "toolResult" as const,
  toolName: "read",
  toolCallId: id,
  isError: false,
  timestamp: 0,
  content,
});

test("caps accumulated tool images, retains the newest, and keeps text and tool call IDs", () => {
  const text = { type: "text" as const, text: "image file path" };
  const older = result("older", text, image(5));
  const newer = result("newer", image(6));
  const messages: Messages = [older, newer];
  const filtered = limitToolImages(messages, 10);
  assert.ok(filtered);
  assert.deepEqual(filtered[0], {
    ...older,
    content: [text, { type: "text", text: "[Tool image omitted from model context: image size budget exceeded.]" }],
  });
  assert.equal(filtered[1], newer);
  assert.equal(older.content[1]?.type, "image", "do not mutate saved history");
});

test("keeps user images and preserves the order of blocks within a tool result", () => {
  const user = { role: "user" as const, content: [image(20)], timestamp: 0 };
  const text = { type: "text" as const, text: "caption" };
  const latest = image(4);
  const messages: Messages = [user, result("mixed", image(9), text, latest)];
  const filtered = limitToolImages(messages, 4);
  assert.ok(filtered);
  assert.equal(filtered[0], user);
  assert.deepEqual(filtered[1], {
    ...messages[1],
    content: [{ type: "text", text: "[Tool image omitted from model context: image size budget exceeded.]" }, text, latest],
  });
});

test("does not rewrite a context at or below the budget", () => {
  assert.equal(limitToolImages([result("fit", image(TOOL_IMAGE_BUDGET))]), undefined);
});

test("bounds a transcript with dozens of screenshots to well below the provider's 48 MiB limit", () => {
  const screenshot = image(1_200_000);
  const messages = Array.from({ length: 42 }, (_, i) => result(String(i), screenshot));
  const filtered = limitToolImages(messages);
  assert.ok(filtered);
  assert.ok(Buffer.byteLength(JSON.stringify(messages)) > 48 * 1024 * 1024);
  assert.ok(Buffer.byteLength(JSON.stringify(filtered)) < 9 * 1024 * 1024);
  assert.equal(filtered.length, messages.length);
  assert.equal(filtered.at(-1), messages.at(-1));
});
