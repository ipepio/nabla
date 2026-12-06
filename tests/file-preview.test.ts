// Pure unit tests for the Files drawer preview helpers.
import { test } from "node:test";
import assert from "node:assert/strict";

import type { FsPreview, FsPreviewKind } from "../src/contracts/types.ts";
import {
  copyActionFor,
  detectTextSubMode,
  extensionOf,
  fileCategoryOf,
  formatJsonPreview,
  formatPreviewCopyText,
  isImageCopyAction,
  languageLabelOf,
  parseArchiveSummary,
  parseDatabaseSummary,
  parseDelimitedTable,
  tokenizeCodeLine,
} from "../src/components/tools/file-preview.ts";

test("classifies extensions into categories, language labels and text sub-modes", () => {
  assert.equal(extensionOf("src/App.vue"), "vue");
  assert.equal(extensionOf(".gitignore"), "");
  assert.equal(fileCategoryOf("photo.avif"), "image");
  assert.equal(fileCategoryOf("report.docx"), "document");
  assert.equal(fileCategoryOf("data.sqlite"), "database");
  assert.equal(fileCategoryOf("backup.tar.gz"), "archive");
  assert.equal(fileCategoryOf("song.flac"), "audio");
  assert.equal(fileCategoryOf("clip.mp4"), "video");
  assert.equal(fileCategoryOf("Dockerfile"), "code");

  assert.equal(languageLabelOf("README.md"), "Markdown");
  assert.equal(languageLabelOf("src/main.rs"), "Rust");
  assert.equal(languageLabelOf("Makefile"), "Makefile");

  assert.equal(detectTextSubMode("docs/guide.md", "text"), "markdown");
  assert.equal(detectTextSubMode("sales.csv", "text"), "csv");
  assert.equal(detectTextSubMode("table.tsv", "text"), "tsv");
  assert.equal(detectTextSubMode("package.json", "text"), "json");
  assert.equal(detectTextSubMode("events.jsonl", "text"), "jsonl");
  assert.equal(detectTextSubMode("index.html", "text"), "html");
  assert.equal(detectTextSubMode("src/app.ts", "text"), "code");
  assert.equal(detectTextSubMode("notes.txt", "text"), "plain");
});

test("parses CSV and TSV with quoted commas, escaped quotes and row limits", () => {
  const csv = 'name,note,score\n"Ada, Lovelace","Said ""hello""",100\nBob,Simple,95\nCara,Third,88\n';
  const parsed = parseDelimitedTable(csv, ",", 2);
  assert.deepEqual(parsed.headers, ["name", "note", "score"]);
  assert.equal(parsed.rows.length, 2);
  assert.equal(parsed.totalRows, 3);
  assert.equal(parsed.truncated, true);
  assert.deepEqual(parsed.rows[0], ["Ada, Lovelace", 'Said "hello"', "100"]);

  const tsv = "k\tv\na\t1\n";
  const parsedTsv = parseDelimitedTable(tsv, "\t");
  assert.deepEqual(parsedTsv.headers, ["k", "v"]);
  assert.deepEqual(parsedTsv.rows, [["a", "1"]]);
});

test("formats valid JSON and JSONL while preserving invalid payloads", () => {
  const ok = formatJsonPreview('{"a":1,"b":[true]}');
  assert.equal(ok.valid, true);
  assert.equal(ok.formatted, '{\n  "a": 1,\n  "b": [\n    true\n  ]\n}');

  const bad = formatJsonPreview("{not valid");
  assert.equal(bad.valid, false);
  assert.equal(bad.formatted, "{not valid");

  const jsonl = formatJsonPreview('{"id":1}\n{"id":2}\n', true);
  assert.equal(jsonl.valid, true);
  assert.match(jsonl.formatted, /"id": 1/);
  assert.match(jsonl.formatted, /"id": 2/);
});

