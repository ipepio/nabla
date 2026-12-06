<script lang="ts">
// ONE MERMAID FOR THE WHOLE CHAT (S5 of `odd/tasks/chat-artifact-previews.md`).
//
// The library is heavy and its `initialize` is global state, so both live at
// module scope, shared by every preview in every message:
//
//  - `loadMermaid` remembers the dynamic import, so ten diagrams cost one chunk
//    fetch and one evaluation, not ten — and it forgets a FAILED fetch, so the
//    next preview retries instead of inheriting the failure forever;
//  - `configureTheme` re-initializes only when the resolved theme actually
//    changes, so flipping Nabla from dark to light re-themes the diagrams once
//    instead of once per mounted preview (and a no-op flip costs nothing);
//  - `enqueueRender` runs one render at a time, because `initialize` and `render`
//    are global state inside the library: two previews mounting together, or a
//    theme flip during a render, would otherwise interleave in there.
//
// `securityLevel: "strict"` plus `htmlLabels: false` is the second of the three
// defences described in `mermaid-policy.ts`: the policy decides whether a diagram
// may be drawn at all, Mermaid refuses to interpret HTML inside it, and the result
// is painted as an `<img>`, where script cannot run.
type MermaidModule = typeof import("mermaid").default;

/** The shared import, once it has landed. */
let mermaidModule: MermaidModule | null = null;
/** The shared import in flight, so concurrent previews wait on one fetch. */
let mermaidLoader: Promise<MermaidModule> | null = null;
/** The theme the singleton was last initialized with, or `null` before any call. */
let configuredTheme: "dark" | "default" | null = null;
/**
 * One id per diagram, for the whole app. Mermaid writes the id into the SVG it
 * returns, so two mounts in the same millisecond must not share one: a counter is
 * monotonic, a timestamp is not.
 */
let nextDiagramSeq = 0;
/**
 * Runs one render at a time. `mermaid.initialize` and `mermaid.render` share global
 * state inside the library, so two diagrams mounting together (or a theme flip
 * while another render is in flight) would interleave inside it. Serializing the
 * pair is what makes those races impossible instead of unlikely.
 */
let renderQueue: Promise<unknown> = Promise.resolve();

function loadMermaid(): Promise<MermaidModule> {
  if (mermaidModule !== null) return Promise.resolve(mermaidModule);
  if (mermaidLoader === null) {
    mermaidLoader = import("mermaid")
      .then((module) => {
        mermaidModule = module.default;
        return module.default;
      })
      // A failed chunk fetch must not be remembered: the next preview retries it
      // (a transient offline start would otherwise leave the chat diagramless for
      // the whole session).
      .catch((cause: unknown) => {
        mermaidLoader = null;
        throw cause;
      });
  }
  return mermaidLoader;
}

/**
 * Appends `task` to the render queue and answers its own result.
 *
 * The queue is kept alive whatever a task does: `run` is used as both the success
 * and the failure handler of the previous step, so a rejected render is delivered
 * to the caller that awaits it and the next render still starts.
 */
function enqueueRender<T>(task: () => Promise<T>): Promise<T> {
  const run = (): Promise<T> => task();
  const next = renderQueue.then(run, run);
  renderQueue = next.then(
    () => undefined,
    () => undefined,
  );
  return next;
}

/**
 * Initializes the singleton for `dark` and answers it. Idempotent: the same theme
 * twice is one initialization, which matters because every preview asks on mount
 * and on every theme flip.
 */
async function configureMermaid(dark: boolean): Promise<MermaidModule> {
  const module = await loadMermaid();
  const next = dark ? "dark" : "default";
  if (configuredTheme !== next) {
    module.initialize({
      startOnLoad: false,
      securityLevel: "strict",
      htmlLabels: false,
      flowchart: { htmlLabels: false },
      suppressErrorRendering: true,
      theme: next,
    });
    configuredTheme = next;
  }
  return module;
}
</script>

<script setup lang="ts">
// A closed Mermaid fence, drawn as a diagram or read as its source.
//
// The diagram is an SVG string the library produced from model-written text. It is
// never injected as markup: it becomes a blob URL on an `<img>`, which is a
// document the browser will not script and will not let reach this page. That is
// why there is no `v-html` here even though the SVG is "ours".
//
// Every await is followed by a staleness check: a diagram that finished streaming
// two edits ago must not paint over the current one, and a blob URL created by
// such a render is revoked instead of leaked.
import { onBeforeUnmount, onMounted, ref, watch } from "vue";
import CodeBlock from "@/components/chat/CodeBlock.vue";
import { Button } from "@/components/ui/button";
import { useAppearance } from "@/lib/appearance";
import { t } from "@/lib/i18n";

