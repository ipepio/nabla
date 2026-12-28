// Drawer startup: the drawer opens on its chooser tab, and the boot settings read
// is handed to the chat instead of being repeated
// (`odd/tasks/drawer-responsiveness-oauth.md`, S1 and S2).
//
// The drawer's model lives in `src/components/tools/dock.ts`, behind the registry,
// which imports `.vue` components and the app's `@/` alias — two things plain Node
// cannot resolve on its own. Both are presentation-only for this file: the tab
// model never renders a component, so a stub component and an alias mapping are
// enough to exercise the real dock. The same hook records which `.vue` modules are
// evaluated at import time, which is how the deferred Terminal load is observed
// from the outside.
import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { registerHooks } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import {
  rememberBootSettings,
  takeBootSettings,
} from "../src/lib/boot-settings.ts";
import type { AppSettings, WorkspaceInfo } from "../src/contracts/types.ts";

const projectRoot = pathToFileURL(
  path.resolve(import.meta.dirname, "..") + path.sep,
).href;

/** Every `.vue` module Node evaluated, in load order. */
const loadedVue: string[] = [];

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
      // A name is all the registry needs from a component here: the chooser shows
      // an icon and a label, and the dock never mounts a pane in these tests.
      loadedVue.push(path.basename(fileURLToPath(url)));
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

/** A workspace is only ever read through its folder by the dock. */
function workspace(folder: string): WorkspaceInfo {
  return { path: folder } as WorkspaceInfo;
}

const DEFAULT_TOOLS = ["files", "changes"];
const ALL_TOOLS = ["files", "changes", "terminal", "browser"];

function toolIds(tab: (typeof dock.tabs.value)[number]): string[] {
  return dock.tabPanes(tab).map((instance) => instance.toolId);
}

test("the drawer's first open shows the chooser, not a bare strip with a plus", () => {
  const folder = workspace("/drawer/startup/first-open");
  dock.applyDock(folder, DEFAULT_TOOLS);
  assert.equal(dock.tabs.value.length, 0);

  dock.openDrawer(folder, DEFAULT_TOOLS);

  assert.equal(dock.tabs.value.length, 1);
  const tab = dock.tabs.value[0];
  assert.equal(tab.layout, null);
  assert.equal(dock.activeTabId.value, tab.id);
});

test("opening again does not pile up chooser tabs", () => {
  const folder = workspace("/drawer/startup/one-tab");
  dock.applyDock(folder, DEFAULT_TOOLS);

  dock.openDrawer(folder, DEFAULT_TOOLS);
  dock.openDrawer(folder, DEFAULT_TOOLS);

  assert.equal(dock.tabs.value.length, 1);
});

test("a drawer emptied while open stays empty; only an open seeds a tab", () => {
  const folder = workspace("/drawer/startup/close-last");
  dock.applyDock(folder, DEFAULT_TOOLS);
  dock.openDrawer(folder, DEFAULT_TOOLS);

  dock.closeTab(dock.tabs.value[0].id);
  assert.equal(dock.tabs.value.length, 0);

  // A reconcile can land while the drawer is open (a flipped tool switch, a
  // workspace that settles); it must not reopen what the human closed.
  dock.applyDock(folder, ALL_TOOLS);
  assert.equal(dock.tabs.value.length, 0);
});

test("reopening keeps the tabs and the active one", () => {
  const folder = workspace("/drawer/startup/reopen");
  dock.applyDock(folder, DEFAULT_TOOLS);
  dock.openDrawer(folder, DEFAULT_TOOLS);
  dock.startToolInTab(dock.tabs.value[0].id, "files", folder);
  const filesTab = dock.tabs.value[0].id;

  dock.addTab();
  dock.startToolInTab(dock.tabs.value[1].id, "changes", folder);
  const changesTab = dock.tabs.value[1].id;

  dock.activateTab(filesTab);
  const panesBefore = dock.tabPanes(dock.activeTab()).map((pane) => pane.id);

  // Collapsing the drawer is not an event the model sees: reopening reconciles
  // with the same inputs and must find the drawer exactly as it left it.
  dock.openDrawer(folder, DEFAULT_TOOLS);

  assert.deepEqual(
    dock.tabs.value.map((tab) => tab.id),
    [filesTab, changesTab],
  );
  assert.equal(dock.activeTabId.value, filesTab);
  assert.deepEqual(
    dock.tabPanes(dock.activeTab()).map((pane) => pane.id),
    panesBefore,
  );
});

