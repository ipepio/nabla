// Exercise the real Pi hook without a terminal, OS authentication or provider.
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import register from "../resources/nabla-permissions.ts";

test("a visible terminal remains subject to permissions; headless sudo never waits for a password", async t => {
  const dir = mkdtempSync(join(tmpdir(), "nabla-pty-modes-"));
  const old = process.env.NABLA_DATA_DIR;
  const display = process.env.NABLA_SUDO_DISPLAY;
  const polkit = process.env.NABLA_SUDO_POLKIT;
  process.env.NABLA_DATA_DIR = dir;
  // The headless case must stay headless when the test runner itself was
  // launched by a desktop Nabla session with a valid graphical helper.
  delete process.env.NABLA_SUDO_DISPLAY;
  delete process.env.NABLA_SUDO_POLKIT;
  t.after(() => {
    if (polkit !== undefined) process.env.NABLA_SUDO_POLKIT = polkit;
    if (display !== undefined) process.env.NABLA_SUDO_DISPLAY = display;
    if (old === undefined) delete process.env.NABLA_DATA_DIR;
    else process.env.NABLA_DATA_DIR = old;
    rmSync(dir, { recursive: true, force: true });
  });
  const mode = (mode: string) => writeFileSync(join(dir, "permissions.json"), JSON.stringify({ mode }));
  let hook;
  register({ on(name, fn) { assert.equal(name, "tool_call"); hook = fn; } });
  const messages = [];
  const ctx = { hasUI: true, ui: { confirm: async (_, text) => { messages.push(text); return false; } } };
  const terminal = () => hook({ toolName: "mcp__nabla_browser__terminal_write", input: { text: "echo example", pressEnter: true } }, ctx);
  const bash = (command: string) => hook({ toolName: "bash", input: { command } }, ctx);
  mode("read");
  assert.equal((await terminal()).block, true);
  assert.equal(messages.length, 0);
  mode("write");
  assert.equal((await terminal()).block, true);
  assert.match(messages[0], /echo example/);
  mode("yolo");
  assert.equal(await terminal(), undefined);
  for (const command of ["sudo example", "cd . && /usr/bin/sudo example", "sudo -S example", "sudo -n example"]) {
    const result = await bash(command);
    assert.equal(result.block, true);
    assert.match(result.reason, /Nothing ran/);
  }
  for (const command of ["echo sudo", "echo 'sudo example'"]) {
    assert.equal(await bash(command), undefined);
  }
  assert.equal(messages.length, 1);
});
