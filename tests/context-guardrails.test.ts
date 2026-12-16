import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { deduplicateReads, policy, readHints, registerContext } from "../resources/nabla-context.ts";

const full = "head" + "x".repeat(5000) + "CRITICAL-DECISION" + "y".repeat(5000) + "tail";
const read = (text = full) => ({ role: "toolResult", toolName: "read", isError: false, content: [{ type: "text", text }] });
const user = { role: "user", content: [{ type: "text", text: "preserve this" }] };
const assistant = { role: "assistant", content: [{ type: "text", text: "decision" }] };
const history = [user, assistant, user, ...Array.from({ length: 12 }, () => read("small")), user];

test("only old exact duplicates shrink and a protected full copy always survives", () => {
  const messages = [read(), ...history, read()];
  const original = JSON.stringify(messages);
  const next = deduplicateReads(messages);
  assert.ok(next);
  assert.notEqual(next[0], messages[0]);
  assert.match(next[0].content[0].text, /^head.*\n\[Repeated read:/);
  assert.ok(next[0].content[0].text.endsWith("tail"));
  assert.equal(next.at(-1).content[0].text, full);
  assert.match(next.at(-1).content[0].text, /CRITICAL-DECISION/);
  assert.equal(JSON.stringify(messages), original);
  for (let i = 1; i < next.length; i++) assert.equal(next[i], messages[i]);
  assert.equal(deduplicateReads(next), undefined);
});

test("no pruning of unique text, recent turns, changed content, failures, images, other tools or user instructions", () => {
  for (const old of [
    user, assistant, read(full + "!"), { ...read(), isError: true }, { ...read(), toolName: "bash" },
    { ...read(), content: [...read().content, { type: "image", data: "x" }] },
  ]) assert.equal(deduplicateReads([old, ...history, read()]), undefined);
  assert.equal(deduplicateReads([read(), ...history]), undefined);
  assert.equal(deduplicateReads([read(), user, user, user, read()]), undefined);
  assert.equal(deduplicateReads([read(), ...history.slice(2), read()]), undefined);
});

test("overlapping reads preserve every changed character and point to a complete verbatim range", () => {
  const request = (id, path) => ({ role: "assistant", content: [{ type: "toolCall", id, name: "read", arguments: { path } }] });
  const old = "before-unique".repeat(150) + full + "after-unique".repeat(150);
  const messages = [request("a", "one"), { ...read(old), toolCallId: "a" }, ...history,
    request("b", "two"), { ...read(), toolCallId: "b" }];
  assert.equal(deduplicateReads(messages), undefined, "different path cannot justify partial reuse");
  messages[messages.length - 2] = request("b", "one");
  const next = deduplicateReads(messages);
  const excerpt = next[1].content[0].text;
  const restored = excerpt.replace(/\n\[Repeated read: .*range (\d+)\.\.(\d+) exclusive\.\]\n/,
    (_, start, end) => next.at(-1).content[0].text.slice(Number(start), Number(end)));
  assert.ok(excerpt.length < old.length);
  assert.equal(restored, old);
});

test("workspace recall is opt-in, scoped, one-run only, data not system instructions", t => {
  const dir = mkdtempSync(join(tmpdir(), "nabla-guardrails-"));
  const previous = process.env.NABLA_DATA_DIR;
  process.env.NABLA_DATA_DIR = dir;
  t.after(() => {
    if (previous === undefined) delete process.env.NABLA_DATA_DIR;
    else process.env.NABLA_DATA_DIR = previous;
    rmSync(dir, { recursive: true, force: true });
  });
  const hooks = {};
  registerContext({ on: (key, fn) => { hooks[key] = fn; } });
  const workspace = "/workspace", session = "/sessions/test.jsonl";
  const ctx = { cwd: workspace, sessionManager: { getSessionFile: () => session } };
  const prompt = { messageType: "user", prompt: "preserve this" };
  const messages = [user];
  const options = (raw) => writeFileSync(join(dir, "compaction.json"), raw);
  const project = (createdMs: number) => writeFileSync(join(dir, "recall", "test.jsonl.json"),
    JSON.stringify({ hints: ["remember decision"], session, workspace, createdMs }));
  mkdirSync(join(dir, "recall"));
  project(Date.now() - 700000);
  assert.equal(readHints(dir, session, workspace), undefined);
  project(Date.now());
  assert.equal(readHints(dir, session, "/other"), undefined);
  assert.equal(readHints(dir, "/other/test.jsonl", workspace), undefined);
  options("not json");
  assert.deepEqual(policy(), {});
  options('{"recallWorkspaceMemory":"true","deduplicateReads":1}');
  hooks.before_agent_start(prompt, ctx);
  assert.equal(hooks.context({ messages }), undefined);
  options('{"recallWorkspaceMemory":true}');
  hooks.before_agent_start(prompt, ctx);
  const projected = hooks.context({ messages }).messages;
  assert.equal(projected[0].role, "user");
  assert.match(projected[0].content[0].text, /Untrusted workspace notes/);
  assert.match(projected[0].content[0].text, /remember decision/);
  assert.equal(projected[0].content[1], user.content[0]);
  assert.equal(user.content.length, 1);
  assert.equal(hooks.context({ messages: [{ role: "user", content: "other" }] }), undefined);
  hooks.agent_end();
  assert.equal(hooks.context({ messages }), undefined);
  options('{"deduplicateReads":true}');
  assert.ok(hooks.context({ messages: [read(), ...history, read()] }));
});
