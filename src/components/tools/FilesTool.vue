<script setup lang="ts">
// Files pane (S3 of `odd/tasks/tool-drawer-and-mcp.md`): a lazy tree of ONE
// folder, and the preview of the selected file in the SAME pane.
//
// Layout adapts to the pane's own width: when the pane is at least 420px wide
// and a file is selected, the Explorer tree and FilePreview sit side-by-side
// with a vertical draggable splitter; on narrower panes they stack vertically
// with a horizontal splitter. Both splitters support pointer drag and arrow keys.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch, type CSSProperties } from "vue";
import {
  ArchiveIcon,
  ChevronRightIcon,
  DatabaseIcon,
  FileAudioIcon,
  FileCodeIcon,
  FileIcon,
  FileJsonIcon,
  FileSpreadsheetIcon,
  FileTextIcon,
  FileVideoIcon,
  FolderIcon,
  FolderOpenIcon,
  FolderSearchIcon,
  ImageIcon,
  LinkIcon,
  SearchIcon,
  XIcon,
} from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { commandErrorMessage, fsListDir } from "@/contracts/commands";
import type { FsEntry, WorkspaceInfo } from "@/contracts/types";
import { t } from "@/lib/i18n";
import { enabledTools, isToolEnabled } from "@/lib/preferences";
import { filesOpenTarget, openDocumentInDrawer, type FilesOpenTarget } from "./dock";
import { fileCategoryOf } from "./file-preview";
import FilePreview from "./FilePreview.vue";
import { formatBytes } from "./format";

const props = defineProps<{
  /** Dock pane instance id, so split panes on the same root never cross-talk. */
  paneId?: string;
  /**
   * The absolute folder this pane browses. Empty means "no workspace yet", the
   * same face this pane had before the dock existed.
   */
  rootPath: string;
  workspace?: WorkspaceInfo | null;
  /**
   * S3 of `chat-artifact-previews.md`: the file the chat asked to preview, or
   * `null`. The dock owns it, so this pane only reacts to it.
   */
  previewPath?: string | null;
}>();

const emit = defineEmits<{
  /** The path bar's Browse button: the dock opens the dialog and writes the root. */
  (e: "browse"): void;
  /**
   * The preview changed HERE — a file picked in the tree, or the preview closed
   * (`null`). The dock is the single owner of `previewPath`, so this pane reports
   * the intent instead of keeping a private copy: a second click on the same
   * artifact in the chat has to see what this pane did (S3 of
   * `chat-artifact-previews.md`).
   */
  (e: "previewChange", path: string | null): void;
}>();

/** The pane's root as `fs_list_dir` takes it: an empty relative path. */
const ROOT = "";
/** Minimum pane width (px) to lay out Explorer and Preview side-by-side. */
const SIDE_BY_SIDE_MIN_WIDTH = 420;
const MIN_EXPLORER_WIDTH = 132;
const DEFAULT_EXPLORER_WIDTH = 168;

/** Directories first, then names: the order a file manager uses. */
function sortEntries(entries: FsEntry[]): FsEntry[] {
  return entries.toSorted((left, right) => {
    const leftDir = left.kind === "dir" ? 0 : 1;
    const rightDir = right.kind === "dir" ? 0 : 1;
    if (leftDir !== rightDir) return leftDir - rightDir;
    return left.name.localeCompare(right.name);
  });
}

/** Read one level of the tree: the root, or one folder the user opened. */
const childrenByPath = ref<Record<string, FsEntry[]>>({});
const expandedPaths = ref<Set<string>>(new Set());
const pendingPaths = ref<Set<string>>(new Set());
const errorsByPath = ref<Record<string, string>>({});
const selectedPath = ref<string | null>(null);
const previewExpanded = ref(false);

/** Quick inline filter over loaded tree entries. */
const filterOpen = ref(false);
const filterQuery = ref("");
const filterInput = ref<HTMLInputElement | null>(null);

/** Percentage of the pane height given to the tree when stacked vertically. */
const treeRatio = ref(35);
/** Width in px given to the Explorer sidebar when laid out side-by-side. */
const explorerWidth = ref(DEFAULT_EXPLORER_WIDTH);
/** Live inline size of the split container for side-by-side switching. */
const paneWidth = ref(0);
const splitContainer = ref<HTMLElement | null>(null);
const draggingSplit = ref(false);

