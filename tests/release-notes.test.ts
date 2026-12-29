// The release body and the in-app modal must use the same bundled changelog.
import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { spawnSync } from "node:child_process";
import {
  releaseNotesMarkdown,
  validateReleaseNotes,
} from "../scripts/release-notes.mjs";

const { version } = JSON.parse(readFileSync("package.json", "utf8"));
const notes = JSON.parse(
  readFileSync(`src/locales/release-notes/${version}.json`, "utf8"),
);

test("renders the same release notes in English and Spanish", () => {
  const en = releaseNotesMarkdown(notes, "en");
  const es = releaseNotesMarkdown(notes, "es");
  assert.ok(en.startsWith(`# Nabla ${version}\n`));
  for (const section of notes.sections) {
    assert.ok(es.includes(`## ${section.title.es}\n`));
    assert.ok(en.includes(`## ${section.title.en}\n`));
  }
  assert.match(en, /iPhone.*\.ipa/i);
  assert.match(es, /volver a firmar/i);
  assert.match(es, /sudo pacman -U/);
  assert.match(en, /sha256|SHA-256/);
  assert.ok(en.includes(notes.sections[0].items.en[0]));
  assert.ok(es.includes(notes.sections[0].items.es[0]));
  assert.ok(en.includes("macOS Apple silicon"));
});

test("rejects a release body whose version or translations do not match", () => {
  assert.throws(() => validateReleaseNotes(notes, "0.4.16"));
  assert.throws(() => validateReleaseNotes({ ...notes, sections: [] }));
  assert.throws(() => validateReleaseNotes({
    ...notes,
    sections: [{ ...notes.sections[0], items: { en: ["only english"], es: [] } }],
  }));
});

test("the CLI writes a validated Markdown release body", () => {
  const dir = mkdtempSync(join(tmpdir(), "nabla-notes-"));
  try {
    const out = join(dir, "notes.md");
    const result = spawnSync(process.execPath, [
      "scripts/release-notes.mjs", "--version", version, "--out", out,
    ], { encoding: "utf8" });
    assert.equal(result.status, 0, result.stderr);
    const body = readFileSync(out, "utf8");
    assert.ok(body.startsWith(`# Nabla ${version}\n`));
    assert.equal(body, releaseNotesMarkdown(notes, 'en'));
    assert.ok(body.includes(`## ${notes.sections[0].title.en}`));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
