// Exercise the real task-only Pi gate without submitting a prompt, running a tool or asking the OS.
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, writeFileSync, rmSync, symlinkSync, mkdirSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import register from "../resources/nabla-task-permissions.ts";

function fixture(t, access, confirm = async () => true) {
  const dir = mkdtempSync(join(tmpdir(), "nabla-task-hook-"));
  const cwd = join(dir, "workspace");
  mkdirSync(cwd);
  const profile = join(dir, "profile");
  mkdirSync(profile);
  const mode = value => writeFileSync(join(profile, "permissions.json"), JSON.stringify({ mode: value }));
  mode("yolo");
  const saved = { ...process.env };
  process.env.NABLA_DATA_DIR = profile;
  process.env.NABLA_TASK_ACCESS = JSON.stringify({ mode: "write", approval: "block", mcpTools: [], ...access });
  t.after(() => {
    for (const k of ["NABLA_DATA_DIR", "NABLA_TASK_ACCESS"]) {
      if (saved[k] === undefined) delete process.env[k]; else process.env[k] = saved[k];
    }
    rmSync(dir, { recursive: true, force: true });
  });
  const requests = [];
  let hook;
  let ready = false;
  register({
    on(name, fn) { if (name === "tool_call") hook = fn; },
    registerCommand(name) { if (name === "nabla-task-gate") ready = true; },
  });
  assert.ok(ready && hook);
  const run = (toolName, input = {}) => hook({ toolName, input }, {
    cwd, hasUI: true, ui: { confirm: async (title, text) => { requests.push([title, text]); return confirm(); } },
  });
  return { dir, cwd, mode, run, requests };
}

test("read stays read under YOLO and rejects traversal and symlink targets", async t => {
  const { dir, cwd, run, requests } = fixture(t, { mode: "read", approval: "ask" });
  writeFileSync(join(cwd, "report.txt"), "report");
  assert.equal(await run("read", { path: "report.txt" }), undefined);
  assert.equal(await run("ls"), undefined);
  for (const path of ["../outside", join(dir, "private"), "~/.ssh/id_rsa", ".env"]) {
    assert.equal((await run("read", { path })).block, true);
  }
  if (process.platform !== "win32") {
    symlinkSync(dir, join(cwd, "link"));
    assert.equal((await run("read", { path: "link/private" })).block, true);
  }
  assert.equal((await run("write", { path: "report.txt" })).block, true);
  assert.equal((await run("bash", { command: "pwd" })).block, true);
  assert.equal(requests.length, 0);
});

test("write allows scoped files but never silently approves a command", async t => {
  const { run, requests } = fixture(t, {});
  assert.equal(await run("write", { path: "reports/new.md", content: "ok" }), undefined);
  const refusal = await run("bash", { command: "pwd" });
  assert.equal(refusal.block, true);
  assert.match(refusal.reason, /NABLA_TASK_BLOCKED/);
  assert.equal(requests.length, 0);
});

test("approval is one-shot and is rechecked after profile tightening", async t => {
  let yes = true;
  let tighten = false;
  const { run, mode, requests } = fixture(t, { mode: "yolo", approval: "ask" }, async () => {
    if (tighten) mode("read");
    return yes;
  });
  const call = () => run("bash", { command: "npm test" });
  assert.equal(await call(), undefined);
  mode("write");
  assert.equal(await call(), undefined);
  assert.match(requests[0][1], /npm test/);
  yes = false;
  assert.equal((await call()).block, true);
  yes = true; tighten = true;
  assert.equal((await call()).block, true);
  assert.equal(requests.length, 3);
  assert.equal((await call()).block, true);
  assert.equal(requests.length, 3);
});

test("always asks before a mutation; only exact reviewed MCP names are callable", async t => {
  const { run, requests } = fixture(t, { mode: "yolo", approval: "always", mcpTools: ["mcp__demo__list"] });
  assert.equal(await run("write", {path: "notes.txt", content: "ok"}), undefined);
  assert.equal(await run("mcp__demo__list", {query: "hi"}), undefined);
  assert.equal(requests.length, 2);
  for (const tool of ["mcp__demo__other", "mcp__nabla_browser__terminal_write", "codemode", "run_agent"]) {
    assert.equal((await run(tool)).block, true);
  }
  assert.equal(requests.length, 2);
});

test("unattended YOLO refuses admin calls and missing live permission data", async t => {
  const { dir, run, requests } = fixture(t, { mode: "yolo" });
  assert.equal((await run("bash", {command: "sudo example"})).block, true);
  rmSync(join(dir, "profile/permissions.json"));
  assert.equal((await run("bash", {command: "pwd"})).block, true);
  assert.equal((await run("edit", {path: "notes.txt"})).block, true);
  assert.equal(requests.length, 0);
});
