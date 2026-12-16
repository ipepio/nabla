import test from "node:test";
import assert from "node:assert/strict";
import { IdleSessions, IDLE_MS } from "../src/lib/session-idle.ts";

test("keep the three most recently used sessions; require a full idle grace", () => {
  const idle = new IdleSessions();
  const ids = ["a", "b", "c", "d", "e"];
  ids.forEach((id, i) => idle.touch(id, i));
  assert.equal(idle.candidate(ids, () => false, 100), null);
  assert.equal(idle.candidate(ids, () => false, IDLE_MS + 10), "a");
  idle.touch("a", IDLE_MS + 11);
  assert.equal(idle.candidate(ids, () => false, IDLE_MS + 12), "b");
  assert.equal(idle.candidate(["a", "d", "e"], () => false, IDLE_MS * 3), null);
});

test("protected work renews the lease and a replaced child starts fresh", () => {
  const idle = new IdleSessions();
  const ids = ["a", "b", "c", "d", "e"];
  idle.candidate(ids, () => false, 0);
  assert.equal(idle.candidate(ids, (id) => id !== "b", IDLE_MS), "b");
  idle.candidate(ids.filter((id) => id !== "b"), () => false, IDLE_MS + 1);
  assert.equal(idle.candidate(ids, () => false, IDLE_MS + 2), null);
});
