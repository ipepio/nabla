import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  MAX_TOOL_INPUT_CHARS,
  MAX_TOOL_OUTPUT_CHARS,
  extractToolInputSummary,
  extractToolOutputText,
  isShellTool,
  mergeToolName,
} from "../src/lib/tool-details.ts";

describe("mergeToolName", () => {
  it("preserves the original tool name when updates omit title or send generic 'tool'", () => {
    assert.equal(mergeToolName("bash", ""), "bash");
    assert.equal(mergeToolName("Run cargo test", "tool"), "Run cargo test");
    assert.equal(mergeToolName("read", "TOOL"), "read");
  });

  it("upgrades an empty or generic name when a real name arrives", () => {
    assert.equal(mergeToolName("", "bash"), "bash");
    assert.equal(mergeToolName("tool", "Run tests"), "Run tests");
    assert.equal(mergeToolName("", ""), "tool");
  });
});

describe("isShellTool", () => {
  it("recognizes Pi and ACP shell tools by name or command argument", () => {
    assert.equal(isShellTool("bash"), true);
    assert.equal(isShellTool("powershell"), true);
    assert.equal(isShellTool("execute"), true);
    assert.equal(isShellTool("run_command"), true);
    assert.equal(isShellTool("Run cargo test"), true);
    assert.equal(isShellTool("custom", { command: "ls -la" }), true);
    assert.equal(isShellTool("custom", { CommandLine: "git status" }), true);
  });

  it("returns false for non-shell tools", () => {
    assert.equal(isShellTool("read", { path: "README.md" }), false);
    assert.equal(isShellTool("navigate", { url: "https://example.com" }), false);
    assert.equal(isShellTool("grep", { pattern: "foo" }), false);
  });
});

describe("extractToolInputSummary", () => {
  it("extracts commands, paths, and falls back to compact JSON", () => {
    assert.equal(
      extractToolInputSummary("bash", { command: "cargo test --offline" }),
      "cargo test --offline",
    );
    assert.equal(
      extractToolInputSummary("read", { path: "src/main.ts" }),
      "src/main.ts",
    );
    assert.equal(
      extractToolInputSummary("navigate", { url: "https://example.com" }),
      "https://example.com",
    );
    assert.equal(
      extractToolInputSummary("mcp__nabla_browser__eval", {
        expression: "document.title",
      }),
      "document.title",
    );
    assert.equal(
      extractToolInputSummary("custom", { count: 3, flag: true }),
      '{"count":3,"flag":true}',
    );
    assert.equal(extractToolInputSummary("empty", {}), null);
  });

  it("head-truncates very long command inputs", () => {
    const huge = "echo " + "a".repeat(MAX_TOOL_INPUT_CHARS + 100);
    const out = extractToolInputSummary("bash", { command: huge });
    assert.ok(out !== null);
    assert.equal(out.length, MAX_TOOL_INPUT_CHARS);
    assert.ok(out.endsWith("…"));
  });
});

describe("extractToolOutputText", () => {
  it("extracts Pi content blocks, ACP stdout/stderr, and plain strings", () => {
    assert.equal(
      extractToolOutputText({
        content: [
          { type: "text", text: "line 1" },
          { type: "text", text: "line 2" },
        ],
      }),
      "line 1\nline 2",
    );

    assert.equal(
      extractToolOutputText({ stdout: "ok", stderr: "warn" }),
      "ok\nwarn",
    );

    assert.equal(
      extractToolOutputText({
        content: [{ content: { type: "text", text: "nested acp text" } }],
      }),
      "nested acp text",
    );

    assert.equal(extractToolOutputText("plain output\n"), "plain output");
    assert.equal(extractToolOutputText({}), null);
    assert.equal(extractToolOutputText(null), null);
  });

  it("tail-caps huge output while keeping the latest lines", () => {
    const huge = "x".repeat(MAX_TOOL_OUTPUT_CHARS + 500) + "FINAL_LINE";
    const out = extractToolOutputText(huge);
    assert.ok(out !== null);
    assert.equal(out.length, MAX_TOOL_OUTPUT_CHARS);
    assert.ok(out.startsWith("…\n"));
    assert.ok(out.endsWith("FINAL_LINE"));
  });
});