test("decodes archive and database JSON summaries safely", () => {
  const archive = parseArchiveSummary(
    JSON.stringify({
      entries: [
        { name: "dir/", sizeBytes: 0, isDir: true },
        { name: "dir/hello.txt", sizeBytes: 12, isDir: false },
      ],
    }),
  );
  assert.equal(archive.length, 2);
  assert.equal(archive[0].isDir, true);
  assert.equal(archive[1].sizeBytes, 12);
  assert.deepEqual(parseArchiveSummary("not-json"), []);

  const db = parseDatabaseSummary(
    JSON.stringify({
      tables: [
        {
          name: "users",
          kind: "table",
          rowCount: 42,
          columns: [{ name: "id", type: "INTEGER", pk: true }],
        },
      ],
    }),
  );
  assert.equal(db.length, 1);
  assert.equal(db[0].rowCount, 42);
  assert.equal(db[0].columns[0].pk, true);
});

test("tokenizes code lines into semantic spans without losing characters", () => {
  const tsLine = 'const answer = 42; // meaning of "life"';
  const tokens = tokenizeCodeLine(tsLine, "ts");
  assert.equal(tokens.map((t) => t.text).join(""), tsLine);
  assert.equal(tokens[0].kind, "keyword");
  assert.equal(tokens[0].text, "const");
  assert.ok(tokens.some((t) => t.kind === "number" && t.text === "42"));
  assert.ok(tokens.some((t) => t.kind === "comment"));

  const jsonLine = '  "name": "nabla"';
  const jsonTokens = tokenizeCodeLine(jsonLine, "json");
  assert.equal(jsonTokens.map((t) => t.text).join(""), jsonLine);
  assert.ok(jsonTokens.some((t) => t.kind === "property" && t.text === '"name"'));
  assert.ok(jsonTokens.some((t) => t.kind === "string" && t.text === '"nabla"'));
});

// ── clipboard policy (S5 of chat-artifact-previews.md) ──────────────────────

function previewOf(
  kind: FsPreviewKind,
  mime: string | null = null,
  content: string | null = null,
): FsPreview {
  return { kind, sizeBytes: 1, mime, content, truncated: false };
}

test("copyActionFor is null without a preview and for kinds with nothing to copy", () => {
  assert.equal(copyActionFor(null, "rendered", false), null);
  assert.equal(copyActionFor(previewOf("audio", "audio/mpeg"), "rendered", true), null);
  assert.equal(copyActionFor(previewOf("video", "video/mp4"), "rendered", true), null);
  assert.equal(copyActionFor(previewOf("too_large", "image/png"), "rendered", false), null);
});

test("copyActionFor copies the text of text, document and binary previews", () => {
  assert.equal(copyActionFor(previewOf("text", "text/plain", "hello"), "raw", false), "text");
  assert.equal(copyActionFor(previewOf("document", null, "extracted"), "rendered", false), "text");
  assert.equal(copyActionFor(previewOf("binary", null, "00 01 02"), "raw", false), "text");
  // An empty body has nothing to copy: the control must hide, not copy "".
  assert.equal(copyActionFor(previewOf("text", "text/plain", ""), "raw", false), null);
  assert.equal(copyActionFor(previewOf("text", "text/plain", null), "raw", false), null);
});

test("copyActionFor copies a PDF only when Rust extracted its text", () => {
  assert.equal(copyActionFor(previewOf("pdf", "application/pdf", "page 1"), "rendered", true), "text");
  assert.equal(copyActionFor(previewOf("pdf", "application/pdf", null), "rendered", true), null);
  assert.equal(copyActionFor(previewOf("pdf", "application/pdf", ""), "rendered", true), null);
});

test("copyActionFor sends every raster image through the native route", () => {
  for (const mime of ["image/png", "image/jpeg", "image/gif", "image/webp", "image/bmp"]) {
    assert.equal(copyActionFor(previewOf("image", mime), "rendered", true), "image-rust");
    // Even in raw view: the bytes Rust validated are still the best answer.
    assert.equal(copyActionFor(previewOf("image", mime), "raw", true), "image-rust");
    // No blob URL is needed, because Rust reads the file itself.
    assert.equal(copyActionFor(previewOf("image", mime), "rendered", false), "image-rust");
  }
});

