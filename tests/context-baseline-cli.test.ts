import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

function run(...args: string[]) {
  const result = spawnSync(process.execPath, ["scripts/context-baseline.ts", ...args], { encoding: "utf8" });
  assert.doesNotMatch(result.stdout + result.stderr, /PRIVATE/);
  return result;
}

test("CLI reads only top-level files, redacts output and compares two saved snapshots", t => {
  const root = mkdtempSync(join(tmpdir(), "PRIVATE-"));
  t.after(() => rmSync(root, { force: true, recursive: true }));
  const file = join(root, "PRIVATE.jsonl");
  const fixture = [
    { type: "session", id: "PRIVATE", cwd: "/PRIVATE" },
    { type: "message", message: { role: "user", content: "PRIVATE" } },
    { type: "message", message: { role: "assistant", provider: "PRIVATE", model: "PRIVATE",
      content: [{ type: "toolCall", name: "PRIVATE", arguments: { command: "PRIVATE" } }] } },
    { type: "message", message: { role: "toolResult", toolName: "PRIVATE", content: "PRIVATE" } },
    { type: "compaction", id: "PRIVATE", summary: "PRIVATE", reason: "PRIVATE" },
  ].map(e => JSON.stringify(e)).join("\n") + '\n{"PRIVATE":';
  writeFileSync(file, fixture);
  mkdirSync(join(root, "subagents"));
  writeFileSync(join(root, "subagents", "child.jsonl"), fixture);
  const a = run(file, "--json");
  assert.equal(a.status, 0);
  assert.equal(JSON.parse(a.stdout).coverage.malformed, 1);
  assert.equal(run(root, "--json").stdout, a.stdout);
  assert.match(run(root).stdout, /compactions: 1/);
  const before = join(root, "before.json"), after = join(root, "after.json");
  writeFileSync(before, a.stdout);
  writeFileSync(join(root, "other.jsonl"), fixture);
  writeFileSync(after, run(root, "--json").stdout);
  const diff = run("compare", before, after, "--json");
  assert.equal(diff.status, 0);
  assert.match(run("compare", before, after).stdout, /compactions .*1 → 2; Δ 1 \(100%\)/);
  assert.equal(readFileSync(file, "utf8"), fixture);
  assert.equal(run("compare", before, file).status, 1);
  assert.equal(run(join(root, "missing.jsonl")).status, 1);
});
