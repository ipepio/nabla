// Slice 1 of `chat-artifact-previews.md`: a click on a local artifact in the chat
// opens it in the drawer's Files pane (`openFileInDrawer`), and closing that
// preview hands the context back to the model (`setFilePreviewPath(..., null)`).
//
// Same harness as `drawer-startup.test.ts`: the dock imports `.vue` components and
// the app's `@/` alias, neither of which plain Node resolves, and both are
// presentation-only here — the tab model never mounts a pane in these tests.
import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { registerHooks } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import type { WorkspaceInfo } from "../src/contracts/types.ts";

const projectRoot = pathToFileURL(
  path.resolve(import.meta.dirname, "..") + path.sep,
).href;

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier.startsWith("@/")) {
      return nextResolve(projectRoot + specifier.slice(2), context);
    }
    if (specifier.endsWith(".vue")) {
      return {
        url: new URL(specifier, context.parentURL).href,
        shortCircuit: true,
      };
    }
    // The app resolves extensionless relative imports (a bundler rule); Node does
    // not, so a `.ts` sibling is the same module the bundler would pick.
    if (!path.extname(specifier) && specifier.startsWith(".")) {
      const candidate = new URL(specifier + ".ts", context.parentURL);
      if (existsSync(fileURLToPath(candidate))) {
        return nextResolve(candidate.href, context);
      }
    }
    return nextResolve(specifier, context);
  },
  load(url, context, nextLoad) {
    if (url.endsWith(".vue")) {
      return {
        format: "module",
        source: "export default { name: 'ToolStub', render: () => null };",
        shortCircuit: true,
      };
    }
    return nextLoad(url, context);
  },
});

const dock = await import("../src/components/tools/dock.ts");

function workspace(folder: string): WorkspaceInfo {
  return { path: folder } as WorkspaceInfo;
}

const TOOLS = ["files", "changes"];

/** The `files` panes of one tab, whose context is what this suite asserts on. */
function filesPanes(
  tabId: string,
): { id: string; rootPath: string; previewPath?: string | null }[] {
  const tab = dock.tabById(tabId);
  if (tab === undefined) return [];
  return dock
    .tabPanes(tab)
    .filter((instance) => instance.toolId === "files")
    .map((instance) => ({
      id: instance.id,
      rootPath: instance.context.rootPath,
      previewPath: instance.context.previewPath,
    }));
}

test("opens a new Files tab pointed at the artifact when none exists", () => {
  const folder = workspace("/chat/previews/new-tab");
  dock.applyDock(folder, TOOLS);

  const tabId = dock.openFileInDrawer(
    folder.path,
    "plots/chart.png",
    folder,
    TOOLS,
  );

  assert.notEqual(tabId, null);
  assert.equal(dock.activeTabId.value, tabId);
  const panes = filesPanes(tabId as string);
  assert.equal(panes.length, 1);
  assert.equal(panes[0].rootPath, folder.path);
  assert.equal(panes[0].previewPath, "plots/chart.png");
});

test("reuses an existing Files pane on the same root and changes its preview", () => {
  const folder = workspace("/chat/previews/reuse");
  dock.applyDock(folder, TOOLS);

  const first = dock.openFileInDrawer(
    folder.path,
    "plots/chart.png",
    folder,
    TOOLS,
  );
  const second = dock.openFileInDrawer(
    folder.path,
    "reports/summary.pdf",
    folder,
    TOOLS,
  );

  assert.equal(first, second, "the same pane keeps the job");
  assert.equal(dock.tabs.value.length, 1);
  const panes = filesPanes(first as string);
  assert.equal(panes.length, 1);
  assert.equal(panes[0].previewPath, "reports/summary.pdf");
});

test("re-focuses an already open preview instead of duplicating it", () => {
  const folder = workspace("/chat/previews/focus");
  dock.applyDock(folder, TOOLS);

  const filesTab = dock.openFileInDrawer(
    folder.path,
    "plots/chart.png",
    folder,
    TOOLS,
  );
  dock.addTab();
  assert.notEqual(dock.activeTabId.value, filesTab);

  const again = dock.openFileInDrawer(
    folder.path,
    "plots/chart.png",
    folder,
    TOOLS,
  );

  assert.equal(again, filesTab);
  assert.equal(dock.activeTabId.value, filesTab);
  assert.equal(dock.tabs.value.length, 2, "no third tab was created");
  const panes = filesPanes(filesTab as string);
  assert.equal(panes.length, 1, "no second pane was created");
  assert.equal(panes[0].previewPath, "plots/chart.png");
});

