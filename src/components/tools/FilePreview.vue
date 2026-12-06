<script setup lang="ts">
// Rich file preview rendered inside a Files pane.
//
// Classification and bounds stay in Rust (`fsReadPreview` + `fsReadPreviewBytes`):
// the webview never touches the filesystem directly and revokes every blob URL
// on path change or unmount. All colors come from semantic Tailwind tokens.
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import {
  ArchiveIcon,
  BookOpenIcon,
  CheckIcon,
  CodeIcon,
  CopyIcon,
  DatabaseIcon,
  ExternalLinkIcon,
  EyeIcon,
  FileAudioIcon,
  FileTextIcon,
  FileVideoIcon,
  FolderIcon,
  ImageIcon,
  Link2Icon,
  Maximize2Icon,
  Minimize2Icon,
  WrapTextIcon,
  XIcon,
  ZoomInIcon,
  ZoomOutIcon,
} from "@lucide/vue";
import AssistantText from "@/components/chat/AssistantText.vue";
import { Button } from "@/components/ui/button";
import {
  commandErrorMessage,
  fsReadPreview,
  fsReadPreviewBytes,
  revealFileInFileManager,
} from "@/contracts/commands";
import type { FsPreview } from "@/contracts/types";
import { t } from "@/lib/i18n";
import {
  copyImageFromUrl,
  copyTextToClipboard,
  copyWorkspaceImageToClipboard,
} from "@/lib/clipboard";
import { enabledTools, isToolEnabled } from "@/lib/preferences";
import { openDocumentInDrawer } from "./dock";
import {
  copyActionFor,
  detectTextSubMode,
  extensionOf,
  formatJsonPreview,
  formatPreviewCopyText,
  isImageCopyAction,
  languageLabelOf,
  parseArchiveSummary,
  parseDatabaseSummary,
  parseDelimitedTable,
  tokenizeCodeLine,
  type CodeTokenKind,
  type PreviewCopyAction,
} from "./file-preview";
import { formatBytes } from "./format";

const props = defineProps<{
  /** The absolute folder this pane browses; `relPath` is relative to it. */
  rootPath: string;
  /** Root-relative path of the file to preview. */
  relPath: string;
  /** Whether the preview currently occupies the full height of the Files pane. */
  expanded?: boolean;
}>();

const emit = defineEmits<{
  /** Close preview and restore the full-height tree. */
  (e: "close"): void;
  /** Toggle between split view and full-height preview. */
  (e: "toggleExpand"): void;
}>();

/** Maximum characters mounted in the DOM for text previews. */
const MAX_TEXT_CHARS = 250_000;
/** Above this line count, render plain monospace without per-token spans for speed. */
const MAX_HIGHLIGHT_LINES = 2_500;

const preview = ref<FsPreview | null>(null);
const mediaUrl = ref<string | null>(null);
const loadError = ref<string | null>(null);
const loading = ref(false);

const viewMode = ref<"rendered" | "raw">("rendered");
const wrapLines = ref(false);
const zoomActual = ref(false);
const imageDimensions = ref<{ width: number; height: number } | null>(null);
const copied = ref(false);
const pathCopied = ref(false);

let copyResetHandle: number | null = null;
let pathCopyResetHandle: number | null = null;
let requestId = 0;
let disposed = false;

const fullPath = computed(() => {
  const base = props.rootPath.replace(/[\\/]+$/, "");
  const sep = base.includes("\\") ? "\\" : "/";
  return `${base}${sep}${props.relPath}`;
});

const fileExt = computed(() => extensionOf(props.relPath));
const languageLabel = computed(() => languageLabelOf(props.relPath));

const isMarkdownFile = computed(
  () => fileExt.value === "md" || fileExt.value === "markdown",
);

const canOpenInDocument = computed(
  () => isMarkdownFile.value && isToolEnabled("document"),
);

const textSubMode = computed(() =>
  preview.value ? detectTextSubMode(props.relPath, preview.value.kind) : "plain",
);

const isSvgImage = computed(
  () =>
    preview.value?.kind === "image" &&
    preview.value.mime === "image/svg+xml" &&
    preview.value.content !== null,
);

