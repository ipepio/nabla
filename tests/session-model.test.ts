// Per-session model state (v8 of `models-by-provider.md`).
//
// The panel must show the pair of the ACTIVE session, never the global default,
// and a quick A → B → A must not let an older answer or failure land on the newer
// pick. Those are async-ordering rules, so they are pinned here through the
// controller the panel uses: one deterministic bridge per test, deferred answers
// resolved in the order the test chooses.
//
// The module's only connection to Rust is the contracts seam, replaced by an
// inert stub while the test supplies its own bridge.
import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { registerHooks } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const projectRoot = path.resolve(import.meta.dirname, "..");
const rootUrl = pathToFileURL(`${projectRoot}${path.sep}`).href;

const stubUrl = `data:text/javascript,${encodeURIComponent(
  [
    'export function commandErrorMessage(error) {',
    '  if (typeof error === "string") return error;',
    '  if (error instanceof Error) return error.message;',
    '  return "bridge error";',
    '}',
    'export async function getSessionModel() { throw new Error("stub: no bridge"); }',
    'export async function setSessionModel() { throw new Error("stub: no bridge"); }',
    'export async function getSettings() { throw new Error("stub: no bridge"); }',
    'export async function saveSettings() { throw new Error("stub: no bridge"); }',
    'export async function setSessionThinkingLevel() { throw new Error("stub: no bridge"); }',
  ].join("\n"),
)}`;

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier === "@/contracts/commands") {
      return { url: stubUrl, shortCircuit: true };
    }
    if (specifier.startsWith("@/")) {
      const mapped = new URL(`src/${specifier.slice(2)}`, rootUrl);
      const target = existsSync(fileURLToPath(mapped))
        ? mapped.href
        : `${mapped.href}.ts`;
      return nextResolve(target, context);
    }
    if (!path.extname(specifier) && specifier.startsWith(".")) {
      const candidate = new URL(`${specifier}.ts`, context.parentURL);
      if (existsSync(fileURLToPath(candidate))) {
        return nextResolve(candidate.href, context);
      }
    }
    return nextResolve(specifier, context);
  },
});

const { createSessionModelController } = await import(
  "../src/lib/session-model.ts"
);

const A = { workspaceId: 1, sessionId: "10" };
const B = { workspaceId: 1, sessionId: "11" };
const INFO_A = { provider: "anthropic", id: "a-model", name: "A Model" };
const INFO_B = { provider: "openai", id: "b-model", name: "B Model" };

/** One bridge call whose answer the test decides. */
function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

