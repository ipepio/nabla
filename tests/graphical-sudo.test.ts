// No real sudo, askpass process, registry, desktop or credentials.
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { graphicalSudo } from "../resources/nabla-permissions.ts";

const display = ":0";
const trusted = (path: string) => path === "/usr/lib/ssh/x11-ssh-askpass";

function fixture(t) {
  const dir = mkdtempSync(join(tmpdir(), "nabla-native-"));
  const old = process.env.NABLA_DATA_DIR;
  process.env.NABLA_DATA_DIR = dir;
  t.after(() => {
    if (old === undefined) delete process.env.NABLA_DATA_DIR;
    else process.env.NABLA_DATA_DIR = old;
    rmSync(dir, { recursive: true, force: true });
  });
  const set = (mode, theme = "system") => writeFileSync(join(dir, "permissions.json"), JSON.stringify({ mode, theme }));
  set("yolo");
  return set;
}

test("one explicit graphical authorization in Nabla, even in YOLO, with OS-only askpass", async t => {
  fixture(t);
  const input = { command: "sudo -- /usr/bin/example /tmp/package" };
  const asked: string[] = [];
  const answer = await graphicalSudo(input, { hasUI: true, ui: { confirm: async (title, body) => {
    asked.push(body);
    assert.match(title, /Nabla/);
    return true;
  } } }, display, trusted);
  assert.equal(answer, undefined);
  assert.deepEqual(asked, ["sudo -- /usr/bin/example /tmp/package"]);
  assert.doesNotMatch(input.command, /XENVIRONMENT/);
  assert.match(input.command, /SUDO_ASKPASS=\/usr\/lib\/ssh\/x11-ssh-askpass/);
  assert.match(input.command, /\/usr\/bin\/sudo -k -A .* -- \/usr\/bin\/example \/tmp\/package$/);
  assert.doesNotMatch(input.command, /-S\b|\||\n|;|\$\(/);
});

test("missing trusted desktop helper, compound commands, alternate credential channels and cancellation all fail closed", async t => {
  fixture(t);
  let questions = 0;
  const ctx = { hasUI: true, ui: { confirm: async () => { questions++; return false; } } };
  for (const command of ["sudo -S example", "sudo -A example", "sudo --prompt=test example", "sudo example; echo done",
    "cd /tmp && sudo -- example", "sudo example $(id)", "sudo example\nmalformed", "sudo ./local", "sudo VAR=value example"]) {
    const input = { command };
    assert.equal((await graphicalSudo(input, ctx, display, trusted))?.block, true);
    assert.equal(input.command, command);
  }
  const input = { command: "sudo example" };
  assert.ok((await graphicalSudo(input, ctx, display, () => false))?.block);
  assert.ok((await graphicalSudo(input, ctx, "remote:1", trusted))?.block);
  assert.ok((await graphicalSudo(input, { ...ctx, hasUI: false }, display, trusted))?.block);
  assert.equal(questions, 0);
  assert.ok((await graphicalSudo(input, ctx, display, trusted))?.block);
  assert.equal(questions, 1);
  assert.equal(input.command, "sudo example");
});

test("prefers native Polkit (pkexec --disable-internal-agent) when available, even without DISPLAY", async t => {
  fixture(t);
  const input = { command: "sudo -- /usr/bin/pacman -U /tmp/nabla.pkg.tar.zst" };
  const answer = await graphicalSudo(
    input,
    { hasUI: true, ui: { confirm: async () => true } },
    undefined,
    path => path === "/usr/bin/pkexec",
    true,
  );
  assert.equal(answer, undefined);
  assert.equal(
    input.command,
    "/usr/bin/pkexec --disable-internal-agent /usr/bin/pacman -U /tmp/nabla.pkg.tar.zst",
  );
});

test("only known system palettes are eligible; missing styles do not change the helper or approval", async t => {
  const set = fixture(t);
  const ctx = { hasUI: true, ui: { confirm: async () => true } };
  const askpassAndStyles = (path: string) => path !== "/usr/bin/pkexec";
  for (const mode of ["dark", "light", "system", "../../other"]) {
    set("write", mode);
    const input = { command: "sudo example" };
    await graphicalSudo(input, ctx, display, askpassAndStyles);
    if (mode === "light" || mode === "dark") {
      assert.ok(input.command.includes(`XENVIRONMENT=/usr/share/nabla/auth/askpass-${mode}.ad `));
    } else assert.doesNotMatch(input.command, /XENVIRONMENT/);
    assert.match(input.command, /SUDO_ASKPASS=\/usr\/lib\/ssh\/x11-ssh-askpass/);
    const unstyled = { command: "sudo example" };
    await graphicalSudo(unstyled, ctx, display, trusted);
    assert.doesNotMatch(unstyled.command, /XENVIRONMENT/);
  }
});

test("revoking permissions during the prompt prevents the operation", async t => {
  const set = fixture(t);
  const input = { command: "sudo example" };
  const ctx = { hasUI: true, ui: { confirm: async () => { set("read"); return true; } } };
  assert.ok((await graphicalSudo(input, ctx, display, trusted))?.block);
  assert.equal(input.command, "sudo example");
});