const hasModeToggle = computed(() => {
  const p = preview.value;
  if (!p) return false;
  if (p.kind === "text") {
    return (
      textSubMode.value === "markdown" ||
      textSubMode.value === "csv" ||
      textSubMode.value === "tsv" ||
      textSubMode.value === "json" ||
      textSubMode.value === "jsonl" ||
      textSubMode.value === "html"
    );
  }
  if (isSvgImage.value) return true;
  if (p.kind === "pdf" && p.content !== null && p.content.trim() !== "") return true;
  return false;
});

const textBody = computed(() => {
  const raw = preview.value?.content ?? "";
  return {
    content: raw.slice(0, MAX_TEXT_CHARS),
    truncated: raw.length > MAX_TEXT_CHARS || Boolean(preview.value?.truncated),
  };
});

const jsonResult = computed(() => {
  if (textSubMode.value !== "json" && textSubMode.value !== "jsonl") {
    return { formatted: textBody.value.content, valid: false };
  }
  return formatJsonPreview(textBody.value.content, textSubMode.value === "jsonl");
});

const csvTable = computed(() => {
  if (textSubMode.value !== "csv" && textSubMode.value !== "tsv") {
    return { headers: [], rows: [], totalRows: 0, truncated: false };
  }
  return parseDelimitedTable(
    textBody.value.content,
    textSubMode.value === "tsv" ? "\t" : ",",
    200,
  );
});

const archiveEntries = computed(() =>
  preview.value?.kind === "archive"
    ? parseArchiveSummary(preview.value.content)
    : [],
);

const databaseTables = computed(() =>
  preview.value?.kind === "database"
    ? parseDatabaseSummary(preview.value.content)
    : [],
);

const showingCodeView = computed(() => {
  const p = preview.value;
  if (!p) return false;
  if (isSvgImage.value && viewMode.value === "raw") return true;
  if (p.kind !== "text") return false;
  if (textSubMode.value === "markdown" && viewMode.value === "rendered") return false;
  if (
    (textSubMode.value === "csv" || textSubMode.value === "tsv") &&
    viewMode.value === "rendered" &&
    csvTable.value.headers.length > 0
  ) {
    return false;
  }
  if (textSubMode.value === "html" && viewMode.value === "rendered") return false;
  return true;
});

const codeSourceText = computed(() => {
  if (
    (textSubMode.value === "json" || textSubMode.value === "jsonl") &&
    viewMode.value === "rendered" &&
    jsonResult.value.valid
  ) {
    return jsonResult.value.formatted;
  }
  return textBody.value.content;
});

const codeLines = computed(() => codeSourceText.value.split(/\r?\n/));

const shouldHighlightLines = computed(() => {
  if (codeLines.value.length > MAX_HIGHLIGHT_LINES) return false;
  return (
    isSvgImage.value ||
    textSubMode.value === "code" ||
    textSubMode.value === "json" ||
    textSubMode.value === "jsonl" ||
    textSubMode.value === "html" ||
    textSubMode.value === "markdown"
  );
});

const highlightedLines = computed(() => {
  if (!shouldHighlightLines.value) return [];
  const ext = isSvgImage.value ? "xml" : fileExt.value;
  return codeLines.value.map((line) => tokenizeCodeLine(line, ext));
});

const copyableText = computed<string | null>(() =>
  formatPreviewCopyText(
    preview.value,
    codeSourceText.value,
    archiveEntries.value,
    databaseTables.value,
  ),
);

/**
 * S6 of `chat-artifact-previews.md`: what the header's main copy control does, or
 * `null` when there is nothing to copy — a dead button is worse than no button.
 */
const copyAction = computed<PreviewCopyAction>(() =>
  copyActionFor(preview.value, viewMode.value, mediaUrl.value !== null),
);

const copyIsImage = computed(() => isImageCopyAction(copyAction.value));

const copyLabel = computed(() =>
  copyIsImage.value ? t("tools.preview.copyImage") : t("tools.preview.copy"),
);

const copyDoneLabel = computed(() =>
  copyIsImage.value ? t("tools.preview.imageCopied") : t("tools.preview.copied"),
);

function tokenClass(kind: CodeTokenKind): string {
  switch (kind) {
    case "comment":
      return "text-muted-foreground italic";
    case "string":
      return "text-success";
    case "keyword":
      return "text-primary font-medium";
    case "number":
      return "text-warning";
    case "property":
      return "text-foreground font-medium";
    default:
      return "";
  }
}