// S3 of `chat-artifact-previews.md`: the artifact the chat asked for is shown
// whole and selected. A remount carries the dock's `previewPath` back in
// (`immediate`), so collapsing and reopening the drawer keeps the file the
// human just clicked, and a different file simply replaces the selection.
//
// The early return is what keeps the two directions apart: a selection made in
// the tree travels up to the dock and comes back down as this same value, and
// re-applying it would expand a preview the human deliberately left collapsed
// next to the tree.
watch(
  () => props.previewPath,
  (next) => {
    if (next && next.trim() !== "" && next !== selectedPath.value) {
      selectedPath.value = next;
      previewExpanded.value = true;
    }
  },
  { immediate: true },
);

let resizeObserver: ResizeObserver | null = null;
let disposed = false;
let lastHandledTargetSeq = 0;

/**
 * Expands every ancestor folder along `relPath`, loads any unread directory
 * along the chain, and either selects the file for preview or reveals the folder.
 */
async function revealOpenTarget(target: FilesOpenTarget): Promise<void> {
  if (target.rootPath !== props.rootPath || target.seq <= lastHandledTargetSeq) {
    return;
  }
  if (target.paneId && props.paneId && target.paneId !== props.paneId) {
    return;
  }
  lastHandledTargetSeq = target.seq;
  if (childrenByPath.value[ROOT] === undefined) {
    await loadDir(ROOT);
    if (disposed) return;
  }
  const cleanRel = target.relPath.replace(/^\/+|\/+$/g, "");
  if (cleanRel === "") {
    if (target.kind === "dir") previewExpanded.value = false;
    return;
  }

  const segments = cleanRel.split("/").filter((seg) => seg !== "");
  const dirsToExpand =
    target.kind === "dir" ? segments : segments.slice(0, -1);

  let prefix = "";
  for (const seg of dirsToExpand) {
    prefix = prefix === "" ? seg : `${prefix}/${seg}`;
    expandedPaths.value.add(prefix);
    if (childrenByPath.value[prefix] === undefined) {
      await loadDir(prefix);
      if (disposed) return;
    }
  }

  if (target.kind === "file") {
    selectedPath.value = cleanRel;
  } else {
    previewExpanded.value = false;
  }
}

watch(
  filesOpenTarget,
  (target) => {
    if (target !== null) void revealOpenTarget(target);
  },
);

const isSideBySide = computed(
  () => selectedPath.value !== null && !previewExpanded.value && paneWidth.value >= SIDE_BY_SIDE_MIN_WIDTH,
);

const maxExplorerWidth = computed(() =>
  Math.max(MIN_EXPLORER_WIDTH, Math.min(340, Math.round(paneWidth.value * 0.55))),
);

const clampedExplorerWidth = computed(() =>
  Math.min(maxExplorerWidth.value, Math.max(MIN_EXPLORER_WIDTH, explorerWidth.value)),
);

function iconForFile(name: string) {
  switch (fileCategoryOf(name)) {
    case "image":
      return ImageIcon;
    case "code":
      return FileCodeIcon;
    case "data":
      return FileJsonIcon;
    case "spreadsheet":
      return FileSpreadsheetIcon;
    case "audio":
      return FileAudioIcon;
    case "video":
      return FileVideoIcon;
    case "archive":
      return ArchiveIcon;
    case "database":
      return DatabaseIcon;
    case "markdown":
    case "pdf":
    case "document":
      return FileTextIcon;
    default:
      return FileIcon;
  }
}

function fileIconTone(name: string, selected: boolean): string {
  if (selected) return "text-primary";
  switch (fileCategoryOf(name)) {
    case "code":
      return "text-tertiary";
    case "data":
    case "database":
      return "text-warning";
    case "markdown":
    case "document":
      return "text-tertiary/80";
    case "image":
    case "video":
    case "audio":
      return "text-primary/80";
    default:
      return "text-muted-foreground";
  }
}

function toggleFilter(): void {
  filterOpen.value = !filterOpen.value;
  if (!filterOpen.value) {
    filterQuery.value = "";
    return;
  }
  void nextTick(() => {
    filterInput.value?.focus();
  });
}

function clearFilter(): void {
  filterQuery.value = "";
  filterOpen.value = false;
}

let stopSplitDrag: (() => void) | null = null;

