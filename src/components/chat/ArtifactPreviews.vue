<script setup lang="ts">
// The artifacts an answer mentions, as cards under it (S4 of
// `odd/tasks/chat-artifact-previews.md`).
//
// TWO RULES SHAPE THIS COMPONENT:
//
//  1. RUST IS THE ONLY WITNESS. A path in the text is a claim; `fsReadPreview` is
//     the answer. No card is drawn for a path that Rust does not report as a
//     previewable image or PDF, so a mention of a file that does not exist (or of
//     a directory, or of something too large) simply does not become a button the
//     human can press. SVG is excluded on purpose: Rust previews it, but in the
//     chat it would be a document that can carry script (v1, S4).
//  2. THE CACHE IS INCREMENTAL. An answer streams, so its text changes once per
//     delta while the artifacts it names stay the same. Verifying a path on every
//     delta would be a filesystem read per token; instead each verified path is
//     cached by `root + "\0" + relPath` while the text still mentions it. Failures
//     are NOT cached: a path that could not be read while the agent had not
//     written it yet must be retried on the next recompute.
//
// The blob URLs this component creates are its own to revoke: one is released
// when its path leaves the text, when the workspace changes, when the preference
// turns off, and on unmount. Nothing is drawn from a raw path, ever.
import { computed, inject, onBeforeUnmount, ref, watch, type Ref } from "vue";
import { FileTextIcon, ImageIcon } from "@lucide/vue";
import { fsReadPreview, fsReadPreviewBytes } from "@/contracts/commands";
import type { FsPreview } from "@/contracts/types";
import { t } from "@/lib/i18n";
import { showChatPreviews } from "@/lib/preferences";
import { createArtifactPathCache } from "./artifact-paths";

/**
 * The most cards one message shows. An answer that names fifty files is a report,
 * not a gallery: past this point the drawer's Files pane is the way to look.
 */
const PREVIEW_LIMIT = 6;

const props = defineProps<{ text: string; streaming?: boolean }>();

/** The active workspace, provided by `App.vue`; empty when none is selected. */
const root = inject<Ref<string>>("artifactRoot");
/** The click-to-open request, provided by `App.vue` (S3). */
const openArtifact = inject<(root: string, rel: string) => void>("openArtifact");
/**
 * The workspace as a plain value. It also travels on each `<img>`
 * (`data-copy-workspace`), so the context menu can copy the picture through the
 * native clipboard with the path Rust validated (S6).
 */
const rootPath = computed<string>(() => root?.value ?? "");

/** One verified artifact: an image with its own blob URL, or a PDF card. */
interface ImageArtifact {
  kind: "image";
  relativePath: string;
  displayName: string;
  /** The blob URL this component owns and must revoke. */
  url: string;
}

interface PdfArtifact {
  kind: "pdf";
  relativePath: string;
  displayName: string;
}

type Artifact = ImageArtifact | PdfArtifact;

/** Everything Rust confirmed, keyed by `root + "\0" + relPath`. */
const cache = new Map<string, Artifact>();
/** Keys with a read in flight, so one path never costs two requests. */
const pending = new Set<string>();
/** The cards drawn, in the answer's order (only verified entries appear). */
const artifacts = ref<Artifact[]>([]);
/** The key order the cards follow, i.e. the mention order of the current text. */
let order: string[] = [];
/** Bumped only when the request is cleared; a late answer for an old one is dropped. */
let generation = 0;
let disposed = false;

function keyOf(workspace: string, relPath: string): string {
  return workspace + "\u0000" + relPath;
}

/** The incremental parser for this bubble's streamed text. */
const artifactCache = createArtifactPathCache();

/** The mentions of the current text, resolved against the active workspace. */
const paths = computed<string[]>(() => {
  const workspace = root?.value ?? "";
  if (!showChatPreviews.value || workspace === "") return [];
  return artifactCache.pathsFor(props.text, workspace).slice(0, PREVIEW_LIMIT);
});

/**
 * What the component is being asked to show, as one comparable value. The watcher
 * below keys off this instead of the text: a streamed delta that adds prose but no
 * new path must not cancel the reads that are already running.
 */
const signature = computed<string>(() => {
  const workspace = root?.value ?? "";
  const list = paths.value;
  if (workspace === "" || list.length === 0) return "";
  return workspace + "\u0000" + list.join("\u0000");
});

function release(artifact: Artifact): void {
  if (artifact.kind === "image") URL.revokeObjectURL(artifact.url);
}

/** Redraws the cards from the cache, following the current mention order. */
function syncArtifacts(): void {
  const next: Artifact[] = [];
  for (const key of order) {
    const hit = cache.get(key);
    if (hit !== undefined) next.push(hit);
  }
  artifacts.value = next;
}

/**
 * Drops every verified artifact and releases the URLs it owned.
 *
 * It is also the ONLY thing that advances `generation`: a reconcile never does,
 * because the reads it has in flight are still valid for the new text. Advancing
 * the counter on every delta was a bug — a path whose read was already running
 * saw its answer discarded as "stale", and `pending` then kept it from ever being
 * requested again, so the card never appeared while the answer streamed.
 */
function clearAll(): void {
  generation += 1;
  for (const artifact of cache.values()) release(artifact);
  cache.clear();
  pending.clear();
  order = [];
  artifacts.value = [];
}

/**
 * Brings the cache in line with the current text: release what is no longer
 * mentioned, then start the reads that are missing. Called only when the signature
 * changes, so an in-flight read survives a delta that changes nothing.
 */