test("an agent open fills the chooser tab instead of leaving it behind", () => {
  const folder = workspace("/drawer/startup/agent-fills");
  dock.applyDock(folder, DEFAULT_TOOLS);
  dock.openDrawer(folder, DEFAULT_TOOLS);
  const chooserTab = dock.tabs.value[0].id;

  const opened = dock.openTool("files", folder, DEFAULT_TOOLS);

  assert.equal(opened, chooserTab);
  assert.equal(dock.tabs.value.length, 1);
  assert.deepEqual(toolIds(dock.tabs.value[0]), ["files"]);
});

test("the browser is still revealed, never duplicated, across tabs", () => {
  const folder = workspace("/drawer/startup/browser-reveal");
  dock.applyDock(folder, ALL_TOOLS);

  const first = dock.openTool("browser", folder, ALL_TOOLS);
  dock.addTab();
  const second = dock.openTool("browser", folder, ALL_TOOLS);

  assert.equal(first, second);
  assert.equal(dock.activeTabId.value, first);
  const browsers = dock.tabs.value.flatMap((tab) =>
    toolIds(tab).filter((id) => id === "browser"),
  );
  assert.equal(browsers.length, 1);
});

test("switching workspaces preserves each workspace's drawer tabs and active tab", () => {
  const wsA = workspace("/drawer/startup/multi-ws-a");
  const wsB = workspace("/drawer/startup/multi-ws-b");

  // Open Files + Browser in Workspace A (Browser active).
  dock.openDrawer(wsA, ALL_TOOLS);
  dock.startToolInTab(dock.tabs.value[0].id, "files", wsA);
  const aFilesTab = dock.tabs.value[0].id;
  const aBrowserTab = dock.openTool("browser", wsA, ALL_TOOLS);
  assert.ok(aBrowserTab !== null);
  const aPaneIdsBefore = dock.tabs.value.flatMap((tab) =>
    dock.tabPanes(tab).map((p) => p.id),
  );

  // Switch to Workspace B: starts clean until opened, then open Changes.
  dock.applyDock(wsB, ALL_TOOLS);
  assert.equal(dock.tabs.value.length, 0);
  dock.openDrawer(wsB, ALL_TOOLS);
  dock.startToolInTab(dock.tabs.value[0].id, "changes", wsB);
  const bChangesTab = dock.tabs.value[0].id;

  // Return to Workspace A: exact same tabs, active tab, and pane instance ids.
  dock.applyDock(wsA, ALL_TOOLS);
  assert.deepEqual(
    dock.tabs.value.map((tab) => tab.id),
    [aFilesTab, aBrowserTab],
  );
  assert.equal(dock.activeTabId.value, aBrowserTab);
  assert.deepEqual(
    dock.tabs.value.flatMap((tab) => dock.tabPanes(tab).map((p) => p.id)),
    aPaneIdsBefore,
  );

  // Return to Workspace B: Changes tab is still intact.
  dock.applyDock(wsB, ALL_TOOLS);
  assert.deepEqual(
    dock.tabs.value.map((tab) => tab.id),
    [bChangesTab],
  );
  assert.equal(dock.activeTabId.value, bChangesTab);

  // Disabling a tool removes its panes in background workspaces too.
  dock.applyDock(wsB, DEFAULT_TOOLS);
  dock.applyDock(wsA, DEFAULT_TOOLS);
  const remainingToolsA = dock.tabs.value.flatMap((tab) => toolIds(tab));
  assert.equal(remainingToolsA.includes("browser"), false);
  assert.equal(remainingToolsA.includes("files"), true);

  // Removing a workspace drops its persisted dock without touching the others.
  dock.forgetWorkspaceDock(wsA.path);
  assert.equal(dock.tabs.value.length, 0);
  dock.applyDock(wsB, DEFAULT_TOOLS);
  assert.deepEqual(
    dock.tabs.value.map((tab) => tab.id),
    [bChangesTab],
  );
});