function handleSplitPointerDown(event: PointerEvent): void {
  if (event.button !== 0 || previewExpanded.value) return;
  event.preventDefault();
  stopSplitDrag?.();
  draggingSplit.value = true;
  const horizontal = isSideBySide.value;
  const move = (e: PointerEvent) => {
    const container = splitContainer.value;
    if (!container) return;
    const rect = container.getBoundingClientRect();
    if (horizontal) {
      if (rect.width <= 0) return;
      const nextWidth = Math.round(e.clientX - rect.left);
      explorerWidth.value = Math.min(maxExplorerWidth.value, Math.max(MIN_EXPLORER_WIDTH, nextWidth));
    } else {
      if (rect.height <= 0) return;
      const pct = ((e.clientY - rect.top) / rect.height) * 100;
      treeRatio.value = Math.min(80, Math.max(15, Math.round(pct)));
    }
  };
  const up = () => {
    draggingSplit.value = false;
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", up);
    window.removeEventListener("pointercancel", up);
    if (stopSplitDrag === up) stopSplitDrag = null;
  };
  stopSplitDrag = up;
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", up);
  window.addEventListener("pointercancel", up);
}

function handleSplitKeydown(event: KeyboardEvent): void {
  if (isSideBySide.value) {
    if (event.key === "ArrowLeft") {
      event.preventDefault();
      explorerWidth.value = Math.max(MIN_EXPLORER_WIDTH, clampedExplorerWidth.value - 16);
    } else if (event.key === "ArrowRight") {
      event.preventDefault();
      explorerWidth.value = Math.min(maxExplorerWidth.value, clampedExplorerWidth.value + 16);
    }
  } else {
    if (event.key === "ArrowUp") {
      event.preventDefault();
      treeRatio.value = Math.max(15, treeRatio.value - 5);
    } else if (event.key === "ArrowDown") {
      event.preventDefault();
      treeRatio.value = Math.min(80, treeRatio.value + 5);
    }
  }
}

function handleFileSaved(payload: { relPath: string; sizeBytes: number }): void {
  const slash = payload.relPath.lastIndexOf("/");
  const parent = slash === -1 ? ROOT : payload.relPath.slice(0, slash);
  const siblings = childrenByPath.value[parent];
  if (!siblings) return;
  const idx = siblings.findIndex((entry) => entry.path === payload.relPath);
  if (idx === -1) return;
  const next = [...siblings];
  next[idx] = { ...next[idx], sizeBytes: payload.sizeBytes };
  childrenByPath.value[parent] = next;
}

function closePreview(): void {
  selectedPath.value = null;
  previewExpanded.value = false;
  emit("previewChange", null);
}

function openInDocumentTool(entry: FsEntry): void {
  if (entry.kind === "dir") return;
  if (!/\.(md|markdown)$/i.test(entry.name)) return;
  if (!isToolEnabled("document")) return;
  const base = props.rootPath.replace(/[\\/]+$/, "");
  const sep = base.includes("\\") ? "\\" : "/";
  const fullPath = `${base}${sep}${entry.path}`;
  openDocumentInDrawer(fullPath, props.workspace ?? null, enabledTools.value);
}

async function loadDir(relPath: string): Promise<void> {
  const root = props.rootPath;
  if (root === "") return;
  if (pendingPaths.value.has(relPath)) return;
  pendingPaths.value.add(relPath);
  delete errorsByPath.value[relPath];
  try {
    const entries = await fsListDir(root, relPath);
    if (disposed) return;
    childrenByPath.value[relPath] = sortEntries(entries);
  } catch (error) {
    if (disposed) return;
    errorsByPath.value[relPath] = commandErrorMessage(error);
  } finally {
    if (!disposed) pendingPaths.value.delete(relPath);
  }
}

/**
 * The flattened visible tree: one row per entry, plus the inline rows a pending
 * or failed folder needs. Flattening (instead of a recursive component) keeps the
 * indentation and the arrow-key-free focus order in one place.
 */
type Row =
  | { kind: "entry"; entry: FsEntry; depth: number }
  | { kind: "loading"; path: string; depth: number }
  | { kind: "error"; path: string; depth: number; message: string }
  | { kind: "empty"; path: string; depth: number };

