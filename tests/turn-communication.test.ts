import { test } from "node:test";
import assert from "node:assert/strict";
import { deriveTurnGroups } from "../src/components/chat/turn-groups.ts";
import { turnSections } from "../src/components/chat/turn-sections.ts";

const messages = [
  { id: "u", role: "user", text: "question" },
  { id: "a", role: "assistant", text: "Looking", reasoning: "r1" },
  { id: "b", role: "assistant", text: "", reasoning: "r2" },
  { id: "c", role: "assistant", text: "Found it", reasoning: "r3" },
  { id: "d", role: "assistant", text: "Fixed", metrics: { output: 77 } },
];
const chips = ["a", "b", "c"].map(stepId => ({ stepId, turnId: "u", state: stepId === "b" ? "error" : "done" }));

for (const live of [true, false]) {
  test(`assistant updates are visible once in order, not reasoning (${live ? "live" : "restored"})`, () => {
    const [turn] = deriveTurnGroups(messages, chips, live ? "u" : null);
    const sections = turnSections(turn.steps, turn.answer, true);
    assert.deepEqual(sections.map(s => s.message?.text ?? s.steps.map(step => step.id)),
      ["Looking", ["a", "b"], "Found it", ["c"], "Fixed"]);
    assert.deepEqual(sections.flatMap(s => s.tools), chips);
    assert.equal(sections.at(-1)?.message, messages.at(-1));
  });
}

test("reasoning disabled hides empty work, not the words, recovered notes or tools", () => {
  const [turn] = deriveTurnGroups([...messages.slice(0, 4), { id: "note", role: "tool", text: "note" }], [], null);
  const sections = turnSections(turn.steps, turn.answer, false);
  assert.deepEqual(sections.map(s => s.message?.text ?? s.steps[0].notes[0].text), ["Looking", "Found it", "note"]);
  assert.equal(turnSections([], null, true).length, 0);
});
