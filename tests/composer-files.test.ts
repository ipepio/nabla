// Behaviour of universal composer file attachments and turn composition.
import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { registerHooks } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import {
  COMPOSER_FILE_LIMIT,
  addComposerFile,
  filePromptBlock,
  filesPromptBlock,
  removeComposerFile,
  type ComposerFile,
  type FileCandidate,
} from "../src/components/chat/composer-files.ts";

const projectRoot = pathToFileURL(
  path.resolve(import.meta.dirname, "..") + path.sep,
).href;

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier.startsWith("@/")) {
      const mapped = new URL("src/" + specifier.slice(2), projectRoot);
      const target = existsSync(fileURLToPath(mapped))
        ? mapped.href
        : `${mapped.href}.ts`;
      return withJsonAttribute(nextResolve(target, context));
    }
    if (!path.extname(specifier) && specifier.startsWith(".")) {
      const candidate = new URL(specifier + ".ts", context.parentURL);
      if (existsSync(fileURLToPath(candidate))) {
        return withJsonAttribute(nextResolve(candidate.href, context));
      }
    }
    return withJsonAttribute(nextResolve(specifier, context));
  },
});

function withJsonAttribute(resolved: unknown) {
  if (typeof resolved !== "object" || resolved === null) return resolved;
  const entry = resolved as { url?: string };
  if (!entry.url?.endsWith(".json")) return resolved;
  return { ...entry, importAttributes: { type: "json" } };
}

const { composeTurnDisplay, composeTurnPrompt } = await import(
  "../src/components/chat/composer-turn.ts"
);
const {
  addFileAttachment,
  clearAttachments,
  filesFor,
  moveAttachments,
  removeFileAttachment,
} = await import("../src/lib/composer-attachments.ts");

function textCandidate(overrides: Partial<FileCandidate> = {}): FileCandidate {
  return {
    name: "metrics.csv",
    path: "/tmp/metrics.csv",
    mimeType: "text/csv",
    byteLength: 42,
    kind: "text",
    content: "day,users\nMon,12\n",
    truncated: false,
    note: null,
    ...overrides,
  };
}

function binaryCandidate(overrides: Partial<FileCandidate> = {}): FileCandidate {
  return {
    name: "archive.zip",
    path: "/tmp/archive.zip",
    mimeType: "application/zip",
    byteLength: 4096,
    kind: "binary",
    content: null,
    truncated: false,
    note: null,
    ...overrides,
  };
}

test("accepts text and binary files up to the per-turn limit and keeps existing list on overflow", () => {
  let list: ComposerFile[] = [];
  for (let i = 0; i < COMPOSER_FILE_LIMIT; i += 1) {
    const res = addComposerFile(list, textCandidate({ name: `f${i}.txt` }));
    assert.equal(res.rejection, null);
    list = res.files;
  }
  assert.equal(list.length, COMPOSER_FILE_LIMIT);

  const overflow = addComposerFile(list, binaryCandidate());
  assert.equal(overflow.rejection, "too-many");
  assert.equal(overflow.files.length, COMPOSER_FILE_LIMIT);

  const withoutFirst = removeComposerFile(list, list[0].id);
  assert.equal(withoutFirst.length, COMPOSER_FILE_LIMIT - 1);
});

test("caps oversized inline text and marks the file truncated", () => {
  const { files, rejection } = addComposerFile(
    [],
    textCandidate({ content: "abcdefghij" }),
    { count: 4, maxChars: 5 },
  );
  assert.equal(rejection, null);
  assert.equal(files[0].content, "abcde");
  assert.equal(files[0].truncated, true);

  const block = filePromptBlock(files[0]);
  assert.match(block, /--- File: metrics\.csv/);
  assert.match(block, /abcde/);
  assert.match(block, /truncated; full file is at \/tmp\/metrics\.csv/);
});

test("formats binary file references with path and tool instruction", () => {
  const { files } = addComposerFile([], binaryCandidate());
  const block = filesPromptBlock(files);
  assert.match(block, /--- Attached file: archive\.zip/);
  assert.match(block, /Path: \/tmp\/archive\.zip/);
  assert.match(block, /application\/zip/);
});

test("composes wire prompt and localized display label for general files without leaking file contents into display", () => {
  const { files } = addComposerFile([], textCandidate());
  const attachments = { imageCount: 0, pdfs: [], files, intents: [] };

  const wire = composeTurnPrompt("Summarize this", attachments);
  assert.match(wire, /^Summarize this/);
  assert.match(wire, /day,users/);

  const display = composeTurnDisplay("Summarize this", attachments);
  assert.match(display, /metrics\.csv/);
  assert.doesNotMatch(display, /day,users/);
});

test("pending general files stay isolated per draft key and move on first send", () => {
  const keyA = "nabla.draft.new.901";
  const keyB = "nabla.draft.902";
  clearAttachments(keyA);
  clearAttachments(keyB);

  const added = addFileAttachment(keyA, textCandidate());
  assert.equal(added.added, 1);
  assert.equal(filesFor(keyA).length, 1);
  assert.equal(filesFor(keyB).length, 0);

  moveAttachments(keyA, keyB);
  assert.equal(filesFor(keyA).length, 0);
  assert.equal(filesFor(keyB).length, 1);

  removeFileAttachment(keyB, filesFor(keyB)[0].id);
  assert.equal(filesFor(keyB).length, 0);
});