/** Lets the queued microtasks (and the selection queue) run to the next bridge call. */
function flush() {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

/** A settings object with the fields the write copies; the bridge adds nothing. */
function defaults() {
  return {
    theme: "system",
    piBinary: "pi",
    provider: "default-provider",
    model: "default-model",
    language: "en",
    showReasoning: true,
    queueMessages: true,
    enabledTools: [],
    permissionMode: "write",
    thinkingLevel: "medium",
    webSearchEnabled: false,
    webSearchInstance: "",
    webSearchCredentials: "",
  };
}

function bridge() {
  const gets = [];
  const sets = [];
  const efforts = [];
  const writes = [];
  const order = [];

  return {
    gets,
    sets,
    efforts,
    writes,
    order,
    getModel(workspaceId, sessionId) {
      const call = deferred();
      gets.push({ workspaceId, sessionId, ...call });
      order.push(`get:${sessionId}`);
      return call.promise;
    },
    setModel(workspaceId, sessionId, provider, model) {
      const call = deferred();
      sets.push({ workspaceId, sessionId, provider, model, ...call });
      order.push(`set:${sessionId}:${provider}/${model}`);
      return call.promise;
    },
    async getSettings() {
      order.push("get-settings");
      return defaults();
    },
    async saveSettings(next) {
      order.push("save-settings");
      writes.push(next);
      return next;
    },
    setThinkingLevel(workspaceId, sessionId, level) {
      efforts.push({ workspaceId, sessionId, level });
      order.push(`effort:${sessionId}:${level}`);
      return Promise.resolve(level);
    },
  };
}

test("crossed reads stay on their own session id", async () => {
  const seam = bridge();
  const models = createSessionModelController(seam);

  const readA = models.refresh(A);
  const readB = models.refresh(B);
  assert.equal(models.entry(A)?.status, "loading");
  assert.equal(models.entry(B)?.status, "loading");

  // B answers first: that must not paint B over A, and A still has no model.
  seam.gets[1].resolve(INFO_B);
  await readB;
  assert.deepEqual(models.entry(B)?.info, INFO_B);
  assert.equal(models.entry(A)?.status, "loading");
  assert.equal(models.entry(A)?.info, null);

  seam.gets[0].resolve(INFO_A);
  await readA;
  assert.deepEqual(models.entry(A)?.info, INFO_A);
});

test("an older read cannot overwrite the pair an explicit set confirmed", async () => {
  const seam = bridge();
  const models = createSessionModelController(seam);

  const oldRead = models.refresh(A);
  const picked = models.select(
    A,
    { provider: "openai", model: "new-model" },
    { wasLive: false },
  );
  await flush();
  const confirmed = { provider: "openai", id: "new-model", name: "New Model" };
  seam.sets[0].resolve(confirmed);
  await picked;

  assert.deepEqual(models.entry(A)?.info, confirmed);
  assert.equal(models.entry(A)?.status, "ready");

  // The read started before the pick; its old answer arrives last.
  seam.gets[0].resolve(INFO_A);
  await oldRead;
  assert.deepEqual(models.entry(A)?.info, confirmed);
  assert.equal(models.entry(A)?.status, "ready");
});

test("a reload after a switch cannot undo a newer pick", async () => {
  const seam = bridge();
  const models = createSessionModelController(seam);

  const pickA = models.select(
    A,
    { provider: INFO_A.provider, model: INFO_A.id },
    { wasLive: false },
  );
  await flush();
  seam.sets[0].resolve(INFO_A);
  await pickA;

  // The panel reloads the pair right after the explicit pick.
  const reloadA = models.refresh(A, { keepInfo: true });

  const pickB = models.select(
    A,
    { provider: INFO_B.provider, model: INFO_B.id },
    { wasLive: false },
  );
  await flush();
  seam.sets[1].resolve(INFO_B);
  await pickB;

  // The reload was issued before B, so it must not put A back on screen.
  seam.gets[0].resolve(INFO_A);
  await reloadA;
  assert.deepEqual(models.entry(A)?.info, INFO_B);
});

test("A then B: only B may write the state and the default", async () => {
  const seam = bridge();
  const models = createSessionModelController(seam);

  const pickA = models.select(
    A,
    { provider: INFO_A.provider, model: INFO_A.id },
    { wasLive: false },
  );
  const pickB = models.select(
    A,
    { provider: INFO_B.provider, model: INFO_B.id },
    { wasLive: false },
  );

  await flush();
  // Selections for one id reach Rust in order; B waits for A to settle.
  assert.equal(seam.sets.length, 1);
  assert.equal(seam.sets[0].provider, INFO_A.provider);

  seam.sets[0].resolve(INFO_A);
  const resultA = await pickA;
  assert.equal(resultA.latest, false, "A was superseded by B");
  assert.equal(resultA.confirmed, false);
  assert.equal(seam.writes.length, 0, "A never writes the newer default");
  assert.notDeepEqual(models.entry(A)?.info, INFO_A);

  await flush();
  assert.equal(seam.sets.length, 2);
  assert.equal(seam.sets[1].provider, INFO_B.provider);

  seam.sets[1].resolve(INFO_B);
  const resultB = await pickB;
  assert.equal(resultB.latest, true);
  assert.equal(resultB.confirmed, true);
  assert.deepEqual(models.entry(A)?.info, INFO_B);
  assert.equal(seam.writes.length, 1);
  assert.equal(seam.writes[0].provider, INFO_B.provider);
  assert.equal(seam.writes[0].model, INFO_B.id);
});

test("a failure of the superseded pick never becomes the newer pick's error", async () => {
  const seam = bridge();
  const models = createSessionModelController(seam);

  const pickA = models.select(
    A,
    { provider: INFO_A.provider, model: INFO_A.id },
    { wasLive: false },
  );
  const pickB = models.select(
    A,
    { provider: INFO_B.provider, model: INFO_B.id },
    { wasLive: false },
  );

  await flush();
  seam.sets[0].reject(new Error("A refused"));
  const resultA = await pickA;
  assert.equal(resultA.latest, false);
  assert.equal(resultA.error, null);
  assert.equal(models.entry(A)?.error, null);
  assert.equal(models.entry(A)?.saving, true, "B is still waiting");

  await flush();
  seam.sets[1].resolve(INFO_B);
  const resultB = await pickB;
  assert.equal(resultB.latest, true);
  assert.equal(resultB.error, null);
  assert.equal(models.entry(A)?.error, null);
  assert.deepEqual(models.entry(A)?.info, INFO_B);
});

test("choosing the current pair while another pick is in flight supersedes it", async () => {
  const seam = bridge();
  const models = createSessionModelController(seam);

  const read = models.refresh(A);
  seam.gets[0].resolve(INFO_A);
  await read;

  const pickB = models.select(
    A,
    { provider: INFO_B.provider, model: INFO_B.id },
    { wasLive: false },
  );
  await flush();

  // The session still shows A, but B is on its way. Choosing A again is a new
  // instruction, not a no-op: it must reach Rust after B and be the one left.
  const backToA = models.select(
    A,
    { provider: INFO_A.provider, model: INFO_A.id },
    { wasLive: false },
  );

  seam.sets[0].resolve(INFO_B);
  await pickB;
  await flush();
  assert.equal(seam.sets.length, 2);
  assert.equal(seam.sets[1].provider, INFO_A.provider);

  seam.sets[1].resolve(INFO_A);
  const result = await backToA;
  assert.equal(result.confirmed, true);
  assert.deepEqual(models.entry(A)?.info, INFO_A);
});

test("A then B then A leaves A stored, whatever order the answers arrive", async () => {
  const seam = bridge();
  const models = createSessionModelController(seam);

  const pickA1 = models.select(
    A,
    { provider: INFO_A.provider, model: INFO_A.id },
    { wasLive: false },
  );
  const pickB = models.select(
    A,
    { provider: INFO_B.provider, model: INFO_B.id },
    { wasLive: false },
  );
  const pickA2 = models.select(
    A,
    { provider: INFO_A.provider, model: INFO_A.id },
    { wasLive: false },
  );

  await flush();
  assert.equal(seam.sets.length, 1);
  seam.sets[0].resolve(INFO_A);
  await pickA1;
  await flush();

  assert.equal(seam.sets.length, 2);
  seam.sets[1].resolve(INFO_B);
  await pickB;
  await flush();

  assert.equal(seam.sets.length, 3);
  assert.equal(seam.sets[2].provider, INFO_A.provider);
  seam.sets[2].resolve(INFO_A);
  const resultA2 = await pickA2;

  assert.equal(resultA2.latest, true);
  assert.equal(resultA2.confirmed, true);
  assert.deepEqual(models.entry(A)?.info, INFO_A);
  assert.deepEqual(
    seam.sets.map((call) => `${call.provider}/${call.model}`),
    [
      `${INFO_A.provider}/${INFO_A.id}`,
      `${INFO_B.provider}/${INFO_B.id}`,
      `${INFO_A.provider}/${INFO_A.id}`,
    ],
  );
  assert.equal(seam.writes.length, 1, "only the last confirmed pick writes the default");
  assert.equal(seam.writes[0].provider, INFO_A.provider);
  assert.equal(seam.writes[0].model, INFO_A.id);
});

test("the default is written from the confirmed pair, after the switch", async () => {
  const seam = bridge();
  const models = createSessionModelController(seam);

  const picked = models.select(
    A,
    { provider: "alias-provider", model: "alias" },
    { wasLive: false },
  );
  await flush();
  const effective = { provider: "real-provider", id: "real-model", name: "Real" };
  seam.sets[0].resolve(effective);
  await picked;

  assert.equal(seam.sets.length, 1);
  assert.deepEqual(models.entry(A)?.info, effective);
  assert.equal(seam.writes.length, 1);
  assert.equal(seam.writes[0].provider, effective.provider);
  assert.equal(seam.writes[0].model, effective.id);
  assert.ok(
    seam.order.indexOf("save-settings") > seam.order.indexOf("set:10:alias-provider/alias"),
    "the default follows the confirmation, not the wish",
  );
});

test("effort follows a live switch only", async () => {
  const liveSeam = bridge();
  const live = createSessionModelController(liveSeam);
  const livePick = live.select(
    A,
    { provider: INFO_A.provider, model: INFO_A.id },
    { wasLive: true, effort: "high" },
  );
  await flush();
  liveSeam.sets[0].resolve(INFO_A);
  await livePick;
  assert.deepEqual(liveSeam.efforts, [
    { workspaceId: A.workspaceId, sessionId: Number(A.sessionId), level: "high" },
  ]);

  const stoppedSeam = bridge();
  const stopped = createSessionModelController(stoppedSeam);
  const stoppedPick = stopped.select(
    A,
    { provider: INFO_A.provider, model: INFO_A.id },
    { wasLive: false, effort: "high" },
  );
  await flush();
  stoppedSeam.sets[0].resolve(INFO_A);
  await stoppedPick;
  assert.deepEqual(stoppedSeam.efforts, [], "a stopped session keeps its pair only");
});

test("picking the pair the session already has writes nothing", async () => {
  const seam = bridge();
  const models = createSessionModelController(seam);

  const read = models.refresh(A);
  seam.gets[0].resolve(INFO_A);
  await read;

  const same = models.select(
    A,
    { provider: INFO_A.provider, model: INFO_A.id },
    { wasLive: true, effort: "high" },
  );
  const result = await same;

  assert.equal(result.confirmed, false);
  assert.equal(seam.sets.length, 0);
  assert.equal(seam.efforts.length, 0);
  assert.equal(seam.writes.length, 0);
});

test("an entry only answers for the workspace that was captured", async () => {
  const seam = bridge();
  const models = createSessionModelController(seam);

  const read = models.refresh(A);
  seam.gets[0].resolve(INFO_A);
  await read;

  assert.notEqual(models.entry(A), null);
  assert.equal(
    models.entry({ workspaceId: 2, sessionId: A.sessionId }),
    null,
    "the same id in another workspace is a different target",
  );
});
