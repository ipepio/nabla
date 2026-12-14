import test from "node:test";
import assert from "node:assert/strict";
import { deriveTurnGroups } from "../src/components/chat/turn-groups.ts";
import { estimateContextTokens, estimateTokens } from "../src/components/chat/session-metrics.ts";

const prompt = { id: "1", text: "hello", role: "user" as const, at: null };
const answer = { id: "2", text: "hi", role: "assistant" as const, at: null };
const next = { ...prompt, id: "3" };

test("adding steps and flushing a live turn keeps unrelated settled props stable", () => {
  const history = [prompt, answer, next];
  const before = deriveTurnGroups(history, [], next.id);
  const more = [...history, { ...answer, id: "4" }];
  const live = deriveTurnGroups(more, [], next.id, before);
  assert.equal(live[0], before[0]);
  assert.notEqual(live[1], before[1]);
  const committed = deriveTurnGroups(more, [], null, live);
  assert.equal(committed[0], before[0]);
  assert.notEqual(committed[1], live[1]);
  assert.deepEqual(committed, deriveTurnGroups(more, [], null));
});

test("prepends preserve stable groups but replacing or removing a message never reuses stale content", () => {
  const before = deriveTurnGroups([prompt, answer], [], null);
  const prepended = deriveTurnGroups([next, prompt, answer], [], null, before);
  assert.equal(prepended[1], before[0]);
  const newAnswer = { ...answer, text: "reloaded" };
  const replaced = deriveTurnGroups([prompt, newAnswer], [], null, prepended);
  assert.notEqual(replaced[0], before[0]);
  assert.equal(replaced[0].answer, newAnswer);
  const rolledBack = deriveTurnGroups([prompt], [], null, replaced);
  assert.equal(rolledBack[0].answer, null);
});

test("reattributing a tool or replacing a recovered tool note invalidates the affected step", () => {
  const note = { ...answer, id: "note", role: "tool" as const };
  const history = [prompt, answer, note, { ...answer, id: "more" }];
  const tool = { stepId: answer.id, turnId: prompt.id } as Parameters<typeof deriveTurnGroups>[1][number];
  const before = deriveTurnGroups(history, [tool], null);
  tool.stepId = "more";
  const moved = deriveTurnGroups(history, [tool], null, before);
  assert.notEqual(moved[0], before[0]);
  assert.equal(moved[0].steps[1].tools[0], tool);
  const replaced = deriveTurnGroups([prompt, answer, { ...note }, history[3]], [tool], null, moved);
  assert.notEqual(replaced[0], moved[0]);
});

test("cached context length agrees with counting all strings and rounds only once", () => {
  for (const history of [[], ["a", "bc"], ["á", "😄", "code\n"]]) {
    for (const tail of ["", "a", "abc", "12345"]) {
      const chars = history.reduce((n, text) => n + text.length, 0);
      assert.equal(estimateContextTokens(chars, tail), estimateTokens([...history, tail]));
      assert.equal(estimateContextTokens(chars + tail.length, ""), Math.ceil((chars + tail.length) / 4));
    }
  }
});
