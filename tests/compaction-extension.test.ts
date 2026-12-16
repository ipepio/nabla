// Exercise the real compaction extension entry with a mocked Pi module.
import assert from "node:assert/strict";
import { test } from "node:test";
import { registerHooks } from "node:module";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const sdk = "@earendil-works/pi-coding-agent";
const modules = new Map([
  [
    sdk,
    `
      export function estimateTokens(m) { return m.tokens; }
      export async function compact(...args) {
        globalThis.__compactionCalls.push(args);
        if (globalThis.__compactionFailure) throw globalThis.__compactionFailure;
        return {
          summary: "summary from the selected model",
          firstKeptEntryId: "kept-1",
          tokensBefore: 100,
          usage: { totalTokens: 5 },
          details: { readFiles: ["a.ts"], modifiedFiles: [] },
        };
      }
    `,
  ],
]);
registerHooks({
  resolve(id, ctx, next) {
    if (modules.has(id)) return { url: `fixture:${id}`, shortCircuit: true };
    return next(id, ctx);
  },
  load(url, ctx, next) {
    if (url.startsWith("fixture:")) {
      return { source: modules.get(url.slice(8))!, format: "module", shortCircuit: true };
    }
    return next(url, ctx);
  },
});

function writeProjection(dir: string, body: string) {
  writeFileSync(join(dir, "compaction.json"), body);
}

function harness(models: Record<string, object>, authError?: string) {
  const hooks = new Map<string, (event: object, ctx: object) => Promise<unknown>>();
  register({
    getThinkingLevel: () => "medium",
    on: (event: string, handler: (event: object, ctx: object) => Promise<unknown>) =>
      hooks.set(event, handler),
  });
  const notices: { message: string; type: string }[] = [];
  const registry = {
    find(provider: string, id: string) {
      return models[`${provider}/${id}`];
    },
    async getApiKeyAndHeaders() {
      if (authError !== undefined) return { ok: false, error: authError };
      return { ok: true, apiKey: "key", headers: { "x-test": "yes" }, env: { TEST_ENV: "1" } };
    },
    streamSimple() {
      return "stream";
    },
  };
  const updates = [];
  const ctx = {
    model: { provider: "main", id: "chat", contextWindow: 272000 },
    modelRegistry: registry,
    sessionManager: { getSessionId: () => "session-1" },
    ui: {
      notify: (message: string, type: string) => notices.push({ message, type }),
      setStatus(key, raw) {
        assert.equal(key, "nabla.compaction");
        updates.push(JSON.parse(raw));
      },
    },
  };
  const run = (signal = new AbortController().signal) =>
    hooks.get("session_before_compact")!(
      {
        preparation: { tokensBefore: 100, messagesToSummarize: [] },
        branchEntries: [],
        customInstructions: undefined,
        reason: "threshold",
        willRetry: false,
        signal,
      },
      ctx,
    );
  return { run, notices, updates, hooks, ctx };
}

const { default: register, parseCompactionModel, readCompactionModel } = await import(
  "../resources/nabla-compaction.ts"
);

test("the compaction extension selects the configured model, uses native compaction and reads the projection per hook", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "nabla-compaction-"));
  const previousDir = process.env.NABLA_DATA_DIR;
  process.env.NABLA_DATA_DIR = dir;
  t.after(() => {
    if (previousDir === undefined) delete process.env.NABLA_DATA_DIR;
    else process.env.NABLA_DATA_DIR = previousDir;
    rmSync(dir, { recursive: true, force: true });
    delete globalThis.__compactionCalls;
    delete globalThis.__compactionFailure;
  });
  globalThis.__compactionCalls = [];
  globalThis.__compactionFailure = undefined;

  const fast = { provider: "nan", id: "fast", contextWindow: 1_000_000 };
  const other = { provider: "openai", id: "other", contextWindow: 272_000 };
  const { run, notices } = harness({ "nan/fast": fast, "openai/other": other });

  assert.equal(await run(), undefined, "no projection means Pi's default compaction");
  assert.equal(globalThis.__compactionCalls.length, 0);

  writeProjection(dir, JSON.stringify({ model: "nan/fast" }));
  const result = await run();
  assert.equal(globalThis.__compactionCalls.length, 1);
  const args = globalThis.__compactionCalls[0];
  assert.equal(args[1], fast);
  assert.equal(args[2], "key");
  assert.deepEqual(args[3], { "x-test": "yes" });
  assert.equal(args[6], "off", "custom summary requests run without extra reasoning");
  assert.equal(typeof args[7], "function", "Pi's runtime stream handles provider auth");
  assert.deepEqual(args[8], { TEST_ENV: "1" });
  assert.equal(args[11], "session-1");
  assert.equal(result.compaction.summary, "summary from the selected model");
  assert.deepEqual(notices, []);

  // The preference is live: the next compaction reads the updated projection.
  writeProjection(dir, JSON.stringify({ model: "openai/other" }));
  await run();
  assert.equal(globalThis.__compactionCalls.length, 2);
  assert.equal(globalThis.__compactionCalls[1][1], other);

  writeProjection(dir, JSON.stringify({ model: null }));
  assert.equal(await run(), undefined);
  assert.equal(globalThis.__compactionCalls.length, 2);
});

