// Per-session subagent restrictions on the real extension entry, with inert Pi
// and SDK mocks: no network, no inference, no child process.
import assert from "node:assert/strict";
import { test } from "node:test";
import { registerHooks } from "node:module";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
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
      const gate = globalThis.__nablaPromptGate;
      const session = {
        messages: [{ role: 'assistant', content: 'done' }],
        subscribe: () => () => {},
        prompt: async () => { if (gate) await gate; },
        abort: async () => { globalThis.__nablaAborted = (globalThis.__nablaAborted ?? 0) + 1; },
        dispose() {},
      };
      return { session };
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

const { default: register } = await import("../resources/nabla-subagents.ts");
const { launches } = await import(sdk);

const models: Record<string, { provider: string; id: string }> = {
  "nan/fast": { provider: "nan", id: "fast" },
  "nan/slow": { provider: "nan", id: "slow" },
};
const modelRegistry = {
  find(provider: string, id: string) {
    return models[`${provider}/${id}`];
  },
  getAll() {
    return Object.values(models);
  },
};

function profile(name: string, overrides: Record<string, unknown> = {}) {
  return {
    name,
    description: `${name} does one thing`,
    tools: ["read"],
    model: null,
    effort: null,
    instructions: "Do it.",
    enabled: true,
    ...overrides,
  };
}

function override(
  name: string,
  overrides: Record<string, unknown> = {},
) {
  return {
    name,
    disabled: false,
    model: null,
    effort: null,
    ...overrides,
  };
}

function scratch(t: { after: (fn: () => void) => void }, prefix = "nabla-session-agents-") {
  const dir = mkdtempSync(join(tmpdir(), prefix));
  const previousDir = process.env.NABLA_DATA_DIR;
  const previousAgents = process.env.NABLA_SESSION_AGENTS;
  process.env.NABLA_DATA_DIR = dir;
  delete process.env.NABLA_SESSION_AGENTS;
  t.after(() => {
    if (previousDir === undefined) delete process.env.NABLA_DATA_DIR;
    else process.env.NABLA_DATA_DIR = previousDir;
    if (previousAgents === undefined) delete process.env.NABLA_SESSION_AGENTS;
    else process.env.NABLA_SESSION_AGENTS = previousAgents;
    rmSync(dir, { recursive: true, force: true });
  });
  return dir;
}

function writeGlobal(dir: string, profiles: unknown[], enabled = true) {
  writeFileSync(
    join(dir, "agents.json"),
    JSON.stringify({ enabled, profiles }),
  );
}

function writeSessionOverride(dir: string, sessionName: string, body: unknown) {
  const target = join(dir, "session-agents");
  mkdirSync(target, { recursive: true });
  writeFileSync(join(target, `${sessionName}.json`), JSON.stringify(body));
}

function mount(
  dir: string,
  sessionPath: string,
  options: { active?: string[]; toolApi?: boolean } = {},
) {
  const tools = new Map<string, { execute: (...args: any[]) => Promise<any> }>();
  const hooks = new Map<string, (...args: any[]) => any>();
  const active = options.active ? [...options.active] : undefined;
  const setCalls: string[][] = [];
  const pi: Record<string, unknown> = {
    registerTool: (tool: { name: string }) => tools.set(tool.name, tool),
    on: (event: string, handler: (...args: any[]) => any) => hooks.set(event, handler),
  };
  if (active && options.toolApi !== false) {
    pi.getActiveTools = () => active.slice();
    pi.setActiveTools = (names: string[]) => {
      active.splice(0, active.length, ...names);
      setCalls.push([...names]);
    };
  }
  register(pi as never);
  const ctx = {
    cwd: dir,
    sessionManager: { getSessionFile: () => sessionPath },
    modelRegistry,
  };
  return {
    tools,
    hooks,
    active,
    setCalls,
    ctx,
    run: (name: string, args: Record<string, unknown> = {}) =>
      tools.get(name)!.execute("t", args, undefined, undefined, ctx),
    start: () => hooks.get("session_start")!({ type: "session_start", reason: "startup" }, ctx),
    before: (selectedTools?: string[]) =>
      hooks.get("before_agent_start")!(
        {
          type: "before_agent_start",
          messageType: "user",
          prompt: "hi",
          ...(selectedTools ? { systemPromptOptions: { selectedTools } } : {}),
        },
        ctx,
      ),
    stop: () => hooks.get("session_shutdown")!({ type: "session_shutdown", reason: "quit" }, ctx),
  };
}

