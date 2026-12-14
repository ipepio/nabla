// Selection policy of the read-only subagent view (issue #1).
//
// The child view covers the chat that delegated to it, so selecting another
// workspace's chat must replace it with the target conversation. Selecting the
// child's own parent keeps the deliberate opening, and no open child means there
// is nothing to dismiss.
import { test } from "node:test";
import assert from "node:assert/strict";

import { subagentViewSurvivesSelection } from "../src/lib/subagent-selection.ts";

const OPEN_CHILD = { parentSessionId: "10", workspaceId: 1 };

test("selecting a chat in another workspace replaces the open child view", () => {
  assert.equal(
    subagentViewSurvivesSelection(OPEN_CHILD, { sessionId: "20", workspaceId: 2 }),
    false,
  );
});

test("a reused parent id in another workspace still replaces the child view", () => {
  assert.equal(
    subagentViewSurvivesSelection(OPEN_CHILD, { sessionId: "10", workspaceId: 2 }),
    false,
  );
});

test("selecting another chat in the same workspace replaces the child view", () => {
  assert.equal(
    subagentViewSurvivesSelection(OPEN_CHILD, { sessionId: "11", workspaceId: 1 }),
    false,
  );
});

test("re-selecting the parent chat keeps the deliberate child opening", () => {
  assert.equal(
    subagentViewSurvivesSelection(OPEN_CHILD, { sessionId: "10", workspaceId: 1 }),
    true,
  );
});

test("an empty selection closes the child view", () => {
  assert.equal(subagentViewSurvivesSelection(OPEN_CHILD, null), false);
});

test("no open child survives every selection", () => {
  assert.equal(
    subagentViewSurvivesSelection(null, { sessionId: "20", workspaceId: 2 }),
    true,
  );
});