function reconcile(): void {
  const workspace = root?.value ?? "";
  const list = paths.value;
  const keys = list.map((relPath) => keyOf(workspace, relPath));
  order = keys;

  const keep = new Set(keys);
  for (const [key, artifact] of cache) {
    if (keep.has(key)) continue;
    cache.delete(key);
    release(artifact);
  }
  syncArtifacts();

  const current = generation;
  for (let i = 0; i < list.length; i += 1) {
    const key = keys[i];
    if (cache.has(key) || pending.has(key)) continue;
    pending.add(key);
    void verify(workspace, list[i], key, current);
  }
}

/**
 * Whether a read that started when `current` was the generation must be thrown
 * away: the component went away, the cards were cleared, or the text stopped
 * mentioning the path (which also covers a workspace switch, because the key
 * carries the workspace).
 */
function isStale(current: number, key: string): boolean {
  return disposed || current !== generation || !order.includes(key);
}

/**
 * Asks Rust about one path and caches the answer when it is previewable here.
 *
 * A refusal is silence, not a cache entry: a missing file during streaming is the
 * normal case (the agent writes it a moment later), so the next reconcile asks
 * again. The same rule covers a directory, a permission problem and a file past
 * the size limit — none of them is a card.
 */
async function verify(
  workspace: string,
  relPath: string,
  key: string,
  current: number,
): Promise<void> {
  const stale = () => isStale(current, key);
  try {
    const preview: FsPreview = await fsReadPreview(workspace, relPath);
    if (stale()) return;

    const artifact = await verifiedArtifact(workspace, relPath, preview, stale);
    if (artifact === null) return;
    if (stale()) {
      // A blob URL that was just built is ours to release, not a leak.
      release(artifact);
      return;
    }
    cache.set(key, artifact);
    syncArtifacts();
  } catch {
    // No card, and nothing remembered: see the function note.
  } finally {
    // A `clearAll()` emptied `pending` already; touching it now would delete the
    // entry a fresher read of the same path has just added.
    if (current === generation) pending.delete(key);
  }
}

/** The card for a confirmed preview, or `null` when the chat does not draw it. */
async function verifiedArtifact(
  workspace: string,
  relPath: string,
  preview: FsPreview,
  stale: () => boolean,
): Promise<Artifact | null> {
  const displayName = relPath.split("/").pop() ?? relPath;

  if (preview.kind === "image") {
    // No guessing: without the mime Rust reported there is nothing trustworthy to
    // hand the browser, and an SVG is a script-carrying document (v1, S4).
    const mime = preview.mime;
    if (mime === null || mime === "image/svg+xml") return null;
    const bytes = await fsReadPreviewBytes(workspace, relPath);
    if (stale()) return null;
    const url = URL.createObjectURL(new Blob([bytes], { type: mime }));
    return { kind: "image", relativePath: relPath, displayName, url };
  }

  if (preview.kind === "pdf") {
    // A PDF is drawn as a card, never inline: the drawer's FilePreview is where it
    // is read, and one click below opens it there (S3).
    return { kind: "pdf", relativePath: relPath, displayName };
  }

  return null;
}

watch(
  signature,
  (next) => {
    // Clearing is the only event that invalidates in-flight reads; a new path
    // arriving mid-stream must not (see `clearAll`).
    if (next === "") {
      clearAll();
      return;
    }
    reconcile();
  },
  { immediate: true },
);

// Retry paths that failed while the agent was still writing them once the turn
// settles (the signature itself does not change when a file finishes landing on
// disk).
watch(
  () => props.streaming,
  (isStreaming, wasStreaming) => {
    if (wasStreaming === true && !isStreaming && signature.value !== "") {
      reconcile();
    }
  },
);

onBeforeUnmount(() => {
  disposed = true;
  clearAll();
});

function handleOpen(relPath: string): void {
  const workspace = root?.value ?? "";
  if (workspace === "" || openArtifact === undefined) return;
  openArtifact(workspace, relPath);
}
</script>

<template>
  <section
    v-if="artifacts.length"
    class="flex flex-wrap gap-2"
    role="region"
    :aria-label="t('chat.artifacts.region')"
  >
    <button
      v-for="artifact in artifacts"
      :key="artifact.relativePath"
      type="button"
      class="flex w-32 flex-col overflow-hidden rounded-lg border border-border bg-card text-start transition-colors hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-hidden"
      :aria-label="t('chat.artifacts.open', { name: artifact.displayName })"
      @click="handleOpen(artifact.relativePath)"
    >
      <img
        v-if="artifact.kind === 'image'"
        :src="artifact.url"
        :alt="artifact.displayName"
        :data-copy-workspace="rootPath"
        :data-copy-rel-path="artifact.relativePath"
        class="h-20 w-full object-cover"
      />
      <span
        v-else
        class="flex h-20 w-full items-center justify-center bg-muted/40 text-muted-foreground"
      >
        <FileTextIcon class="size-6" aria-hidden="true" />
      </span>
      <span class="flex items-center gap-1 px-2 py-1.5">
        <ImageIcon
          v-if="artifact.kind === 'image'"
          class="size-3 shrink-0 text-muted-foreground"
          aria-hidden="true"
        />
        <FileTextIcon
          v-else
          class="size-3 shrink-0 text-muted-foreground"
          aria-hidden="true"
        />
        <span class="truncate text-[11px] text-foreground">
          {{ artifact.displayName }}
        </span>
      </span>
    </button>
  </section>
</template>
