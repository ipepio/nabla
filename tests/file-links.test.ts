import { describe, it } from "node:test";
import assert from "node:assert/strict";
import {
  extractFilePathCandidate,
  isOpenFileModifier,
} from "../src/components/chat/file-links.ts";

describe("extractFilePathCandidate", () => {
  it("recognizes workspace-relative files, nested paths and directories", () => {
    assert.equal(extractFilePathCandidate("out/poster.png"), "out/poster.png");
    assert.equal(extractFilePathCandidate("docs/brief.md"), "docs/brief.md");
    assert.equal(extractFilePathCandidate("nabla-lauch/src"), "nabla-lauch/src");
    assert.equal(extractFilePathCandidate("nabla-lauch/src/"), "nabla-lauch/src");
    assert.equal(extractFilePathCandidate("./src/App.vue"), "./src/App.vue");
    assert.equal(
      extractFilePathCandidate("/home/ipepio/Workspace/nabla/nabla/src/App.vue"),
      "/home/ipepio/Workspace/nabla/nabla/src/App.vue",
    );
  });

  it("recognizes bare filenames with known extensions and well-known basenames", () => {
    assert.equal(extractFilePathCandidate("README.md"), "README.md");
    assert.equal(extractFilePathCandidate("index.css"), "index.css");
    assert.equal(extractFilePathCandidate("brand.ts"), "brand.ts");
    assert.equal(extractFilePathCandidate("en.json"), "en.json");
    assert.equal(extractFilePathCandidate("Makefile"), "Makefile");
    assert.equal(extractFilePathCandidate(".env"), ".env");
  });

  it("strips line/column suffixes, GitHub anchors, quotes and file:// prefixes", () => {
    assert.equal(extractFilePathCandidate("src/App.vue:42"), "src/App.vue");
    assert.equal(extractFilePathCandidate("src/App.vue:42:5"), "src/App.vue");
    assert.equal(extractFilePathCandidate("src/lib.rs#L10-L25"), "src/lib.rs");
    assert.equal(extractFilePathCandidate('"docs/brief.md"'), "docs/brief.md");
    assert.equal(
      extractFilePathCandidate("file:///home/ipepio/notes.md#L12"),
      "/home/ipepio/notes.md",
    );
    assert.equal(
      extractFilePathCandidate("file://localhost/home/ipepio/my%20report.pdf"),
      "/home/ipepio/my report.pdf",
    );
    assert.equal(
      extractFilePathCandidate("file:///C:/Users/dev/notes.md"),
      "C:/Users/dev/notes.md",
    );
    assert.equal(
      extractFilePathCandidate("src/routes/[id]/page.tsx"),
      "src/routes/[id]/page.tsx",
    );
    assert.equal(
      extractFilePathCandidate("docs/file (1).png"),
      "docs/file (1).png",
    );
  });

  it("rejects commands, URLs, globs, flags, versions and non-path tokens", () => {
    assert.equal(extractFilePathCandidate("npm run render"), null);
    assert.equal(extractFilePathCandidate("72,064 s · 1920×1080 · 30 fps"), null);
    assert.equal(extractFilePathCandidate("https://example.com/foo.md"), null);
    assert.equal(extractFilePathCandidate("chat/*"), null);
    assert.equal(extractFilePathCandidate("tools/*"), null);
    assert.equal(extractFilePathCandidate("--no-default-features"), null);
    assert.equal(extractFilePathCandidate("v0.5.0"), null);
    assert.equal(extractFilePathCandidate("1920/1080"), null);
    assert.equal(extractFilePathCandidate("window.close"), null);
    assert.equal(extractFilePathCandidate("/"), null);
    assert.equal(extractFilePathCandidate("."), null);
    assert.equal(extractFilePathCandidate(".."), null);
  });
});

describe("isOpenFileModifier", () => {
  it("accepts Cmd or Ctrl without Alt", () => {
    assert.equal(isOpenFileModifier({ metaKey: true, ctrlKey: false, altKey: false }), true);
    assert.equal(isOpenFileModifier({ metaKey: false, ctrlKey: true, altKey: false }), true);
    assert.equal(isOpenFileModifier({ metaKey: false, ctrlKey: false, altKey: false }), false);
    assert.equal(isOpenFileModifier({ metaKey: true, ctrlKey: false, altKey: true }), false);
  });
});