test("is a no-op when the files tool is disabled", () => {
  const folder = workspace("/chat/previews/disabled");
  dock.applyDock(folder, ["changes"]);

  const tabId = dock.openFileInDrawer(
    folder.path,
    "plots/chart.png",
    folder,
    ["changes"],
  );

  assert.equal(tabId, null);
  assert.equal(dock.tabs.value.length, 0);
});

test("is a no-op for a blank root or a blank relative path", () => {
  const folder = workspace("/chat/previews/blank");
  dock.applyDock(folder, TOOLS);

  assert.equal(dock.openFileInDrawer("", "plots/chart.png", folder, TOOLS), null);
  assert.equal(dock.openFileInDrawer(folder.path, "   ", folder, TOOLS), null);
  assert.equal(dock.tabs.value.length, 0);
});

test("clearing the preview lets the same artifact open again", () => {
  const folder = workspace("/chat/previews/clear");
  dock.applyDock(folder, TOOLS);

  const tabId = dock.openFileInDrawer(
    folder.path,
    "plots/chart.png",
    folder,
    TOOLS,
  ) as string;
  const pane = filesPanes(tabId)[0];

  dock.setFilePreviewPath(tabId, pane.id, null);
  assert.equal(filesPanes(tabId)[0].previewPath, null);

  // The dock recorded no open preview, so the next click writes it back instead
  // of taking the "already on screen" path.
  const reopened = dock.openFileInDrawer(
    folder.path,
    "plots/chart.png",
    folder,
    TOOLS,
  );
  assert.equal(reopened, tabId);
  assert.equal(filesPanes(tabId)[0].previewPath, "plots/chart.png");
});

test("changing the pane's folder drops the preview", () => {
  const folder = workspace("/chat/previews/folder");
  dock.applyDock(folder, TOOLS);

  const tabId = dock.openFileInDrawer(
    folder.path,
    "plots/chart.png",
    folder,
    TOOLS,
  ) as string;
  const pane = filesPanes(tabId)[0];

  dock.setContextPath(tabId, pane.id, "/other/folder");

  const updated = filesPanes(tabId)[0];
  assert.equal(updated.rootPath, "/other/folder");
  assert.equal(updated.previewPath, null);
});

test("a split Files pane starts with no preview of its own", () => {
  const folder = workspace("/chat/previews/split");
  dock.applyDock(folder, TOOLS);

  const tabId = dock.openFileInDrawer(
    folder.path,
    "plots/chart.png",
    folder,
    TOOLS,
  ) as string;
  const pane = filesPanes(tabId)[0];

  dock.splitPane(tabId, pane.id, "row");

  const panes = filesPanes(tabId);
  assert.equal(panes.length, 2);
  assert.equal(panes[0].previewPath, "plots/chart.png", "the original keeps it");
  assert.equal(panes[1].previewPath, null, "the clone does not inherit it");
});

test("a preview on a root the new pane does not browse writes the folder first", () => {
  const workspaceA = workspace("/chat/previews/root-a");
  const workspaceB = workspace("/chat/previews/root-b");
  dock.applyDock(workspaceB, TOOLS);

  // Case 3 opens the tool, and `openTool` points the fresh pane at the ACTIVE
  // workspace (`workspaceB`). The artifact belongs to another root, so the
  // folder is written before the file: a relative path only means something
  // against the root it was resolved from.
  const tabId = dock.openFileInDrawer(
    workspaceA.path,
    "plots/chart.png",
    workspaceB,
    TOOLS,
  );

  assert.notEqual(tabId, null);
  const pane = filesPanes(tabId as string)[0];
  assert.equal(pane.rootPath, workspaceA.path);
  assert.equal(pane.previewPath, "plots/chart.png");
});

test("a local selection and a chat preview coexist on one pane", () => {
  const folder = workspace("/chat/previews/both-ways");
  dock.applyDock(folder, TOOLS);

  const tabId = dock.openFileInDrawer(
    folder.path,
    "plots/chart.png",
    folder,
    TOOLS,
  ) as string;
  const pane = filesPanes(tabId)[0];

  // The tree reported another file: the dock records it, so the next chat click
  // on THAT file is a reveal instead of a redundant write.
  dock.setFilePreviewPath(tabId, pane.id, "reports/summary.pdf");
  assert.equal(filesPanes(tabId)[0].previewPath, "reports/summary.pdf");

  // The chat asks for the chart again: re-points the same pane, no new tab.
  const again = dock.openFileInDrawer(
    folder.path,
    "plots/chart.png",
    folder,
    TOOLS,
  );
  assert.equal(again, tabId);
  assert.equal(dock.tabs.value.length, 1);
  assert.equal(filesPanes(tabId)[0].previewPath, "plots/chart.png");
});