test("session override uses env upfront, matches names trimmed/case-insensitively and only narrows globals", async (t) => {
  const dir = scratch(t);
  writeGlobal(dir, [
    profile("Review", { effort: "low" }),
    profile("docs"),
    profile("secret", { enabled: false }),
  ]);
  const envPath = join(dir, "explicit-session.json");
  process.env.NABLA_SESSION_AGENTS = envPath;
  writeFileSync(
    envPath,
    JSON.stringify({
      disabled: false,
      profiles: [
        override("  review ", { disabled: true }),
        override("DOCS ", { model: "nan/fast", effort: "HIGH" }),
        override("secret", { model: "nan/fast", effort: "low" }),
        override("ghost", { model: "nan/fast", effort: "low" }),
      ],
    }),
  );
  // The fallback file says something different; the env path wins.
  writeSessionOverride(dir, "parent.jsonl", {
    disabled: true,
    profiles: [],
  });

  launches.length = 0;
  const session = mount(dir, "/tmp/elsewhere/parent.jsonl");
  try {
    const disabled = await session.run("run_agent", { agent: "REVIEW ", task: "x" });
    assert.equal(disabled.details.status, "failed");
    assert.equal(launches.length, 0);

    const ok = await session.run("run_agent", { agent: "docs", task: "x" });
    assert.equal(ok.details.status, "done");
    assert.equal(launches.length, 1);
    assert.equal(launches[0].model, models["nan/fast"]);
    assert.equal(launches[0].thinkingLevel, "high");
    assert.deepEqual(launches[0].tools, ["read"], "session never adds tools");

    await session.run("run_agent", { agent: "secret", task: "x" });
    await session.run("run_agent", { agent: "ghost", task: "x" });
    assert.equal(launches.length, 1, "globally disabled and unknown profiles are never added");
  } finally {
    await session.stop();
  }
});

test("absent session file inherits, fallback basename works, unreadable/invalid denies all", async (t) => {
  const dir = scratch(t);
  writeGlobal(dir, [profile("review"), profile("docs")]);
  const sessionFile = join(dir, "parent", "1-123.jsonl");
  launches.length = 0;
  const session = mount(dir, sessionFile);
  try {
    await session.run("run_agent", { agent: "review", task: "x" });
    assert.equal(launches.length, 1, "no session file means inherit");

    writeSessionOverride(dir, "1-123.jsonl", {
      disabled: false,
      profiles: [override("review", { disabled: true })],
    });
    await session.run("run_agent", { agent: "review", task: "x" });
    assert.equal(launches.length, 1, "fallback path uses basename with .jsonl.json");
    await session.run("run_agent", { agent: "docs", task: "x" });
    assert.equal(launches.length, 2);

    writeFileSync(join(dir, "session-agents", "1-123.jsonl.json"), "{bad");
    await session.run("run_agent", { agent: "docs", task: "x" });
    assert.equal(launches.length, 2, "invalid JSON denies every profile");
    await session.run("run_agents", { agents: [{ agent: "docs", task: "x" }] });
    assert.equal(launches.length, 2);

    for (const invalid of [
      { disabled: false, profiles: [override("docs", { model: "acp:claude/opus" })] },
      { disabled: false, profiles: [override("docs", { model: "no-provider" })] },
      { disabled: false, profiles: [override("docs", { effort: "turbo" })] },
      { disabled: false, profiles: [override("docs")], extra: true },
      { disabled: "no", profiles: [] },
    ]) {
      writeFileSync(
        join(dir, "session-agents", "1-123.jsonl.json"),
        JSON.stringify(invalid),
      );
      await session.run("run_agent", { agent: "docs", task: "x" });
      assert.equal(launches.length, 2, `invalid override denied: ${JSON.stringify(invalid)}`);
    }

    // A directory path is unreadable as JSON and must deny rather than inherit.
    const dirPath = join(dir, "a-directory");
    mkdirSync(dirPath);
    process.env.NABLA_SESSION_AGENTS = dirPath;
    await session.run("run_agent", { agent: "docs", task: "x" });
    assert.equal(launches.length, 2);
  } finally {
    await session.stop();
  }
});

test("global master and defaults are the ceiling; all-disabled session never restores defaults", async (t) => {
  const dir = scratch(t);
  writeGlobal(dir, [profile("review")], false);
  const session = mount(dir, join(dir, "s.jsonl"));
  try {
    writeSessionOverride(dir, "s.jsonl", {
      disabled: false,
      profiles: [override("review", { model: "nan/fast", effort: "high" })],
    });
    launches.length = 0;
    await session.run("run_agent", { agent: "review", task: "x" });
    assert.equal(launches.length, 0, "master off is an absolute ceiling");

    writeGlobal(dir, [], true);
    mkdirSync(join(dir, "extensions"), { recursive: true });
    writeFileSync(
      join(dir, "extensions", "agent-profile-defaults.json"),
      readFileSync(
        join(import.meta.dirname, "..", "src-tauri", "assets", "agent-profile-defaults.json"),
        "utf8",
      ),
    );
    const allNames = ["explorer", "researcher", "worker", "judge", "judge-2"];
    writeSessionOverride(dir, "s.jsonl", {
      disabled: false,
      profiles: allNames.map((name) => override(name, { disabled: true })),
    });
    await session.run("run_agent", { agent: "explorer", task: "x" });
    await session.run("run_agents", { agents: [{ agent: "judge", task: "x" }] });
    assert.equal(launches.length, 0, "all disabled does not fall back to defaults");

    writeSessionOverride(dir, "s.jsonl", { disabled: true, profiles: [] });
    await session.run("run_agent", { agent: "worker", task: "x" });
    assert.equal(launches.length, 0, "top-level disabled denies defaults too");

    writeSessionOverride(dir, "s.jsonl", { disabled: false, profiles: [] });
    await session.run("run_agent", { agent: "worker", task: "x" });
    assert.equal(launches.length, 1, "empty session overrides inherit the defaults");
  } finally {
    await session.stop();
  }
});

