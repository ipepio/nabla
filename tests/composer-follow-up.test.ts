import test from "node:test";
import assert from "node:assert/strict";
import { setTimeout as tick } from "node:timers/promises";
import { effectScope, nextTick, ref } from "vue";
import { useNextPrompt } from "../src/components/chat/next-prompt.ts";

const turn = { key: "turn", workspace: 1, session: 2, user: "user", answer: "reply" };
async function settle() { await nextTick(); await tick(5); }

test("opt-in suggests on an already empty field, without input or leaking a draft", async t => {
  const scope = effectScope();
  t.after(() => scope.stop());
  const enabled = ref(false);
  const draft = ref("");
  const calls: unknown[][] = [];
  const suggestion = scope.run(() => useNextPrompt(async (...args) => {
    calls.push(args);
    return "Continue";
  }, () => enabled.value, () => turn, () => draft.value === "", 0))!;
  await settle();
  assert.equal(calls.length, 0);
  enabled.value = true;
  await settle();
  assert.equal(suggestion.text.value, "Continue");
  draft.value = "private";
  await settle();
  assert.equal(suggestion.text.value, "");
  draft.value = "private draft";
  await settle();
  draft.value = "";
  await settle();
  assert.equal(suggestion.text.value, "Continue");
  assert.deepEqual(calls, [[1, 2, "user", "reply"]]);
});

test("a skipped draft can become empty; failures retry explicitly and stale replies stay hidden", async t => {
  const scope = effectScope();
  t.after(() => scope.stop());
  const empty = ref(false);
  const current = ref<typeof turn | null>(turn);
  const pending = Promise.withResolvers<string>();
  let calls = 0;
  const suggestion = scope.run(() => useNextPrompt(async () => ++calls === 1 ? null : pending.promise,
    () => true, () => current.value, () => empty.value, 0))!;
  await settle();
  assert.equal(calls, 0);
  empty.value = true;
  await settle();
  assert.equal(suggestion.state.value, "failed");
  suggestion.retry();
  await settle();
  assert.equal(suggestion.state.value, "pending");
  current.value = null;
  await nextTick();
  pending.resolve("Late response");
  await settle();
  assert.equal(suggestion.text.value, "");
  assert.equal(suggestion.state.value, "idle");
  assert.equal(calls, 2);
});
