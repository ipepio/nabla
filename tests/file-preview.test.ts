// Pure unit tests for the Files drawer preview helpers.
import { test } from "node:test";
import assert from "node:assert/strict";

import {
  detectTextSubMode,
  extensionOf,
  fileCategoryOf,
  formatJsonPreview,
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
