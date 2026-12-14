// Retry state of the update check (issue #6).
//
// A network failure must leave the sidebar action usable: only an attempt in
// flight may disable it, and a failed attempt has to be startable again once
// connectivity returns. The failure is kept for the retry invitation and the
// next attempt clears it, so a retry never inherits the previous answer — while
// the silent background poll still records nothing when it fails.
import { test } from "node:test";
import assert from "node:assert/strict";

import {
  applyUpdateCheckOutcome,
  beginUpdateCheck,
  canCheckForUpdate,
  idleUpdateCheck,
} from "../src/lib/update-check.ts";
import type { UpdateInfo } from "../src/contracts/types.ts";

const INFO: UpdateInfo = {
  currentVersion: "0.4.12",
  latestVersion: "0.4.13",
  available: true,
  releaseUrl: "https://github.com/ipepio/nabla/releases/tag/v0.4.13",
  notes: "",
  assetName: "Nabla_0.4.13_amd64.deb",
  assetUrl:
    "https://github.com/ipepio/nabla/releases/download/v0.4.13/Nabla_0.4.13_amd64.deb",
  assetSize: 95_000_000,
  assetSha256: null,
};

test("a failed check leaves the action idle instead of stuck", () => {
  const state = applyUpdateCheckOutcome(
    { ok: false, error: "Could not reach GitHub Releases: connection refused" },
    true,
  );

  assert.equal(state.checking, false);
  assert.equal(state.error, "Could not reach GitHub Releases: connection refused");
  assert.equal(canCheckForUpdate(state), true);
});

test("a failed check can be retried and the retry starts a fresh attempt", () => {
  let state = beginUpdateCheck();
  assert.equal(canCheckForUpdate(state), false);

  state = applyUpdateCheckOutcome({ ok: false, error: "offline" }, true);
  // Connectivity is back: the same action is allowed to run again.
  assert.equal(canCheckForUpdate(state), true);

  state = beginUpdateCheck();
  assert.deepEqual(state, { checking: true, error: null });

  state = applyUpdateCheckOutcome({ ok: true, info: INFO }, true);
  assert.deepEqual(state, idleUpdateCheck());
});

test("a successful check clears a previous failure", () => {
  const failed = applyUpdateCheckOutcome({ ok: false, error: "offline" }, true);
  assert.equal(failed.error, "offline");

  const succeeded = applyUpdateCheckOutcome({ ok: true, info: INFO }, true);
  assert.equal(succeeded.error, null);
  assert.equal(succeeded.checking, false);
});

test("the silent background poll records no error but still settles", () => {
  const state = applyUpdateCheckOutcome({ ok: false, error: "offline" }, false);

  assert.deepEqual(state, idleUpdateCheck());
  assert.equal(canCheckForUpdate(state), true);
});

test("only an attempt in flight closes the action", () => {
  assert.equal(canCheckForUpdate(idleUpdateCheck()), true);
  assert.equal(canCheckForUpdate(beginUpdateCheck()), false);
  assert.equal(
    canCheckForUpdate(
      applyUpdateCheckOutcome({ ok: true, info: INFO }, false),
    ),
    true,
  );
});