test("missing model, missing credentials and request failure fall back to Pi's session model", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "nabla-compaction-fallback-"));
  const previousDir = process.env.NABLA_DATA_DIR;
  process.env.NABLA_DATA_DIR = dir;
  t.after(() => {
    if (previousDir === undefined) delete process.env.NABLA_DATA_DIR;
    else process.env.NABLA_DATA_DIR = previousDir;
    rmSync(dir, { recursive: true, force: true });
    delete globalThis.__compactionCalls;
    delete globalThis.__compactionFailure;
  });
  writeProjection(dir, JSON.stringify({ model: "nan/missing" }));

  globalThis.__compactionCalls = [];
  globalThis.__compactionFailure = undefined;
  const missing = harness({});
  assert.equal(await missing.run(), undefined);
  assert.equal(globalThis.__compactionCalls.length, 0);
  assert.equal(missing.notices.length, 1);
  assert.match(missing.notices[0].message, /could not be used/);
  assert.equal(missing.notices[0].type, "warning");

  writeProjection(dir, JSON.stringify({ model: "nan/fast" }));
  const noAuth = harness({ "nan/fast": { provider: "nan", id: "fast" } }, "No API key found");
  assert.equal(await noAuth.run(), undefined);
  assert.equal(noAuth.notices.length, 1);
  assert.match(noAuth.notices[0].message, /credentials unavailable/);

  globalThis.__compactionFailure = new Error("provider overloaded");
  const failed = harness({ "nan/fast": { provider: "nan", id: "fast" } });
  assert.equal(await failed.run(), undefined);
  assert.equal(globalThis.__compactionCalls.length, 1);
  assert.equal(failed.notices.length, 1);
  assert.doesNotMatch(failed.notices[0].message, /provider overloaded/);
  assert.equal(failed.updates.at(-1).fallback, true);
  assert.equal(failed.updates.at(-1).model, "main/chat");
});

test("cancellation is never converted into a fallback", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "nabla-compaction-abort-"));
  const previousDir = process.env.NABLA_DATA_DIR;
  process.env.NABLA_DATA_DIR = dir;
  t.after(() => {
    if (previousDir === undefined) delete process.env.NABLA_DATA_DIR;
    else process.env.NABLA_DATA_DIR = previousDir;
    rmSync(dir, { recursive: true, force: true });
    delete globalThis.__compactionCalls;
    delete globalThis.__compactionFailure;
  });
  writeProjection(dir, JSON.stringify({ model: "nan/fast" }));
  globalThis.__compactionCalls = [];
  globalThis.__compactionFailure = new Error("aborted");
  const { run, notices } = harness({ "nan/fast": { provider: "nan", id: "fast" } });
  const controller = new AbortController();
  controller.abort();
  await assert.rejects(run(controller.signal));
  assert.deepEqual(notices, []);
});

test("short checkpoints keep history, user focus, model and reasoning; status has no content", async t => {
  const dir = mkdtempSync(join(tmpdir(), "nabla-checkpoint-"));
  const old = process.env.NABLA_DATA_DIR;
  process.env.NABLA_DATA_DIR = dir;
  globalThis.__compactionCalls = [];
  t.after(() => {
    if (old === undefined) delete process.env.NABLA_DATA_DIR;
    else process.env.NABLA_DATA_DIR = old;
    delete globalThis.__compactionCalls;
    rmSync(dir, { recursive: true, force: true });
  });
  const { ctx, hooks, updates } = harness({ "p/tiny": { provider: "p", id: "tiny", contextWindow: 9000 } });
  const preparation = { previousSummary: "PRIVATE".repeat(5000), messagesToSummarize: [{ tokens: 2000 }] };
  const event = { preparation, customInstructions: "Preserve the design", signal: new AbortController().signal, reason: "overflow" };
  writeProjection(dir, JSON.stringify({ compactSummaries: true }));
  await hooks.get("session_before_compact")(event, ctx);
  const args = globalThis.__compactionCalls[0];
  assert.equal(args[0], preparation);
  assert.equal(args[0].previousSummary.length, 35000);
  assert.equal(args[1], ctx.model);
  assert.match(args[4], /Preserve the design/);
  assert.match(args[4], /constraints/);
  assert.equal(args[6], "medium");
  await hooks.get("session_compact")({ compactionEntry: { summary: "PRIVATE" } }, ctx);
  assert.deepEqual(updates.map(x => x.phase), ["running", "complete"]);
  assert.equal(updates[1].chars, 7);
  assert.ok(updates[1].durationMs >= 0);
  writeProjection(dir, JSON.stringify({ model: "p/tiny" }));
  assert.equal(await hooks.get("session_before_compact")(event, ctx), undefined);
  assert.equal(globalThis.__compactionCalls.length, 1, "skip undersized models");
  await hooks.get("session_compact_failed")({ aborted: true, errorMessage: "PRIVATE" }, ctx);
  assert.equal(updates.at(-1).phase, "aborted");
  assert.doesNotMatch(JSON.stringify(updates), /PRIVATE/);
});

test("projection parsing ignores null, malformed and incomplete values", () => {
  assert.deepEqual(parseCompactionModel(" nan/fast "), { provider: "nan", id: "fast" });
  assert.deepEqual(parseCompactionModel("openai/meta/llama"), { provider: "openai", id: "meta/llama" });
  for (const raw of [null, undefined, "", "no-slash", "provider/", "/model", 42]) {
    assert.equal(parseCompactionModel(raw), undefined, String(raw));
  }
  assert.equal(readCompactionModel(""), undefined);
  assert.equal(readCompactionModel("/no/such/dir"), undefined);
});