test("a background session's agent opens documents and browser views in its own drawer", () => {
  const ws = workspace("/drawer/startup/session-isolation");
  const tools = ["files", "changes", "document", "browser"];

  // Session A has a document open; session B is the one on screen.
  dock.applyDock(ws, tools, "A");
  dock.openDocumentInDrawer("/tmp/a-first.md", ws, tools);
  const aBrowserTab = dock.openTool("browser", ws, tools);
  assert.ok(aBrowserTab !== null);

  dock.applyDock(ws, tools, "B");
  dock.addTab();
  dock.startToolInTab(dock.tabs.value[0].id, "files", ws);
  const bTabsBefore = dock.tabs.value.map((tab) => tab.id);
  const bPanesBefore = dock.tabs.value.flatMap((tab) =>
    dock.tabPanes(tab).map((pane) => pane.id),
  );

  // A's agent keeps working while B's drawer is visible: B must not move.
  const opened = dock.openDocumentInDrawer("/tmp/a-second.md", ws, tools, "A");
  assert.ok(opened !== null);
  const aBrowserAgain = dock.openTool("browser", ws, tools, "A");
  assert.equal(aBrowserAgain, aBrowserTab, "the browser is revealed per drawer");
  assert.deepEqual(dock.tabs.value.map((tab) => tab.id), bTabsBefore);
  assert.deepEqual(
    dock.tabs.value.flatMap((tab) => dock.tabPanes(tab).map((pane) => pane.id)),
    bPanesBefore,
  );

  // Returning to A shows its own documents and its single browser pane.
  dock.applyDock(ws, tools, "A");
  const aPaths = dock.tabs.value
    .flatMap((tab) => dock.tabPanes(tab))
    .flatMap((pane) =>
      pane.toolId === "document" ? [pane.context.path] : [],
    );
  assert.deepEqual(aPaths, ["/tmp/a-first.md", "/tmp/a-second.md"]);
  const browsers = dock.tabs.value.flatMap((tab) =>
    toolIds(tab).filter((id) => id === "browser"),
  );
  assert.equal(browsers.length, 1);
});

test("each chat session owns its own drawer even in the same workspace", () => {
  const ws = workspace("/drawer/startup/same-workspace");
  const tools = ["files", "changes", "document"];
  dock.applyDock(ws, tools, "one");
  dock.openDocumentInDrawer("/tmp/one.md", ws, tools);
  dock.applyDock(ws, tools, "two");
  assert.equal(dock.tabs.value.length, 0, "a fresh chat does not inherit drawer tabs");
  dock.openDocumentInDrawer("/tmp/two.md", ws, tools);
  const twoTabs = dock.tabs.value.map((tab) => tab.id);

  // A background write to chat one lands there only.
  dock.openDocumentInDrawer("/tmp/one-again.md", ws, tools, "one");
  assert.deepEqual(dock.tabs.value.map((tab) => tab.id), twoTabs);
  dock.applyDock(ws, tools, "one");
  const paths = dock.tabs.value
    .flatMap((tab) => dock.tabPanes(tab))
    .flatMap((pane) => (pane.toolId === "document" ? [pane.context.path] : []));
  assert.deepEqual(paths, ["/tmp/one.md", "/tmp/one-again.md"]);
});

test("browsing untouched sessions does not pile up empty docks, reconcile preserves references, and forgetSessionDock cleans up", () => {
  const ws = workspace("/drawer/startup/lazy-cleanup");
  const tools = ["files", "changes", "document", "browser"];
  const countBefore = dock.drawerDocks.value.length;

  // Selecting chats whose drawers are never opened allocates no empty dock entries.
  dock.applyDock(ws, tools, "lazy-1");
  dock.applyDock(ws, tools, "lazy-2");
  assert.equal(dock.drawerDocks.value.length, countBefore);

  // Opening a browser in lazy-1 allocates one dock, and repeated applyDock calls
  // with unchanged tools keep the same tabs array reference (no spurious re-renders).
  const tabId = dock.openTool("browser", ws, tools, "lazy-1");
  assert.ok(tabId !== null);
  const pane = dock.tabPanes(dock.tabById(tabId))[0];
  dock.requestBrowserView(pane.id);
  const entry = dock.dockForSession("lazy-1", ws);
  assert.ok(entry !== undefined);
  const tabsRefBefore = entry.tabs;
  dock.applyDock(ws, tools, "lazy-2");
  dock.applyDock(ws, tools, "lazy-1");
  assert.equal(entry.tabs, tabsRefBefore);

  // Deleting a session drops its dock and any pending browser view requests.
  dock.forgetSessionDock("lazy-1");
  assert.equal(dock.dockForSession("lazy-1", ws), undefined);
  assert.equal(dock.browserViewRequests.has(pane.id), false);
});

test("the Terminal bundle is not loaded until a terminal pane exists", () => {
  // The hook above sees every `.vue` the registry pulls in, so an eager import
  // would have been recorded by now; Files proves the observation is not empty.
  assert.equal(loadedVue.includes("FilesTool.vue"), true);
  assert.equal(loadedVue.includes("TerminalTool.vue"), false);
});

test("the boot read is handed to the chat exactly once", () => {
  const read = { language: "es" } as AppSettings;

  assert.equal(takeBootSettings(), null);
  rememberBootSettings(read);
  assert.equal(takeBootSettings(), read);
  // A later read is a fresh read: the cached payload must not outlive startup.
  assert.equal(takeBootSettings(), null);
});
