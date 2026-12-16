// Issue #9: a send that finishes after the human switched conversations must
// clear the sent draft without touching the draft now on screen.
import { test } from "node:test";
import assert from "node:assert/strict";
import { effectScope, nextTick, ref } from "vue";

import {
  draftKeyFor,
  usePromptDraft,
  type PromptDraft,
} from "../src/components/chat/use-prompt-draft.ts";

function installStorage(): Map<string, string> {
  const data = new Map<string, string>();
  const localStorage = {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => {
      data.set(key, value);
    },
    removeItem: (key: string) => {
      data.delete(key);
    },
  };
  (globalThis as unknown as { window: unknown }).window = {
    localStorage,
    setTimeout: (cb: () => void, ms: number) => setTimeout(cb, ms),
    clearTimeout: (id: ReturnType<typeof setTimeout>) => clearTimeout(id),
  };
  return data;
}

function wait(ms = 10): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

test("switching before debounce keeps each draft, including a blank one, under its own key", async () => {
  const data = installStorage();
  const key = ref("a");
  data.set("b", "B");
  const scope = effectScope();
  const draft = scope.run(() => usePromptDraft(() => key.value))!;
  draft.text.value = "A";
  key.value = "b";
  await nextTick();
  assert.equal(draft.text.value, "B");
  assert.equal(data.get("a"), "A");
  key.value = "c";
  await nextTick();
  assert.equal(draft.text.value, "");
  draft.clear();
  assert.equal(data.get("b"), "B");
  key.value = "a";
  await nextTick();
  assert.equal(draft.text.value, "A");
  scope.stop();
});

test("forget clears sent draft keys without touching the visible draft", async () => {
  const data = installStorage();
  const sentKey = draftKeyFor("a", 1);
  const visibleKey = draftKeyFor("b", 1);
  assert.ok(sentKey !== null && visibleKey !== null);
  data.set(sentKey, "draft A");
  data.set(visibleKey, "draft B");

  let draft!: PromptDraft;
  const scope = effectScope();
  scope.run(() => {
    draft = usePromptDraft(() => visibleKey, 0);
  });
  await nextTick();
  assert.equal(draft.text.value, "draft B");

  // A's send settles after the switch to B: A is forgotten, B is untouched.
  draft.forget(sentKey);
  assert.equal(draft.text.value, "draft B");
  assert.equal(data.get(visibleKey), "draft B");
  assert.equal(data.get(sentKey), undefined);
  scope.stop();
});

test("clear empties the visible draft and both sent keys", async () => {
  const data = installStorage();
  const newKey = draftKeyFor(null, 2);
  const sessionKey = draftKeyFor("c", 2);
  assert.ok(newKey !== null && sessionKey !== null);
  const key = ref<string | null>(sessionKey);

  let draft!: PromptDraft;
  const scope = effectScope();
  scope.run(() => {
    draft = usePromptDraft(() => key.value, 0);
  });

  data.set(newKey, "draft new");
  draft.text.value = "draft C";
  await wait();
  assert.equal(data.get(sessionKey), "draft C");

  draft.clear(newKey, sessionKey);
  assert.equal(draft.text.value, "");
  assert.equal(data.get(sessionKey), undefined);
  assert.equal(data.get(newKey), undefined);
  scope.stop();
});