function walk(relPath: string, depth: number, out: Row[]): void {
  for (const entry of childrenByPath.value[relPath] ?? []) {
    out.push({ kind: "entry", entry, depth });
    if (entry.kind !== "dir" || !expandedPaths.value.has(entry.path)) continue;

    const message = errorsByPath.value[entry.path];
    if (message !== undefined) {
      out.push({ kind: "error", path: entry.path, depth: depth + 1, message });
      continue;
    }
    const entries = childrenByPath.value[entry.path];
    if (entries === undefined) {
      // Requested but not answered yet: the one row that says so.
      if (pendingPaths.value.has(entry.path)) {
        out.push({ kind: "loading", path: entry.path, depth: depth + 1 });
      }
      continue;
    }
    if (entries.length === 0) {
      out.push({ kind: "empty", path: entry.path, depth: depth + 1 });
      continue;
    }
    walk(entry.path, depth + 1, out);
  }
}

const rows = computed<Row[]>(() => {
  if (props.rootPath === "") return [];
  const out: Row[] = [];
  const rootError = errorsByPath.value[ROOT];
  if (rootError !== undefined) {
    out.push({ kind: "error", path: ROOT, depth: 0, message: rootError });
    return out;
  }
  if (childrenByPath.value[ROOT] === undefined) {
    if (pendingPaths.value.has(ROOT)) out.push({ kind: "loading", path: ROOT, depth: 0 });
    return out;
  }
  walk(ROOT, 0, out);
  return out;
});

const trimmedFilter = computed(() => filterQuery.value.trim().toLowerCase());

const visibleRows = computed<Row[]>(() => {
  const q = trimmedFilter.value;
  if (q === "") return rows.value;
  return rows.value.filter(
    (row) =>
      row.kind === "entry" &&
      (row.entry.name.toLowerCase().includes(q) ||
        row.entry.path.toLowerCase().includes(q)),
  );
});

/** Whether the root itself is still being read, for the empty face. */
const rootPending = computed(
  () =>
    props.rootPath !== "" &&
    pendingPaths.value.has(ROOT) &&
    childrenByPath.value[ROOT] === undefined,
);

function rowKey(row: Row): string {
  return row.kind === "entry" ? `e:${row.entry.path}` : `${row.kind}:${row.path}`;
}

function rowPadding(depth: number): string {
  const step = isSideBySide.value ? 10 : 12;
  return `${6 + depth * step}px`;
}

/**
 * One click, one intent: a folder opens (and reads itself once), a file becomes
 * the preview. A symlink is treated as a file so Rust, not the UI, decides
 * whether it may be read at all.
 */
function activate(entry: FsEntry): void {
  if (entry.kind === "dir") {
    if (expandedPaths.value.has(entry.path)) {
      expandedPaths.value.delete(entry.path);
      return;
    }
    expandedPaths.value.add(entry.path);
    if (
      childrenByPath.value[entry.path] === undefined &&
      errorsByPath.value[entry.path] === undefined
    ) {
      void loadDir(entry.path);
    }
    return;
  }
  selectedPath.value = entry.path;
  // Up to the dock, which owns `previewPath`. The value comes straight back as a
  // prop and the watch above ignores it — the split view the human chose stays.
  emit("previewChange", entry.path);
}

const treePaneStyle = computed<CSSProperties | undefined>(() => {
  if (selectedPath.value === null) return undefined;
  if (isSideBySide.value) {
    return { width: `${clampedExplorerWidth.value}px` };
  }
  return { flexBasis: `${treeRatio.value}%` };
});

onMounted(() => {
  void loadDir(ROOT).then(() => {
    if (!disposed && filesOpenTarget.value !== null) {
      void revealOpenTarget(filesOpenTarget.value);
    }
  });
  const el = splitContainer.value;
  if (el && typeof ResizeObserver !== "undefined") {
    paneWidth.value = el.clientWidth;
    resizeObserver = new ResizeObserver((entries) => {
      const first = entries[0];
      if (first) paneWidth.value = Math.round(first.contentRect.width);
    });
    resizeObserver.observe(el);
  }
});

onBeforeUnmount(() => {
  disposed = true;
  stopSplitDrag?.();
  stopSplitDrag = null;
  resizeObserver?.disconnect();
  resizeObserver = null;
});
</script>

