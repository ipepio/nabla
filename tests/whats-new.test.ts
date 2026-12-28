// What's New is bundled with the webview and recorded only as the last seen
// version in localStorage. These cases pin the version gate and the notes shape
// without requiring a real Tauri webview.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.resolve(import.meta.dirname, "..");
registerHooks({
  resolve(specifier, context, nextResolve) {
    const resolved = nextResolve(specifier, context);
    if (resolved.url.endsWith(".json")) {
      return { ...resolved, importAttributes: { type: "json" } };
    }
    return resolved;
  },
});

const {
  isNewerVersion,
  markVersionSeen,
  normalizeVersion,
  releaseNotesFor,
  seenVersion,
  shouldShowWhatsNew,
  whatsNewToShow,
} = await import("../src/lib/whats-new.ts");

function withStorage(storage: Record<string, string> | null) {
  const previous = globalThis.window;
  if (storage === null) {
    Object.defineProperty(globalThis, "window", {
      configurable: true,
      value: undefined,
    });
  } else {
    Object.defineProperty(globalThis, "window", {
      configurable: true,
      value: {
        localStorage: {
          getItem: (key: string) => storage[key] ?? null,
          setItem: (key: string, value: string) => {
            storage[key] = value;
          },
        },
      },
    });
  }
  return () => {
    if (previous === undefined) delete (globalThis as { window?: unknown }).window;
    else Object.defineProperty(globalThis, "window", { configurable: true, value: previous });
  };
}

test("version comparisons normalize tags and semver suffixes", () => {
  assert.equal(normalizeVersion(" v0.4.15 "), "0.4.15");
  assert.equal(isNewerVersion("0.4.15", "0.4.14"), true);
  assert.equal(isNewerVersion("0.4.15", "0.4.15"), false);
  assert.equal(isNewerVersion("0.4.15", "0.4.16"), false);
  assert.equal(isNewerVersion("v0.4.15", "0.4.14"), true);
  assert.equal(isNewerVersion("0.5.0", "0.4.99"), true);
  assert.equal(shouldShowWhatsNew("0.4.15", null), true);
  assert.equal(shouldShowWhatsNew("0.4.15", "0.4.14"), true);
  assert.equal(shouldShowWhatsNew("0.4.15", "0.4.15"), false);
  assert.equal(shouldShowWhatsNew("0.4.15", "0.4.16"), false);
});

test("a release shows once per version and missing storage never crashes", () => {
  const storage: Record<string, string> = {};
  const restore = withStorage(storage);
  try {
    assert.equal(seenVersion(), null);
    assert.equal(whatsNewToShow("0.4.15")?.version, "0.4.15");
    markVersionSeen("v0.4.15");
    assert.equal(seenVersion(), "0.4.15");
    assert.equal(whatsNewToShow("0.4.15"), null);
    assert.equal(whatsNewToShow("0.4.16"), null);
  } finally {
    restore();
  }
  const restoreUnavailable = withStorage(null);
  try {
    assert.equal(seenVersion(), null);
    assert.doesNotThrow(() => markVersionSeen("0.4.15"));
    assert.equal(whatsNewToShow("0.4.15")?.version, "0.4.15");
  } finally {
    restoreUnavailable();
  }
});

test("the release version agrees across npm, Tauri, Cargo, AppStream and the bundled catalogue", () => {
  const read = (file: string) => readFileSync(path.join(root, file), "utf8");
  const { version } = JSON.parse(read("package.json"));
  assert.equal(JSON.parse(read("src-tauri/tauri.conf.json")).version, version);
  const mobile = JSON.parse(read("mobile/src-tauri/tauri.conf.json"));
  assert.equal(mobile.version, version);
  assert.equal(mobile.identifier, 'com.ipepio.nabla.mobile');
  assert.ok(Number(mobile.bundle.iOS.bundleVersion) > 4);
  for (const manifest of ['mobile/src-tauri/Cargo.toml', 'Cargo.lock']) {
    assert.equal(read(manifest).match(/name = "nabla-mobile"\nversion = "([^"]+)"/)?.[1], version);
  }
  for (const manifest of ["src-tauri/Cargo.toml", "Cargo.lock"]) {
    assert.equal(read(manifest).match(/name = "nabla"\nversion = "([^"]+)"/)?.[1], version);
  }
  assert.equal(read("src-tauri/linux/com.ipepio.nabla.metainfo.xml").match(/<release version="([^"]+)"/)?.[1], version);
  const notes = whatsNewToShow(version, "0.4.15");
  assert.equal(notes?.version, version);
  assert.equal(whatsNewToShow(version, version), null);
  for (const section of notes!.sections) {
    assert.ok(section.items.en.length && section.items.en.length === section.items.es.length);
  }
});

test("the bundled 0.4.15 changelog is complete, localized and has no network copy", () => {
  const notes = releaseNotesFor("0.4.15");
  assert.ok(notes);
  assert.deepEqual(notes?.title, { en: "Nabla 0.4.15", es: "Nabla 0.4.15" });
  assert.ok(notes?.summary.en.length && notes?.summary.es.length);
  assert.ok((notes?.sections.length ?? 0) >= 4);
  for (const section of notes!.sections) {
    assert.ok(section.title.en.length && section.title.es.length);
    assert.ok(section.items.en.length > 0 && section.items.es.length === section.items.en.length);
  }
  assert.equal(releaseNotesFor("0.0.0"), null);
});