test("copyActionFor routes SVG by the view it is showing", () => {
  const svg = previewOf("image", "image/svg+xml", "<svg/>");
  // Raw shows the source, so that is what gets copied.
  assert.equal(copyActionFor(svg, "raw", true), "text");
  // Rendered can be rasterized by the webview, and ONLY by the webview: Rust
  // refuses SVG on the native path.
  assert.equal(copyActionFor(svg, "rendered", true), "image-fallback");
  assert.notEqual(copyActionFor(svg, "rendered", true), "image-rust");
  // Rendered without a blob URL falls back to the source text.
  assert.equal(copyActionFor(svg, "rendered", false), "text");
  // No source and no blob: nothing at all.
  const bare = previewOf("image", "image/svg+xml", null);
  assert.equal(copyActionFor(bare, "rendered", false), null);
  assert.equal(copyActionFor(bare, "raw", false), null);
});

test("copyActionFor treats archive and database summaries as text", () => {
  assert.equal(copyActionFor(previewOf("archive", null, "{\"entries\":[]}"), "rendered", false), "text");
  assert.equal(copyActionFor(previewOf("database", null, "{\"tables\":[]}"), "rendered", false), "text");
  assert.equal(copyActionFor(previewOf("archive", null, null), "rendered", false), null);
});

test("isImageCopyAction tells the two image routes from text", () => {
  assert.equal(isImageCopyAction("image-rust"), true);
  assert.equal(isImageCopyAction("image-fallback"), true);
  assert.equal(isImageCopyAction("text"), false);
  assert.equal(isImageCopyAction(null), false);
});

test("formatPreviewCopyText copies what the view shows", () => {
  const text = previewOf("text", "text/plain", "raw body");
  assert.equal(formatPreviewCopyText(text, "pretty body", [], []), "pretty body");
  assert.equal(formatPreviewCopyText(text, "", [], []), null);
  assert.equal(formatPreviewCopyText(null, "anything", [], []), null);

  const document = previewOf("document", null, "extracted text");
  assert.equal(formatPreviewCopyText(document, "", [], []), "extracted text");

  // The raw previews have no text body: audio/video/too_large never copy.
  assert.equal(formatPreviewCopyText(previewOf("audio", "audio/mpeg", null), "", [], []), null);
  assert.equal(formatPreviewCopyText(previewOf("video", "video/mp4", null), "", [], []), null);
  assert.equal(formatPreviewCopyText(previewOf("too_large", "image/png", null), "", [], []), null);
});

test("formatPreviewCopyText renders archives as a readable list", () => {
  const preview = previewOf("archive", null, '{"entries":[]}');
  const entries = parseArchiveSummary(
    JSON.stringify({
      entries: [
        { name: "plots", sizeBytes: 0, isDir: true },
        { name: "plots/a.png", sizeBytes: 2048, isDir: false },
      ],
    }),
  );
  assert.equal(
    formatPreviewCopyText(preview, "", entries, []),
    "plots/\nplots/a.png (2048 bytes)",
  );
  // Nothing parseable falls back to the payload Rust sent.
  assert.equal(formatPreviewCopyText(preview, "", [], []), '{"entries":[]}');
});

test("formatPreviewCopyText renders databases as tables and columns", () => {
  const preview = previewOf("database", null, '{"tables":[]}');
  const tables = parseDatabaseSummary(
    JSON.stringify({
      tables: [
        {
          name: "items",
          kind: "table",
          rowCount: 2,
          columns: [
            { name: "id", type: "INTEGER", pk: true },
            { name: "label", type: "TEXT", pk: false },
          ],
        },
      ],
    }),
  );
  assert.equal(
    formatPreviewCopyText(preview, "", [], tables),
    "items (table, 2 rows)\n  id: INTEGER (pk)\n  label: TEXT",
  );
  assert.equal(formatPreviewCopyText(preview, "", [], []), '{"tables":[]}');
});