function releaseMedia(): void {
  if (mediaUrl.value === null) return;
  URL.revokeObjectURL(mediaUrl.value);
  mediaUrl.value = null;
}

function handleImageLoad(event: Event): void {
  const target = event.target;
  if (target instanceof HTMLImageElement && target.naturalWidth > 0) {
    imageDimensions.value = {
      width: target.naturalWidth,
      height: target.naturalHeight,
    };
  }
}

async function copyContent(): Promise<void> {
  const action = copyAction.value;
  if (action === null) return;

  let ok = false;
  if (action === "text") {
    const text = copyableText.value;
    ok = text !== null && (await copyTextToClipboard(text));
  } else if (action === "image-rust") {
    // Rust first (native pasteboard), the blob the pane already holds second.
    ok = await copyWorkspaceImageToClipboard(
      props.rootPath,
      props.relPath,
      mediaUrl.value,
    );
  } else {
    ok = mediaUrl.value !== null && (await copyImageFromUrl(mediaUrl.value));
  }

  copied.value = ok;
  if (copyResetHandle !== null) window.clearTimeout(copyResetHandle);
  copyResetHandle = window.setTimeout(() => {
    copied.value = false;
    copyResetHandle = null;
  }, 1500);
}

/**
 * "Copy path" is always available: even a file too large to preview can be
 * named, and pasting its absolute path into another tool is the one action that
 * never depends on the content Rust could read.
 */
async function copyPath(): Promise<void> {
  const ok = await copyTextToClipboard(fullPath.value);
  pathCopied.value = ok;
  if (pathCopyResetHandle !== null) window.clearTimeout(pathCopyResetHandle);
  pathCopyResetHandle = window.setTimeout(() => {
    pathCopied.value = false;
    pathCopyResetHandle = null;
  }, 1500);
}

function handleReveal(): void {
  void revealFileInFileManager(fullPath.value).catch(() => {});
}

function handleOpenDocument(): void {
  if (!canOpenInDocument.value) return;
  openDocumentInDrawer(fullPath.value, null, enabledTools.value);
}

async function load(): Promise<void> {
  const id = (requestId += 1);
  loading.value = true;
  loadError.value = null;
  preview.value = null;
  imageDimensions.value = null;
  zoomActual.value = false;
  releaseMedia();

  // Default HTML to Raw (code) and everything else with rich view to Rendered.
  const ext = extensionOf(props.relPath);
  viewMode.value = ext === "html" || ext === "htm" ? "raw" : "rendered";

  try {
    const answer = await fsReadPreview(props.rootPath, props.relPath);
    if (disposed || id !== requestId) return;
    preview.value = answer;
    if (
      answer.kind === "image" ||
      answer.kind === "pdf" ||
      answer.kind === "audio" ||
      answer.kind === "video"
    ) {
      const bytes = await fsReadPreviewBytes(props.rootPath, props.relPath);
      if (disposed || id !== requestId) return;
      const mime = answer.mime ?? "application/octet-stream";
      mediaUrl.value = URL.createObjectURL(new Blob([bytes], { type: mime }));
    }
  } catch (error) {
    if (disposed || id !== requestId) return;
    loadError.value = commandErrorMessage(error);
  } finally {
    if (!disposed && id === requestId) loading.value = false;
  }
}

watch(() => [props.rootPath, props.relPath], load);
onMounted(load);
onBeforeUnmount(() => {
  disposed = true;
  releaseMedia();
  if (copyResetHandle !== null) window.clearTimeout(copyResetHandle);
  if (pathCopyResetHandle !== null) window.clearTimeout(pathCopyResetHandle);
});
</script>

