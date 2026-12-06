<script setup lang="ts">
// One fenced code block of an assistant turn: a bordered surface with a header
// row (optional file path, language badge, and copy button), aligned line
// numbers for multi-line blocks, semantic syntax highlighting, and unified diff
// line accents — all built strictly on semantic CSS tokens (ADR 0009).
//
// The source arrives already extracted (`code-segments.ts`), so copying is exact:
// no fence markers, no language line, and no line numbers. While a stream has
// not closed its fence yet the block still renders and still copies.
import { computed, onUnmounted, ref } from "vue";
import { CheckIcon, Code2Icon, CopyIcon, TerminalIcon } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { requestOpenFileInDrawer } from "@/lib/open-file-request";
import { tokenizeCodeLine, type CodeToken, type CodeTokenKind } from "@/components/tools/file-preview";
import {
  extractFilePathCandidate,
  isOpenFileModifier,
} from "./file-links";
import {
  classifyDiffLine,
  isDiffBlock,
  resolveCodeMeta,
  type DiffLineKind,
} from "./code-block";

/** Above this line count, fall back to plain monospace for instant painting. */
const MAX_HIGHLIGHT_LINES = 800;

const props = defineProps<{
  /** The fence's language tag; `""` when it carried none. */
  language: string;
  /** Optional file path carried by the fence info string. */
  filename?: string;
  /** Exact block source, without fences or language line. */
  source: string;
}>();

const copied = ref(false);
let resetHandle: number | null = null;

const meta = computed(() => resolveCodeMeta(props.language, props.filename));
const filenameCandidate = computed(() =>
  props.filename ? extractFilePathCandidate(props.filename) : null,
);
const isMac =
  typeof navigator !== "undefined" &&
  /mac/i.test(navigator.platform || navigator.userAgent);
const openFileModLabel = isMac ? "⌘" : "Ctrl";
const headerTitle = computed(() => {
  if (props.filename) return props.filename;
  if (props.language !== "") return props.language;
  return t("chat.code.label");
});

function handleFilenameClick(event: MouseEvent): void {
  const candidate = filenameCandidate.value;
  if (candidate === null || !isOpenFileModifier(event)) return;
  event.preventDefault();
  event.stopPropagation();
  requestOpenFileInDrawer(candidate);
}
const showBadge = computed(
  () => Boolean(props.filename && meta.value.badge !== ""),
);

const lines = computed(() => props.source.split(/\r?\n/));
const diffMode = computed(() => isDiffBlock(props.language, lines.value));
const showLineNumbers = computed(() => lines.value.length > 1 || diffMode.value);
const highlightEnabled = computed(() => lines.value.length <= MAX_HIGHLIGHT_LINES);

/**
 * Per-block line tokenization cache so streaming a multi-hundred-line code
 * block only tokenizes the newly appended line(s) instead of re-tokenizing
 * lines 0..N on every 120 ms throttle tick.
 */
const lineTokenCache = new Map<string, CodeToken[]>();
const MAX_LINE_TOKEN_CACHE = 1600;

function cachedTokenizeLine(line: string, ext: string): CodeToken[] {
  const key = `${ext}\0${line}`;
  const hit = lineTokenCache.get(key);
  if (hit !== undefined) return hit;
  const tokens = tokenizeCodeLine(line, ext);
  if (lineTokenCache.size >= MAX_LINE_TOKEN_CACHE) {
    lineTokenCache.clear();
  }
  lineTokenCache.set(key, tokens);
  return tokens;
}

const renderedLines = computed(() => {
  if (!highlightEnabled.value) return [];
  const ext = meta.value.ext;
  return lines.value.map((line) => {
    const diffKind = classifyDiffLine(line, diffMode.value);
    const tokens =
      diffKind === "context" ? cachedTokenizeLine(line, ext) : [];
    return { line, diffKind, tokens };
  });
});

const gutterWidthCh = computed(() =>
  Math.max(2, String(lines.value.length).length),
);

