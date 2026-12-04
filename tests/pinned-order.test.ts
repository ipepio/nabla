import assert from "node:assert/strict";
import { describe, it } from "node:test";
import type { WorkspaceInfo } from "../src/contracts/types.ts";
import {
  applyPinnedOrder,
  movePinnedWorkspace,
  pinnedIdsOf,
  stepPinnedWorkspace,
} from "../src/components/sidebar/pinned-order.ts";

function ws(id: number, pinned: boolean, pinOrder: number | null = null): WorkspaceInfo {
  return {
    id,
    path: `/tmp/ws-${id}`,
    name: `ws-${id}`,
    createdAt: "2026-01-01T00:00:00Z",
    pinned,
    lastUsedAt: null,
    pinOrder,
  };
}

describe("pinned-order", () => {
  it("extracts pinned ids in display order", () => {
    const list = [ws(10, true, 0), ws(20, true, 1), ws(30, false, null)];
    assert.deepEqual(pinnedIdsOf(list), [10, 20]);
  });

  it("moves a pinned workspace before or after another pinned workspace", () => {
    const list = [ws(1, true, 0), ws(2, true, 1), ws(3, true, 2), ws(4, false)];

    assert.deepEqual(movePinnedWorkspace(list, 3, 1, "before"), [3, 1, 2]);
    assert.deepEqual(movePinnedWorkspace(list, 1, 3, "after"), [2, 3, 1]);
    assert.deepEqual(movePinnedWorkspace(list, 1, 2, "after"), [2, 1, 3]);
    assert.deepEqual(movePinnedWorkspace(list, 3, 2, "before"), [1, 3, 2]);
  });

  it("returns null for no-op drops or unpinned workspaces", () => {
    const list = [ws(1, true, 0), ws(2, true, 1), ws(3, true, 2), ws(4, false)];

    // Already immediately before 2
    assert.equal(movePinnedWorkspace(list, 1, 2, "before"), null);
    // Already immediately after 1
    assert.equal(movePinnedWorkspace(list, 2, 1, "after"), null);
    // Dropping on itself
    assert.equal(movePinnedWorkspace(list, 2, 2, "before"), null);
    // Involving an unpinned row
    assert.equal(movePinnedWorkspace(list, 4, 1, "before"), null);
    assert.equal(movePinnedWorkspace(list, 1, 4, "before"), null);
  });

  it("steps a pinned workspace up or down and stops at boundaries", () => {
    const list = [ws(1, true, 0), ws(2, true, 1), ws(3, true, 2), ws(4, false)];

    assert.equal(stepPinnedWorkspace(list, 1, "up"), null);
    assert.deepEqual(stepPinnedWorkspace(list, 1, "down"), [2, 1, 3]);
    assert.deepEqual(stepPinnedWorkspace(list, 2, "up"), [2, 1, 3]);
    assert.deepEqual(stepPinnedWorkspace(list, 2, "down"), [1, 3, 2]);
    assert.deepEqual(stepPinnedWorkspace(list, 3, "up"), [1, 3, 2]);
    assert.equal(stepPinnedWorkspace(list, 3, "down"), null);
    assert.equal(stepPinnedWorkspace(list, 4, "up"), null);
  });

  it("applies an optimistic pinned order without moving unpinned rows", () => {
    // Unpinned rows sit before and between the pinned slots; moving the pinned
    // sequence must only permute those slots.
    const list = [
      ws(4, false, null),
      ws(1, true, 1),
      ws(5, false, null),
      ws(2, true, 3),
      ws(3, true, 4),
    ];
    const next = applyPinnedOrder(list, [3, 1, 2]);

    assert.deepEqual(
      next.map((item) => [item.id, item.pinned, item.pinOrder]),
      [
        [4, false, null],
        [3, true, 1],
        [5, false, null],
        [1, true, 3],
        [2, true, 4],
      ],
    );
  });

  it("appends omitted pinned ids after the listed ones without moving unpinned rows", () => {
    const list = [ws(1, true, 0), ws(4, false, null), ws(2, true, 2), ws(3, true, 3)];
    const next = applyPinnedOrder(list, [3]);

    assert.deepEqual(
      next.map((item) => [item.id, item.pinned, item.pinOrder]),
      [
        [3, true, 0],
        [4, false, null],
        [1, true, 2],
        [2, true, 3],
      ],
    );
  });
});
