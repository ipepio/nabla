// Unit tests for fenced code block metadata and unified diff classification.
import { test } from "node:test";
import assert from "node:assert/strict";

import {
  classifyDiffLine,
  isDiffBlock,
  parseFenceInfo,
  renderCodeRows,
  resolveCodeMeta,
} from "../src/components/chat/code-block.ts";
import { segmentsOf } from "../src/components/chat/code-segments.ts";

test("parseFenceInfo extracts optional file paths without disturbing bare languages", () => {
  assert.deepEqual(parseFenceInfo(""), { language: "", filename: null });
  assert.deepEqual(parseFenceInfo("ts"), { language: "ts", filename: null });
  assert.deepEqual(parseFenceInfo("ts src/middleware/rate-limit.ts"), {
    language: "ts",
    filename: "src/middleware/rate-limit.ts",
  });
  assert.deepEqual(parseFenceInfo('rust title="src/main.rs"'), {
    language: "rust",
    filename: "src/main.rs",
  });
  assert.deepEqual(parseFenceInfo("diff file=README.md"), {
    language: "diff",
    filename: "README.md",
  });
});

test("code rows only reuse identical lines with the same language and diff treatment", () => {
  const first = renderCodeRows(["const x = 1", "+ a"], "ts", false);
  const extended = renderCodeRows(["const x = 1", "+ abc", "+ def"], "ts", false, first);
  assert.equal(extended[0], first[0]);
  assert.notEqual(extended[1], first[1]);
  const diff = renderCodeRows(["const x = 1", "+ abc", "+ def"], "ts", true, extended);
  assert.equal(diff[0], first[0]);
  assert.notEqual(diff[1], extended[1]);
  assert.equal(diff[1].diffKind, "add");
  assert.deepEqual(diff[1].tokens, []);
  const rewritten = renderCodeRows(["const x = 1"], "py", false, diff);
  assert.notEqual(rewritten[0], first[0]);
  assert.deepEqual(rewritten, renderCodeRows(["const x = 1"], "py", false));
});

test("resolveCodeMeta maps language aliases and falls back to filename extension", () => {
  assert.deepEqual(resolveCodeMeta("typescript"), {
    ext: "ts",
    badge: "TS",
    isShell: false,
  });
  assert.deepEqual(resolveCodeMeta("bash"), {
    ext: "bash",
    badge: "BASH",
    isShell: true,
  });
  assert.deepEqual(resolveCodeMeta("", "src/server.rs"), {
    ext: "rs",
    badge: "RUST",
    isShell: false,
  });
});

test("isDiffBlock and classifyDiffLine recognise diff fences and avoid false positives", () => {
  const diffLines = [
    "@@ -1,3 +1,4 @@",
    " const a = 1;",
    "+const b = 2;",
    "-const old = 0;",
  ];
  assert.equal(isDiffBlock("diff", ["+ added"]), true);
  assert.equal(isDiffBlock("ts", diffLines), true);
  assert.equal(isDiffBlock("ts", ["const a = 1;", "count++;"]), false);

  assert.equal(classifyDiffLine("+++ b/src/app.ts", true), "meta");
  assert.equal(classifyDiffLine("--- a/src/app.ts", true), "meta");
  assert.equal(classifyDiffLine("@@ -1,2 +1,3 @@", true), "hunk");
  assert.equal(classifyDiffLine("+ export const x = 1;", true), "add");
  assert.equal(classifyDiffLine("- export const x = 0;", true), "remove");
  assert.equal(classifyDiffLine("  return x;", true), "context");
  assert.equal(classifyDiffLine("+ export const x = 1;", false), "context");
});

test("segmentsOf preserves code segment shape when bare and attaches filename when present", () => {
  const bare = segmentsOf("```ts\nconst x = 1;\n```");
  assert.deepEqual(bare, [
    { type: "code", language: "ts", source: "const x = 1;", closed: true },
  ]);

  const withFile = segmentsOf(
    "```ts src/middleware/rate-limit.ts\nexport const n = 1;\n```",
  );
  assert.deepEqual(withFile, [
    {
      type: "code",
      language: "ts",
      filename: "src/middleware/rate-limit.ts",
      source: "export const n = 1;",
      closed: true,
    },
  ]);
});