function diffRowClass(kind: DiffLineKind): string {
  switch (kind) {
    case "add":
      return "bg-primary/[0.06] text-primary";
    case "remove":
      return "bg-destructive/[0.07] text-destructive";
    case "hunk":
      return "bg-tertiary/[0.06] text-tertiary";
    case "meta":
      return "text-muted-foreground font-medium";
    default:
      return "text-foreground/90";
  }
}

function tokenClass(kind: CodeTokenKind): string {
  switch (kind) {
    case "comment":
      return "text-muted-foreground italic";
    case "string":
      return "text-tertiary";
    case "keyword":
      return "text-primary/90 font-medium";
    case "number":
      return "text-warning";
    case "property":
      return "text-foreground font-medium";
    default:
      return "";
  }
}

async function copySource() {
  try {
    await navigator.clipboard.writeText(props.source);
    copied.value = true;
    if (resetHandle !== null) window.clearTimeout(resetHandle);
    resetHandle = window.setTimeout(() => {
      copied.value = false;
      resetHandle = null;
    }, 1500);
  } catch {
    copied.value = false;
  }
}

onUnmounted(() => {
  if (resetHandle !== null) window.clearTimeout(resetHandle);
  resetHandle = null;
});
</script>

<template>
  <div
    class="overflow-hidden rounded-xl border border-border bg-[color-mix(in_oklab,var(--background)_82%,var(--card))]"
  >
    <div
      class="flex min-h-8 items-center gap-2 border-b border-border bg-secondary/50 px-3 py-1"
    >
      <TerminalIcon
        v-if="meta.isShell || filename"
        class="size-3 shrink-0 text-muted-foreground"
        aria-hidden="true"
      />
      <Code2Icon
        v-else
        class="size-3 shrink-0 text-muted-foreground"
        aria-hidden="true"
      />
      <span
        class="min-w-0 truncate font-mono text-[11px] text-muted-foreground"
        :class="[
          filename ? '' : 'tracking-wider uppercase text-[10px] font-medium',
          filenameCandidate ? 'cursor-pointer transition-colors hover:text-primary' : '',
        ]"
        :title="
          filenameCandidate
            ? `${headerTitle} — ${t('chat.openFileHint', { mod: openFileModLabel })}`
            : headerTitle
        "
        @click="handleFilenameClick"
      >
        {{ headerTitle }}
      </span>
      <span
        v-if="showBadge"
        class="ms-auto shrink-0 font-mono text-[10px] font-medium tracking-wider text-muted-foreground uppercase"
      >
        {{ meta.badge }}
      </span>
      <Button
        variant="ghost"
        size="icon-xs"
        class="-mr-1 shrink-0 text-muted-foreground hover:text-foreground"
        :class="showBadge ? '' : 'ms-auto'"
        :aria-label="t('chat.code.copy')"
        @click="copySource"
      >
        <CheckIcon v-if="copied" class="text-primary" />
        <CopyIcon v-else />
      </Button>
    </div>

    <div
      v-if="highlightEnabled"
      class="overflow-x-auto py-2.5 font-mono text-xs leading-[1.65]"
    >
      <div
        v-for="(row, idx) in renderedLines"
        :key="idx"
        class="flex min-w-max px-3"
        :class="diffRowClass(row.diffKind)"
      >
        <span
          v-if="showLineNumbers"
          class="shrink-0 select-none pr-3 text-right text-[11px] tabular-nums text-muted-foreground/45"
          :style="{ minWidth: `${gutterWidthCh + 1}ch` }"
          aria-hidden="true"
        >
          {{ idx + 1 }}
        </span>
        <span class="whitespace-pre"><template v-if="row.diffKind !== 'context'">{{ row.line || "\u00A0" }}</template><template v-else-if="row.tokens.length === 0">&nbsp;</template><span
            v-for="(token, tIdx) in row.tokens"
            :key="tIdx"
            :class="tokenClass(token.kind)"
          >{{ token.text }}</span></span>
      </div>
    </div>

    <pre
      v-else
      class="overflow-x-auto p-3 font-mono text-xs leading-[1.65] text-foreground/90"
    ><code>{{ source }}</code></pre>
  </div>
</template>