const props = defineProps<{
  /** The diagram source, exactly as the fenced block held it. */
  source: string;
}>();

const { isDark } = useAppearance();

const blobUrl = ref<string | null>(null);
const error = ref(false);
const view = ref<"diagram" | "code">("diagram");

/** Identifies the render in flight; a later render invalidates the earlier one. */
let renderId = 0;
let activeBlobUrl: string | null = null;
let disposed = false;

/** Releases the URL this component is drawing, if any. */
function cleanup(): void {
  if (activeBlobUrl !== null) {
    URL.revokeObjectURL(activeBlobUrl);
    activeBlobUrl = null;
  }
  blobUrl.value = null;
}

async function render(options?: { resetView?: boolean }): Promise<void> {
  const currentId = (renderId += 1);
  cleanup();
  error.value = false;
  // Only a NEW source returns to the diagram. A theme flip must leave the human
  // where they were: switching to light mode while reading the source is not a
  // request to see the picture.
  if (options?.resetView === true) view.value = "diagram";

  try {
    const svg = await enqueueRender(async () => {
      if (disposed || currentId !== renderId) return "";
      const module = await configureMermaid(isDark.value);
      if (disposed || currentId !== renderId) return "";
      const uid = `nabla-mermaid-${(nextDiagramSeq += 1)}`;
      const result = await module.render(uid, props.source);
      return result.svg;
    });
    if (disposed || currentId !== renderId || svg === "") return;

    const url = URL.createObjectURL(new Blob([svg], { type: "image/svg+xml" }));
    // The render may have been superseded between the creation and here: the blob
    // is never drawn, so it is ours to revoke.
    if (disposed || currentId !== renderId) {
      URL.revokeObjectURL(url);
      return;
    }

    activeBlobUrl = url;
    blobUrl.value = url;
  } catch {
    if (disposed || currentId !== renderId) return;
    // A source Mermaid cannot draw is shown as the code the human pasted, which is
    // still useful and never a blank card.
    error.value = true;
    view.value = "code";
  }
}

onMounted(() => {
  void render({ resetView: true });
});

watch(
  () => props.source,
  () => {
    void render({ resetView: true });
  },
);

// Re-render on a theme flip, unless the diagram already failed: a source that
// Mermaid rejects will be rejected again, and retrying on every switch would only
// replay the failure.
watch(isDark, () => {
  if (error.value) return;
  void render({ resetView: false });
});

onBeforeUnmount(() => {
  disposed = true;
  renderId += 1;
  cleanup();
});
</script>

<template>
  <div class="flex flex-col gap-2">
    <!-- Two independent view switches, not tabs: nothing is hidden from the
         accessibility tree, and `aria-pressed` says exactly which one is on. -->
    <div
      v-if="!error"
      class="inline-flex w-fit items-center rounded-md border border-border bg-muted/40 p-0.5"
      role="group"
      :aria-label="t('chat.mermaid.viewGroup')"
    >
      <Button
        type="button"
        variant="ghost"
        size="xs"
        :aria-pressed="view === 'diagram'"
        :class="
          view === 'diagram'
            ? 'bg-background text-foreground shadow-xs'
            : 'text-muted-foreground hover:text-foreground'
        "
        @click="view = 'diagram'"
      >
        {{ t("chat.mermaid.diagram") }}
      </Button>
      <Button
        type="button"
        variant="ghost"
        size="xs"
        :aria-pressed="view === 'code'"
        :class="
          view === 'code'
            ? 'bg-background text-foreground shadow-xs'
            : 'text-muted-foreground hover:text-foreground'
        "
        @click="view = 'code'"
      >
        {{ t("chat.mermaid.code") }}
      </Button>
    </div>

    <template v-if="error">
      <CodeBlock language="mermaid" :source="source" />
    </template>
    <template v-else>
      <div
        v-show="view === 'diagram'"
        class="overflow-x-auto rounded-lg border border-border bg-card p-3"
      >
        <img
          v-if="blobUrl"
          :src="blobUrl"
          :alt="t('chat.mermaid.alt')"
          class="h-auto max-w-full"
        />
        <p v-else class="text-xs text-muted-foreground">
          {{ t("chat.mermaid.rendering") }}
        </p>
      </div>
      <div v-if="view === 'code'">
        <CodeBlock language="mermaid" :source="source" />
      </div>
    </template>
  </div>
</template>