test("live restrictions affect fresh run_agent/run_agents without stopping running children", async (t) => {
  const dir = scratch(t);
  writeGlobal(dir, [profile("review"), profile("docs")]);
  const gate = Promise.withResolvers<void>();
  (globalThis as any).__nablaPromptGate = gate.promise;
  (globalThis as any).__nablaAborted = 0;
  launches.length = 0;
  const session = mount(dir, join(dir, "live.jsonl"));
  try {
    const running = session.run("run_agent", { agent: "review", task: "x" });
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(launches.length, 1);
    assert.equal((await session.run("agent_status")).details.children[0].status, "running");

    writeSessionOverride(dir, "live.jsonl", { disabled: true, profiles: [] });
    const denied = await session.run("run_agent", { agent: "docs", task: "x" });
    assert.equal(denied.details.status, "failed");
    const deniedBatch = await session.run("run_agents", {
      agents: [{ agent: "docs", task: "x" }],
    });
    assert.equal(deniedBatch.details.status, "failed");
    assert.equal(launches.length, 1, "no fresh launch while the session denies delegation");
    assert.equal((globalThis as any).__nablaAborted, 0, "existing child is not stopped");
    assert.equal((await session.run("agent_status")).details.children[0].status, "running");

    gate.resolve();
    await running;
    delete (globalThis as any).__nablaPromptGate;

    writeSessionOverride(dir, "live.jsonl", {
      disabled: false,
      profiles: [override("docs", { model: "nan/slow", effort: "max" })],
    });
    const batch = await session.run("run_agents", {
      agents: [{ agent: "docs", task: "x" }],
    });
    assert.deepEqual(
      batch.details.agents.map((entry: { status: string }) => entry.status),
      ["done"],
    );
    assert.equal(launches.length, 2);
    assert.equal(launches[1].model, models["nan/slow"]);
    assert.equal(launches[1].thinkingLevel, "max");
  } finally {
    delete (globalThis as any).__nablaPromptGate;
    await session.stop();
  }
});

test("a customized profile cannot acquire shell approval from a non-interactive child", async t => {
  const dir = scratch(t);
  writeGlobal(dir, [profile("review", { tools: ["read", "edit", "bash", "powershell"] })]);
  writeFileSync(join(dir, "permissions.json"), JSON.stringify({mode:"write"}));
  writeSessionOverride(dir, "write.jsonl", {disabled:false, profiles:[override("review", { effort:"low" })]});
  const session = mount(dir, join(dir, "write.jsonl"));
  try {
    await session.run("run_agent", {agent:"review",task:"inert"});
    assert.deepEqual(launches.at(-1).tools, ["read", "edit"]);
  } finally { session.stop(); }
});

test("session_start/before_agent_start hide and restore only originally active delegation starts", async (t) => {
  const dir = scratch(t);
  writeGlobal(dir, [profile("review")]);
  const original = ["read", "agent_status", "run_agent", "bash", "run_agents"];
  const session = mount(dir, join(dir, "tools.jsonl"), { active: original });
  try {
    writeSessionOverride(dir, "tools.jsonl", { disabled: true, profiles: [] });
    session.start();
    assert.deepEqual(session.active, ["read", "agent_status", "bash"]);
    assert.equal(session.setCalls.length, 1);
    assert.ok(session.active!.includes("agent_status"), "controls stay visible");

    writeSessionOverride(dir, "tools.jsonl", { disabled: false, profiles: [] });
    session.before(session.active!.slice());
    assert.deepEqual(session.active, original, "restore keeps the original order");
    assert.equal(session.setCalls.length, 2);

    // A session that never allowed run_agent/run_agents cannot get them enabled.
    const restricted = mount(dir, join(dir, "limited.jsonl"), { active: ["read", "bash"] });
    writeSessionOverride(dir, "limited.jsonl", { disabled: false, profiles: [] });
    restricted.start();
    restricted.before(restricted.active!.slice());
    assert.deepEqual(restricted.active, ["read", "bash"]);
    assert.equal(restricted.setCalls.length, 0);
    await restricted.stop();

    // Fallback when the mock only exposes before_agent_start selectedTools.
    const fallback = mount(dir, join(dir, "fallback.jsonl"), { toolApi: false });
    writeSessionOverride(dir, "fallback.jsonl", { disabled: true, profiles: [] });
    const selected = ["read", "run_agent", "run_agents"];
    fallback.before(selected);
    assert.deepEqual(selected, ["read"]);
    writeSessionOverride(dir, "fallback.jsonl", { disabled: false, profiles: [] });
    fallback.before(selected);
    assert.deepEqual(selected, ["read", "run_agent", "run_agents"]);
  } finally {
    await session.stop();
  }
});
