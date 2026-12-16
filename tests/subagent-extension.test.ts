// Exercise the actual extension entry, not a reconstruction of its source.
import assert from "node:assert/strict";
import { test } from "node:test";
import { registerHooks } from "node:module";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const sdk = "@earendil-works/pi-coding-agent";
const modules = new Map([
  [sdk, `
    export const CONFIG_DIR_NAME = '.pi', getAgentDir = () => 'unused';
    export class DefaultResourceLoader { async reload() {} }
    export const SessionManager = { open() {} };
    export const launches = [];
    export async function createAgentSession(opts) {
      launches.push(opts);
      return { session: {
        messages: [{ role: 'assistant', content: 'done' }],
        subscribe: () => () => {}, prompt: async () => {}, dispose() {},
      } };
    }
  `],
  ["typebox", `export const Type = new Proxy({}, { get: () => () => ({}) });`],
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

test("delegation stays per parent, excludes recursion and enforces the read allowlist", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "nabla-extension-"));
  const old = process.env.NABLA_DATA_DIR;
  process.env.NABLA_DATA_DIR = dir;
  t.after(() => {
    if (old === undefined) delete process.env.NABLA_DATA_DIR;
    else process.env.NABLA_DATA_DIR = old;
    rmSync(dir, { recursive: true, force: true });
  });
  writeFileSync(join(dir, "agents.json"), JSON.stringify({ enabled: true, profiles: [{
    enabled: true, name: "review", tools: ["read", "write", "bash", "run_agent", "run_agents"],
  }, { enabled: true, name: "docs", tools: ["read"] }] }));
  writeFileSync(join(dir, "permissions.json"), JSON.stringify({ mode: "read" }));
  const { default: register } = await import("../resources/nabla-subagents.ts");
  const { launches } = await import(sdk);
  function parent(name: string) {
    const tools = new Map();
    const hooks = new Map();
    register({
      registerTool: (tool) => tools.set(tool.name, tool),
      on: (event, handler) => hooks.set(event, handler),
    });
    assert.deepEqual([...tools.keys()], ["run_agent", "run_agents", "agent_status", "agent_cancel", "agent_send_message"]);
    const ctx = { cwd: dir, sessionManager: { getSessionFile: () => join(dir, name) } };
    return {
      run: (id: string, args = {}) => tools.get(id).execute("t", args, undefined, undefined, ctx),
      stop: () => hooks.get("session_shutdown")(),
    };
  }
  const a = parent("a.jsonl"), b = parent("b.jsonl");
  const request = { agent: "review", task: "test" };
  await a.run("run_agents", { agents: Array(5).fill(request) });
  assert.equal(launches.length, 0);
  await a.run("run_agent", request);
  assert.deepEqual(launches[0].tools, ["read"]);
  assert.ok(launches[0].excludeTools.includes("run_agent"));
  assert.equal((await a.run("agent_status")).details.children.length, 1);
  assert.deepEqual((await b.run("agent_status")).details.children, []);
  await b.run("run_agents", { agents: [request, request] });
  assert.equal(launches.length, 1);
  const batch = await b.run("run_agents", { agents: [request, { ...request, agent: "docs" }] });
  const agents = batch.details.agents;
  assert.deepEqual(agents.map((agent) => agent.status), ["done", "done"]);
  assert.notEqual(agents[0].name, agents[1].name);
  assert.equal((await a.run("agent_status")).details.children.length, 1);
  await a.stop();
  await b.stop();
});