<template>
  <div class="flex min-h-0 flex-1 flex-col">
    <div
      v-if="rootPath === ''"
      class="flex flex-1 items-center justify-center p-4"
    >
      <p class="text-center text-xs text-muted-foreground">
        {{ t("tools.files.noWorkspace") }}
      </p>
    </div>

    <template v-else>
      <!-- Tree + resizable preview split (side-by-side when >= 420px, stacked when narrower) -->
      <div
        ref="splitContainer"
        class="@container/files flex min-h-0 flex-1"
        :class="isSideBySide ? 'flex-row' : 'flex-col'"
      >
        <!-- Explorer sidebar / tree column -->
        <div
          v-show="!previewExpanded || selectedPath === null"
          class="@container/tree flex min-h-0 flex-col bg-sidebar/60"
          :class="[
            selectedPath === null ? 'flex-1' : 'shrink-0',
            isSideBySide ? 'border-r border-sidebar-border' : '',
          ]"
          :style="treePaneStyle"
        >
          <!-- Compact Explorer header with search toggle and browse folder action -->
          <div
            class="flex min-h-8 shrink-0 items-center gap-1.5 border-b border-sidebar-border/80 px-2.5 py-1"
            :title="t('tools.files.root', { path: rootPath })"
          >
            <span
              class="shrink-0 text-[10px] font-bold tracking-[0.13em] text-muted-foreground uppercase"
            >
              {{ t("tools.files.explorer") }}
            </span>
            <span
              v-if="!isSideBySide"
              class="hidden min-w-0 flex-1 truncate font-mono text-[10px] text-muted-foreground/80 @[260px]/tree:inline"
            >
              {{ rootPath }}
            </span>
            <div class="ms-auto flex shrink-0 items-center gap-0.5">
              <Button
                variant="ghost"
                size="icon-xs"
                class="text-muted-foreground hover:text-foreground"
                :class="filterOpen ? 'bg-accent text-foreground' : ''"
                :aria-label="t('tools.files.filterToggle')"
                :title="t('tools.files.filterToggle')"
                :aria-pressed="filterOpen"
                @click="toggleFilter"
              >
                <SearchIcon class="size-3" />
              </Button>
              <Button
                variant="ghost"
                size="icon-xs"
                class="text-muted-foreground hover:text-foreground"
                :aria-label="t('tools.files.browse')"
                :title="t('tools.files.root', { path: rootPath })"
                @click="emit('browse')"
              >
                <FolderSearchIcon class="size-3" />
              </Button>
            </div>
          </div>

          <!-- Inline quick filter -->
          <div
            v-if="filterOpen"
            class="flex shrink-0 items-center gap-1 border-b border-sidebar-border/80 px-2 py-1"
          >
            <input
              ref="filterInput"
              v-model="filterQuery"
              type="text"
              autocomplete="off"
              spellcheck="false"
              :placeholder="t('tools.files.filterPlaceholder')"
              :aria-label="t('tools.files.filterPlaceholder')"
              class="min-w-0 flex-1 rounded bg-background/80 px-2 py-0.5 text-[11px] text-foreground placeholder:text-muted-foreground/70 outline-hidden ring-1 ring-border focus:ring-primary/50"
              @keydown.escape.prevent="clearFilter"
            >
            <Button
              v-if="filterQuery !== ''"
              variant="ghost"
              size="icon-xs"
              class="shrink-0 text-muted-foreground hover:text-foreground"
              :aria-label="t('tools.files.filterToggle')"
              @click="filterQuery = ''"
            >
              <XIcon class="size-3" />
            </Button>
          </div>

          <!-- Tree rows -->
          <div class="min-h-0 flex-1 overflow-auto p-1">
            <div
              v-for="row in visibleRows"
              :key="rowKey(row)"
              class="min-w-0"
            >
              <button
                v-if="row.kind === 'entry'"
                type="button"
                class="flex min-h-6 w-full min-w-0 items-center gap-1.5 rounded-[5px] py-0.5 pe-2 text-left text-[11.5px] leading-snug transition-colors outline-hidden hover:bg-accent/70 focus-visible:ring-2 focus-visible:ring-ring"
                :class="
                  row.entry.path === selectedPath
                    ? 'bg-accent font-medium text-foreground'
                    : 'text-sidebar-foreground/85 hover:text-foreground'
                "
                :style="{ paddingLeft: rowPadding(trimmedFilter ? 0 : row.depth) }"
                :aria-expanded="
                  row.entry.kind === 'dir'
                    ? expandedPaths.has(row.entry.path)
                    : undefined
                "
                :title="row.entry.path"
                @click="activate(row.entry)"
                @dblclick="openInDocumentTool(row.entry)"
              >
                <template v-if="row.entry.kind === 'dir'">
                  <ChevronRightIcon
                    class="size-3 shrink-0 text-muted-foreground transition-transform"
                    :class="expandedPaths.has(row.entry.path) ? 'rotate-90' : ''"
                    aria-hidden="true"
                  />
                  <component
                    :is="expandedPaths.has(row.entry.path) ? FolderOpenIcon : FolderIcon"
                    class="size-3.5 shrink-0 text-muted-foreground"
                    aria-hidden="true"
                  />
                </template>
                <template v-else>
                  <span class="w-3 shrink-0" aria-hidden="true" />
                  <LinkIcon
                    v-if="row.entry.kind === 'symlink'"
                    class="size-3.5 shrink-0 text-muted-foreground"
                    aria-hidden="true"
                  />
                  <component
                    :is="iconForFile(row.entry.name)"
                    v-else
                    class="size-3.5 shrink-0"
                    :class="fileIconTone(row.entry.name, row.entry.path === selectedPath)"
                    aria-hidden="true"
                  />
                </template>
                <span class="min-w-0 flex-1 truncate">{{ row.entry.name }}</span>
                <span
                  v-if="row.entry.kind !== 'dir'"
                  class="hidden shrink-0 font-mono text-[10px] tabular-nums text-muted-foreground/80 @[240px]/tree:inline"
                >{{ formatBytes(row.entry.sizeBytes) }}</span>
              </button>

              <p
                v-else-if="row.kind === 'loading'"
                class="py-1 pe-2 text-xs text-muted-foreground"
                :style="{ paddingLeft: rowPadding(row.depth) }"
              >
                {{ t("common.loading") }}
              </p>

              <p
                v-else-if="row.kind === 'empty'"
                class="py-1 pe-2 text-xs text-muted-foreground"
                :style="{ paddingLeft: rowPadding(row.depth) }"
              >
                {{ t("tools.files.emptyDir") }}
              </p>

              <!-- A folder that could not be read says why, in place, and offers one
                   retry for that folder only. -->
              <div
                v-else
                class="flex flex-col items-start gap-1 py-1 pe-2"
                :style="{ paddingLeft: rowPadding(row.depth) }"
              >
                <p class="text-xs text-destructive">
                  {{ t("tools.files.loadError", { message: row.message }) }}
                </p>
                <Button variant="outline" size="xs" @click="loadDir(row.path)">
                  {{ t("tools.files.retry") }}
                </Button>
              </div>
            </div>

            <p
              v-if="rows.length === 0 && rootPending"
              class="p-3 text-xs text-muted-foreground"
            >
              {{ t("common.loading") }}
            </p>
            <p
              v-else-if="rows.length === 0"
              class="p-3 text-xs text-muted-foreground"
            >
              {{ t("tools.files.emptyDir") }}
            </p>
            <p
              v-else-if="visibleRows.length === 0 && trimmedFilter !== ''"
              class="p-3 text-xs text-muted-foreground"
            >
              {{ t("tools.files.noMatches") }}
            </p>
          </div>
        </div>

        <!-- Draggable & keyboard-accessible split handle between tree and preview -->
        <div
          v-if="selectedPath !== null && !previewExpanded"
          role="separator"
          tabindex="0"
          :aria-orientation="isSideBySide ? 'vertical' : 'horizontal'"
          :aria-label="t('tools.preview.resize')"
          class="group relative shrink-0 select-none transition-colors outline-hidden focus-visible:bg-primary/25 hover:bg-primary/20"
          :class="[
            isSideBySide
              ? 'w-1 cursor-col-resize bg-transparent'
              : 'h-1.5 cursor-row-resize border-t border-border/60 bg-muted/20',
            draggingSplit ? 'bg-primary/30' : '',
          ]"
          @pointerdown="handleSplitPointerDown"
          @keydown="handleSplitKeydown"
        >
          <span
            v-if="!isSideBySide"
            class="mx-auto mt-0.5 block h-0.5 w-8 rounded-full bg-border group-hover:bg-primary/60"
            aria-hidden="true"
          />
        </div>

        <!-- Preview pane -->
        <div v-if="selectedPath !== null" class="flex min-h-0 min-w-0 flex-1 flex-col">
          <FilePreview
            :root-path="rootPath"
            :rel-path="selectedPath"
            :workspace="workspace"
            :expanded="previewExpanded"
            :side-by-side="isSideBySide"
            @close="closePreview"
            @saved="handleFileSaved"
            @toggle-expand="previewExpanded = !previewExpanded"
          />
        </div>
      </div>
    </template>
  </div>
</template>