<template>
  <section class="flex min-h-0 flex-1 flex-col border-t bg-background" aria-live="polite">
    <!-- Header: file identity, type badge, size/dimensions and preview controls. -->
    <div class="flex shrink-0 items-center gap-1.5 border-b px-2 py-1.5">
      <span class="min-w-0 flex-1 truncate text-xs font-medium" :title="relPath">
        {{ relPath }}
      </span>
      <span
        v-if="languageLabel"
        class="hidden shrink-0 rounded bg-muted px-1.5 py-0.5 text-[10px] font-medium text-muted-foreground sm:inline-block"
      >
        {{ languageLabel }}
      </span>
      <span
        v-if="imageDimensions"
        class="hidden shrink-0 font-mono text-[10px] text-muted-foreground sm:inline-block"
      >
        {{ imageDimensions.width }}×{{ imageDimensions.height }}
      </span>
      <span
        v-if="preview"
        class="shrink-0 text-[11px] tabular-nums text-muted-foreground"
      >{{ formatBytes(preview.sizeBytes) }}</span>

      <!-- Rendered / Raw toggle for rich formats -->
      <div
        v-if="hasModeToggle"
        class="inline-flex shrink-0 items-center rounded-md border border-border bg-muted/40 p-0.5"
      >
        <button
          type="button"
          class="inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-[10px] font-medium transition-colors"
          :class="
            viewMode === 'rendered'
              ? 'bg-background text-foreground shadow-xs'
              : 'text-muted-foreground hover:text-foreground'
          "
          @click="viewMode = 'rendered'"
        >
          <EyeIcon class="size-3" aria-hidden="true" />
          {{ t("tools.preview.rendered") }}
        </button>
        <button
          type="button"
          class="inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-[10px] font-medium transition-colors"
          :class="
            viewMode === 'raw'
              ? 'bg-background text-foreground shadow-xs'
              : 'text-muted-foreground hover:text-foreground'
          "
          @click="viewMode = 'raw'"
        >
          <CodeIcon class="size-3" aria-hidden="true" />
          {{ preview?.kind === "pdf" ? t("tools.preview.text") : t("tools.preview.raw") }}
        </button>
      </div>

      <!-- Open Markdown in Document editor -->
      <Button
        v-if="canOpenInDocument"
        variant="ghost"
        size="icon-xs"
        class="shrink-0"
        :aria-label="t('tools.preview.openDocument')"
        :title="t('tools.preview.openDocument')"
        @click="handleOpenDocument"
      >
        <BookOpenIcon />
      </Button>

      <!-- Image fit / actual size toggle -->
      <Button
        v-if="preview?.kind === 'image' && (!isSvgImage || viewMode === 'rendered')"
        variant="ghost"
        size="icon-xs"
        class="shrink-0"
        :aria-label="zoomActual ? t('tools.preview.zoomFit') : t('tools.preview.zoomActual')"
        :title="zoomActual ? t('tools.preview.zoomFit') : t('tools.preview.zoomActual')"
        @click="zoomActual = !zoomActual"
      >
        <ZoomOutIcon v-if="zoomActual" />
        <ZoomInIcon v-else />
      </Button>

      <!-- Word wrap toggle for code/text -->
      <Button
        v-if="showingCodeView"
        variant="ghost"
        size="icon-xs"
        class="shrink-0"
        :class="wrapLines ? 'bg-muted text-foreground' : ''"
        :aria-label="t('tools.preview.wrap')"
        :title="t('tools.preview.wrap')"
        :aria-pressed="wrapLines"
        @click="wrapLines = !wrapLines"
      >
        <WrapTextIcon />
      </Button>

      <!-- Copy content, or the image itself when the preview is a picture.
           Hidden when there is nothing to copy, so the control never lies. -->
      <Button
        v-if="copyAction !== null"
        variant="ghost"
        size="icon-xs"
        class="shrink-0"
        :aria-label="copied ? copyDoneLabel : copyLabel"
        :title="copied ? copyDoneLabel : copyLabel"
        @click="void copyContent()"
      >
        <CheckIcon v-if="copied" class="text-success" />
        <CopyIcon v-else />
      </Button>

      <!-- Copy path: always available, whatever the preview could read. -->
      <Button
        variant="ghost"
        size="icon-xs"
        class="shrink-0"
        :aria-label="pathCopied ? t('tools.preview.pathCopied') : t('tools.preview.copyPath')"
        :title="pathCopied ? t('tools.preview.pathCopied') : t('tools.preview.copyPath')"
        @click="void copyPath()"
      >
        <CheckIcon v-if="pathCopied" class="text-success" />
        <Link2Icon v-else />
      </Button>

      <!-- Reveal in system file manager -->
      <Button
        variant="ghost"
        size="icon-xs"
        class="shrink-0"
        :aria-label="t('tools.preview.reveal')"
        :title="t('tools.preview.reveal')"
        @click="handleReveal"
      >
        <ExternalLinkIcon />
      </Button>

      <!-- Expand / restore split height -->
      <Button
        variant="ghost"
        size="icon-xs"
        class="shrink-0"
        :aria-label="expanded ? t('tools.preview.restore') : t('tools.preview.expand')"
        :title="expanded ? t('tools.preview.restore') : t('tools.preview.expand')"
        @click="emit('toggleExpand')"
      >
        <Minimize2Icon v-if="expanded" />
        <Maximize2Icon v-else />
      </Button>

      <Button
        variant="ghost"
        size="icon-xs"
        class="shrink-0"
        :aria-label="t('tools.preview.close')"
        :title="t('tools.preview.close')"
        @click="emit('close')"
      >
        <XIcon />
      </Button>
    </div>

    <div class="min-h-0 flex-1 overflow-auto">
      <p v-if="loading" class="p-3 text-xs text-muted-foreground">
        {{ t("common.loading") }}
      </p>

      <!-- Errors stay in the pane: the tree keeps its place behind them. -->
      <div v-else-if="loadError" class="flex flex-col items-start gap-2 p-3">
        <p class="text-xs text-destructive">{{ loadError }}</p>
        <Button variant="outline" size="xs" @click="load">
          {{ t("tools.files.retry") }}
        </Button>
      </div>

      <template v-else-if="preview">
        <!-- ── TEXT / MARKDOWN / CSV / JSON / HTML / CODE ──────────────────── -->
        <template v-if="preview.kind === 'text'">
          <p v-if="textBody.content === ''" class="p-3 text-xs text-muted-foreground">
            {{ t("tools.preview.empty") }}
          </p>
          <template v-else>
            <p
              v-if="textBody.truncated"
              class="border-b bg-muted/30 px-3 py-1.5 text-xs text-warning"
            >
              {{
                preview.truncated
                  ? t("tools.preview.truncatedBytes", { size: formatBytes(preview.sizeBytes) })
                  : t("tools.preview.truncated", { count: MAX_TEXT_CHARS })
              }}
            </p>

            <!-- Markdown rendered -->
            <div
              v-if="textSubMode === 'markdown' && viewMode === 'rendered'"
              class="p-4 text-sm leading-relaxed text-foreground"
            >
              <AssistantText :text="textBody.content" />
            </div>

            <!-- CSV / TSV rendered table -->
            <div
              v-else-if="
                (textSubMode === 'csv' || textSubMode === 'tsv') &&
                viewMode === 'rendered' &&
                csvTable.headers.length > 0
              "
              class="flex flex-col"
            >
              <p
                v-if="csvTable.truncated"
                class="border-b bg-muted/30 px-3 py-1 text-[11px] text-muted-foreground"
              >
                {{
                  t("tools.preview.csvRows", {
                    shown: csvTable.rows.length,
                    total: csvTable.totalRows,
                  })
                }}
              </p>
              <div class="overflow-auto">
                <table class="w-full border-collapse text-xs">
                  <thead class="sticky top-0 bg-muted">
                    <tr class="border-b border-border">
                      <th
                        class="w-10 border-r border-border px-2 py-1.5 text-right font-mono text-[10px] font-medium text-muted-foreground"
                      >
                        #
                      </th>
                      <th
                        v-for="(header, hIdx) in csvTable.headers"
                        :key="hIdx"
                        class="border-r border-border px-2.5 py-1.5 text-left font-semibold text-foreground last:border-r-0"
                      >
                        {{ header }}
                      </th>
                    </tr>
                  </thead>
                  <tbody>
                    <tr
                      v-for="(row, rIdx) in csvTable.rows"
                      :key="rIdx"
                      class="border-b border-border/60 odd:bg-transparent even:bg-muted/20"
                    >
                      <td
                        class="border-r border-border/60 px-2 py-1 text-right font-mono text-[10px] tabular-nums text-muted-foreground"
                      >
                        {{ rIdx + 1 }}
                      </td>
                      <td
                        v-for="(cell, cIdx) in row"
                        :key="cIdx"
                        class="max-w-[24rem] truncate border-r border-border/60 px-2.5 py-1 align-top text-foreground last:border-r-0"
                        :title="cell"
                      >
                        {{ cell }}
                      </td>
                    </tr>
                  </tbody>
                </table>
              </div>
            </div>

            <!-- Sandboxed HTML preview (no scripts allowed) -->
            <iframe
              v-else-if="textSubMode === 'html' && viewMode === 'rendered'"
              sandbox=""
              :srcdoc="textBody.content"
              :title="t('tools.preview.htmlTitle', { path: relPath })"
              class="h-full min-h-[24rem] w-full border-0 bg-background"
            />

            <!-- Code / JSON / Raw text with line numbers & semantic highlighting -->
            <div v-else-if="shouldHighlightLines" class="py-2 font-mono text-xs leading-5">
              <div
                v-for="(tokens, lineIdx) in highlightedLines"
                :key="lineIdx"
                class="flex hover:bg-muted/30"
              >
                <span
                  class="w-11 shrink-0 select-none pr-3 text-right text-[11px] tabular-nums text-muted-foreground/70"
                  aria-hidden="true"
                >
                  {{ lineIdx + 1 }}
                </span>
                <span
                  class="min-w-0 flex-1 pr-3"
                  :class="wrapLines ? 'whitespace-pre-wrap break-words' : 'whitespace-pre'"
                ><template v-if="tokens.length === 0">&nbsp;</template><span
                    v-for="(token, tIdx) in tokens"
                    :key="tIdx"
                    :class="tokenClass(token.kind)"
                  >{{ token.text }}</span></span>
              </div>
            </div>

            <!-- Large or plain text fallback -->
            <pre
              v-else
              class="m-0 p-3 font-mono text-xs leading-5 text-foreground"
              :class="wrapLines ? 'whitespace-pre-wrap break-words' : 'whitespace-pre'"
            >{{ codeSourceText }}</pre>
          </template>
        </template>

        <!-- ── IMAGES (and SVG source toggle) ─────────────────────────────── -->
        <template v-else-if="preview.kind === 'image'">
          <div
            v-if="isSvgImage && viewMode === 'raw'"
            class="py-2 font-mono text-xs leading-5"
          >
            <div
              v-for="(tokens, lineIdx) in highlightedLines"
              :key="lineIdx"
              class="flex hover:bg-muted/30"
            >
              <span
                class="w-11 shrink-0 select-none pr-3 text-right text-[11px] tabular-nums text-muted-foreground/70"
                aria-hidden="true"
              >
                {{ lineIdx + 1 }}
              </span>
              <span
                class="min-w-0 flex-1 pr-3"
                :class="wrapLines ? 'whitespace-pre-wrap break-words' : 'whitespace-pre'"
              ><template v-if="tokens.length === 0">&nbsp;</template><span
                  v-for="(token, tIdx) in tokens"
                  :key="tIdx"
                  :class="tokenClass(token.kind)"
                >{{ token.text }}</span></span>
            </div>
          </div>
          <div
            v-else
            class="flex min-h-full items-center justify-center bg-muted/20 p-4"
            :class="zoomActual ? 'items-start justify-start' : ''"
          >
            <img
              v-if="mediaUrl"
              :src="mediaUrl"
              :alt="t('tools.preview.imageAlt', { path: relPath })"
              :data-copy-workspace="isSvgImage ? undefined : rootPath"
              :data-copy-rel-path="isSvgImage ? undefined : relPath"
              :class="
                zoomActual
                  ? 'max-w-none rounded border border-border/50'
                  : 'max-h-full max-w-full rounded border border-border/50 object-contain'
              "
              @load="handleImageLoad"
            />
            <span v-else class="flex items-center gap-2 text-xs text-muted-foreground">
              <ImageIcon class="size-4" aria-hidden="true" />
              {{ t("common.loading") }}
            </span>
          </div>
        </template>

        <!-- ── PDF (native blob iframe + extracted text mode) ─────────────── -->
        <template v-else-if="preview.kind === 'pdf'">
          <div
            v-if="viewMode === 'raw' && preview.content"
            class="p-3"
          >
            <pre class="m-0 whitespace-pre-wrap break-words font-mono text-xs leading-5 text-foreground">{{ preview.content }}</pre>
          </div>
          <iframe
            v-else-if="mediaUrl"
            :src="mediaUrl"
            :title="t('tools.preview.pdfTitle', { path: relPath })"
            class="h-full min-h-[28rem] w-full border-0 bg-muted/20"
          />
          <div v-else-if="preview.content" class="p-3">
            <pre class="m-0 whitespace-pre-wrap break-words font-mono text-xs leading-5 text-foreground">{{ preview.content }}</pre>
          </div>
          <p v-else class="p-3 text-xs text-muted-foreground">
            {{ t("common.loading") }}
          </p>
        </template>

        <!-- ── AUDIO ──────────────────────────────────────────────────────── -->
        <div
          v-else-if="preview.kind === 'audio'"
          class="flex h-full flex-col items-center justify-center gap-3 p-6"
        >
          <FileAudioIcon class="size-8 text-muted-foreground" aria-hidden="true" />
          <div class="text-center">
            <p class="text-xs font-medium text-foreground">{{ relPath.split('/').pop() }}</p>
            <p class="mt-0.5 text-[11px] text-muted-foreground">
              {{ preview.mime }} · {{ formatBytes(preview.sizeBytes) }}
            </p>
          </div>
          <audio
            v-if="mediaUrl"
            controls
            :src="mediaUrl"
            class="w-full max-w-sm"
          />
          <p v-else class="text-xs text-muted-foreground">{{ t("common.loading") }}</p>
        </div>

        <!-- ── VIDEO ──────────────────────────────────────────────────────── -->
        <div
          v-else-if="preview.kind === 'video'"
          class="flex h-full items-center justify-center bg-muted/20 p-3"
        >
          <video
            v-if="mediaUrl"
            controls
            :src="mediaUrl"
            class="max-h-full max-w-full rounded-md border border-border"
          />
          <span v-else class="flex items-center gap-2 text-xs text-muted-foreground">
            <FileVideoIcon class="size-4" aria-hidden="true" />
            {{ t("common.loading") }}
          </span>
        </div>

        <!-- ── OFFICE DOCUMENTS (DOCX / XLSX / PPTX / ODT / RTF) ─────────── -->
        <div v-else-if="preview.kind === 'document'" class="flex flex-col">
          <div class="flex items-center gap-1.5 border-b bg-muted/30 px-3 py-1.5 text-[11px] text-muted-foreground">
            <FileTextIcon class="size-3.5 shrink-0" aria-hidden="true" />
            <span>{{ t("tools.preview.documentNote") }}</span>
            <span v-if="preview.truncated" class="text-warning">
              · {{ t("tools.preview.truncatedBytes", { size: formatBytes(preview.sizeBytes) }) }}
            </span>
          </div>
          <div class="p-4 text-sm leading-relaxed text-foreground">
            <AssistantText :text="preview.content ?? ''" />
          </div>
        </div>

        <!-- ── ARCHIVES (ZIP / JAR / WHL / TAR / TGZ) ────────────────────── -->
        <div v-else-if="preview.kind === 'archive'" class="flex flex-col">
          <div class="flex items-center gap-1.5 border-b bg-muted/30 px-3 py-1.5 text-[11px] text-muted-foreground">
            <ArchiveIcon class="size-3.5 shrink-0" aria-hidden="true" />
            <span>
              {{
                preview.truncated
                  ? t("tools.preview.archiveTruncated", { count: archiveEntries.length })
                  : t("tools.preview.archiveEntries", { count: archiveEntries.length })
              }}
            </span>
          </div>
          <p v-if="archiveEntries.length === 0" class="p-3 text-xs text-muted-foreground">
            {{ t("tools.preview.archiveEmpty") }}
          </p>
          <div v-else class="divide-y divide-border/50">
            <div
              v-for="entry in archiveEntries"
              :key="entry.name"
              class="flex items-center gap-2 px-3 py-1 text-xs hover:bg-muted/30"
            >
              <FolderIcon
                v-if="entry.isDir"
                class="size-3.5 shrink-0 text-muted-foreground"
                aria-hidden="true"
              />
              <FileTextIcon
                v-else
                class="size-3.5 shrink-0 text-muted-foreground"
                aria-hidden="true"
              />
              <span class="min-w-0 flex-1 truncate font-mono text-[11px]" :title="entry.name">
                {{ entry.name }}
              </span>
              <span
                v-if="!entry.isDir && entry.sizeBytes > 0"
                class="shrink-0 font-mono text-[11px] tabular-nums text-muted-foreground"
              >
                {{ formatBytes(entry.sizeBytes) }}
              </span>
            </div>
          </div>
        </div>

        <!-- ── SQLITE DATABASES ───────────────────────────────────────────── -->
        <div v-else-if="preview.kind === 'database'" class="flex flex-col">
          <div class="flex items-center gap-1.5 border-b bg-muted/30 px-3 py-1.5 text-[11px] text-muted-foreground">
            <DatabaseIcon class="size-3.5 shrink-0" aria-hidden="true" />
            <span>{{ t("tools.preview.databaseTables", { count: databaseTables.length }) }}</span>
          </div>
          <p v-if="databaseTables.length === 0" class="p-3 text-xs text-muted-foreground">
            {{ t("tools.preview.databaseEmpty") }}
          </p>
          <div v-else class="flex flex-col gap-2.5 p-3">
            <div
              v-for="table in databaseTables"
              :key="table.name"
              class="rounded-md border border-border bg-card/50 p-2.5"
            >
              <div class="flex items-center justify-between gap-2">
                <span class="truncate font-mono text-xs font-semibold text-foreground">
                  {{ table.name }}
                </span>
                <span class="shrink-0 text-[11px] text-muted-foreground">
                  <template v-if="table.rowCount !== null">
                    {{ t("tools.preview.databaseRows", { count: table.rowCount }) }}
                  </template>
                  <template v-else>{{ table.kind }}</template>
                </span>
              </div>
              <div v-if="table.columns.length > 0" class="mt-2 flex flex-wrap gap-1">
                <span
                  v-for="col in table.columns"
                  :key="col.name"
                  class="inline-flex items-center gap-1 rounded bg-muted px-1.5 py-0.5 font-mono text-[10px]"
                >
                  <span :class="col.pk ? 'font-semibold text-primary' : 'text-foreground'">
                    {{ col.name }}
                  </span>
                  <span v-if="col.type" class="text-muted-foreground">{{ col.type }}</span>
                </span>
              </div>
            </div>
          </div>
        </div>

        <!-- ── TOO LARGE ──────────────────────────────────────────────────── -->
        <div
          v-else-if="preview.kind === 'too_large'"
          class="flex flex-col items-start gap-2.5 p-4"
        >
          <p class="text-xs text-muted-foreground">
            {{ t("tools.preview.tooLarge", { size: formatBytes(preview.sizeBytes) }) }}
          </p>
          <p v-if="preview.mime" class="font-mono text-[11px] text-muted-foreground">
            {{ preview.mime }}
          </p>
          <Button variant="outline" size="xs" @click="handleReveal">
            <ExternalLinkIcon class="size-3" />
            {{ t("tools.preview.reveal") }}
          </Button>
        </div>

        <!-- ── BINARY FALLBACK WITH METADATA & HEX HEADER ─────────────────── -->
        <div v-else class="flex flex-col gap-3 p-3">
          <div class="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-muted/30 px-3 py-2">
            <div class="min-w-0">
              <p class="text-xs font-medium text-foreground">
                {{
                  preview.content
                    ? t("tools.preview.binary")
                    : t("tools.preview.binaryNoHeader")
                }}
              </p>
              <p class="mt-0.5 font-mono text-[11px] text-muted-foreground">
                {{ preview.mime ?? "application/octet-stream" }} · {{ formatBytes(preview.sizeBytes) }}
              </p>
            </div>
            <Button variant="outline" size="xs" @click="handleReveal">
              <ExternalLinkIcon class="size-3" />
              {{ t("tools.preview.reveal") }}
            </Button>
          </div>
          <div v-if="preview.content" class="flex flex-col gap-1">
            <span class="text-[10px] font-medium tracking-wider text-muted-foreground uppercase">
              {{ t("tools.preview.hexHeader") }}
            </span>
            <pre
              class="m-0 overflow-x-auto rounded-md border border-border bg-muted/20 p-2.5 font-mono text-[11px] leading-4 text-muted-foreground"
            >{{ preview.content }}</pre>
          </div>
        </div>
      </template>
    </div>
  </section>
</template>
