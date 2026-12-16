#!/usr/bin/env node
// Reads the same release-notes file the in-app modal uses and renders Markdown
// for the GitHub release body. No second changelog to drift out of sync.
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

export function validateReleaseNotes(notes, expectedVersion) {
  if (!notes || typeof notes !== "object") throw new Error("release notes must be an object");
  if (typeof notes.version !== "string" || !/^\d+\.\d+\.\d+$/.test(notes.version)) {
    throw new Error("release notes need a semantic version");
  }
  if (expectedVersion && notes.version !== String(expectedVersion).replace(/^v/i, "")) {
    throw new Error(`release notes version ${notes.version} does not match ${expectedVersion}`);
  }
  for (const locale of ["en", "es"]) {
    if (!notes.title?.[locale] || !notes.summary?.[locale]) {
      throw new Error(`release notes missing ${locale} title or summary`);
    }
  }
  if (!Array.isArray(notes.sections) || notes.sections.length === 0) {
    throw new Error("release notes need at least one section");
  }
  for (const section of notes.sections) {
    if (!section.id || !section.title?.en || !section.title?.es) {
      throw new Error("release notes section missing id or title");
    }
    for (const locale of ["en", "es"]) {
      if (!Array.isArray(section.items?.[locale]) || section.items[locale].length === 0) {
        throw new Error(`release notes section ${section.id} missing ${locale} items`);
      }
    }
  }
  return notes;
}

export function releaseNotesMarkdown(notes, locale = "en") {
  validateReleaseNotes(notes);
  const lines = [
    `# ${notes.title[locale] ?? notes.title.en}`,
    "",
    notes.summary[locale] ?? notes.summary.en,
    "",
  ];
  for (const section of notes.sections) {
    lines.push(`## ${section.title[locale] ?? section.title.en}`, "");
    for (const item of section.items[locale] ?? section.items.en) lines.push(`- ${item}`);
    lines.push("");
  }
  lines.push(
    locale === "es" ? "## Instaladores" : "## Installers",
    "",
    locale === "es"
      ? "Los paquetes incluyen Node 22 y Pi. El flujo de publicación genera instaladores para Windows (.exe) y Linux x86_64 (.deb, .AppImage y Arch .pkg.tar.zst). En Arch, la instalación manual utiliza `sudo pacman -U` con el paquete verificado. El DMG para macOS Apple silicon se genera por separado y solo está disponible si aparece entre los archivos adjuntos."
      : "Standalone packages include Node 22 and Pi. The release workflow builds Windows (.exe) and Linux x86_64 (.deb, .AppImage and Arch .pkg.tar.zst) installers. Manual Arch installs use `sudo pacman -U` on the verified package. The macOS Apple silicon DMG is built separately and is only available if listed in the assets.",
    "",
  );
  return lines.join("\n");
}

function parseArgs(argv) {
  let version = "";
  let output = "";
  let locale = "en";
  for (let i = 0; i < argv.length; i += 1) {
    const key = argv[i];
    if (key === "--version" || key === "--out" || key === "--locale") {
      const value = argv[i + 1];
      if (!value) throw new Error(`missing value for ${key}`);
      if (key === "--version") version = value;
      if (key === "--out") output = value;
      if (key === "--locale") locale = value;
      i += 1;
      continue;
    }
    throw new Error(`unknown argument: ${key}`);
  }
  if (!version || !output) throw new Error("usage: release-notes.mjs --version <version> --out <file>");
  if (locale !== "en" && locale !== "es") throw new Error(`unsupported locale: ${locale}`);
  const source = resolve(import.meta.dirname, "..", "src", "locales", "release-notes", `${version.replace(/^v/i, "")}.json`);
  const notes = JSON.parse(readFileSync(source, "utf8"));
  validateReleaseNotes(notes, version);
  writeFileSync(resolve(output), releaseNotesMarkdown(notes, locale), "utf8");
}

const invokedPath = process.argv[1] ? pathToFileURL(resolve(process.argv[1])).href : "";
if (import.meta.url === invokedPath) {
  try {
    parseArgs(process.argv.slice(2));
  } catch (err) {
    console.error("[release-notes] fatal:", err instanceof Error ? err.message : String(err));
    process.exit(1);
  }
}
