// Inline composer suggestions (issue #8): one ghost suggestion when empty and
// local history completion while typing. No DOM or model call is involved in
// the policy this file pins.
import test from "node:test";
import assert from "node:assert/strict";
import {
  applyPrediction,
  composerPrediction,
  predictionAcceptsKey,
  recentPromptCandidates,
} from "../src/components/chat/composer-prediction.ts";

const base = {
  candidates: ["explain the drawer state", "explain the transcript cache"],
  emptySuggestion: "Type the next prompt…",
  disabled: false,
  composing: false,
  menuOpen: false,
};

test("empty input shows exactly one suggestion, accepted only with plain ArrowRight", () => {
  const prediction = composerPrediction({ ...base, text: "", focused: false });
  assert.deepEqual(prediction, {
    kind: "empty",
    text: "Type the next prompt…",
    suffix: "Type the next prompt…",
  });
  assert.deepEqual(applyPrediction(prediction!), {
    text: "Type the next prompt…",
    caret: "Type the next prompt…".length,
  });
  assert.equal(predictionAcceptsKey(prediction, "ArrowRight"), true);
  assert.equal(predictionAcceptsKey(prediction, "Tab"), false);
  assert.equal(predictionAcceptsKey(prediction, "ArrowRight", { shift: true }), false);
  assert.equal(predictionAcceptsKey(prediction, "ArrowRight", { ctrl: true }), false);
  assert.equal(predictionAcceptsKey(prediction, "Enter"), false);
});

test("inline completion extends a matching prompt only at a collapsed caret at the end", () => {
  const prediction = composerPrediction({
    ...base,
    text: "explain the d",
    caret: 13,
    selectionEnd: 13,
    focused: true,
  });
  assert.deepEqual(prediction, {
    kind: "inline",
    text: "explain the drawer state",
    suffix: "rawer state",
  });
  assert.equal(
    composerPrediction({ ...base, text: "explain the d", caret: 12, selectionEnd: 12, focused: true }),
    null,
  );
  assert.equal(
    composerPrediction({ ...base, text: "explain the d", caret: 13, selectionEnd: 11, focused: true }),
    null,
  );
  assert.equal(
    composerPrediction({ ...base, text: "explain the d", caret: 13, selectionEnd: 13, focused: false }),
    null,
  );
  assert.equal(
    composerPrediction({ ...base, text: "explain the x", caret: 13, selectionEnd: 13, focused: true }),
    null,
  );
  assert.equal(
    composerPrediction({ ...base, text: "explain the drawer state", caret: 24, selectionEnd: 24, focused: true }),
    null,
  );
});

test("inline completion uses Tab or ArrowRight, but never Enter or a chord", () => {
  const prediction = composerPrediction({
    ...base,
    text: "explain the d",
    caret: 13,
    selectionEnd: 13,
    focused: true,
  });
  assert.equal(predictionAcceptsKey(prediction, "ArrowRight"), true);
  assert.equal(predictionAcceptsKey(prediction, "Tab"), true);
  assert.equal(predictionAcceptsKey(prediction, "Enter"), false);
  assert.equal(predictionAcceptsKey(prediction, "Tab", { shift: true }), false);
});

test("IME composition, an open menu and disabled input suppress every suggestion", () => {
  for (const blocked of [
    { ...base, disabled: true },
    { ...base, composing: true },
    { ...base, menuOpen: true },
  ]) {
    assert.equal(composerPrediction({ ...blocked, text: "" }), null);
    assert.equal(
      composerPrediction({
        ...blocked,
        text: "explain the d",
        caret: 13,
        selectionEnd: 13,
        focused: true,
      }),
      null,
    );
  }
});

test("recent prompt candidates are newest-first, unique and exclude attachments or multiline prose", () => {
  const messages = [
    { role: "user", text: "first" },
    { role: "assistant", text: "first answer" },
    { role: "user", text: "second", images: [{}] },
    { role: "user", text: "  third  " },
    { role: "user", text: "first" },
    { role: "user", text: "line one\nline two" },
    { role: "user", text: "   " },
    { role: "user", text: "fourth" },
  ];
  assert.deepEqual(recentPromptCandidates(messages), ["fourth", "first", "third"]);
  assert.deepEqual(recentPromptCandidates(messages, 2), ["fourth", "first"]);
});

test("predictive text is optional while the empty AI follow-up has its own switch", () => {
  const off = { ...base, predictiveText: false, focused: true };
  assert.equal(
    composerPrediction({ ...off, text: "explain the d", caret: 13, selectionEnd: 13 }),
    null,
  );
  assert.deepEqual(
    composerPrediction({ ...off, text: "" }),
    {
      kind: "empty",
      text: "Type the next prompt…",
      suffix: "Type the next prompt…",
    },
  );
});
