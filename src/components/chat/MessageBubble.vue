<script setup lang="ts">
// One line of dialogue (spec S2 of `session-lifecycle.md`): user turns are
// right-aligned bubbles with a timestamp and a copy control; assistant turns are
// full-width prose, so streamed deltas read like a document rather than a chat
// log.
//
// An assistant turn's text goes through `AssistantText`, which turns fenced code
// into copyable blocks without a markdown dependency. Its reasoning and its tool
// activity are no longer part of this component: they belong to the turn's
// disclosure (`ToolSummary` inside `TurnGroup`), where they are folded per step
// instead of per message.
//
// A USER TURN IS ALWAYS PLAIN TEXT (S5 of `chat-artifact-previews.md`): Mermaid is
// an assistant-only preview in v1, so the human's message is never re-parsed as
// Markdown. The artifact CARDS still render on both sides — they read the text
// without rewriting it, and a human who pastes a workspace path gets the same
// useful card the agent does.
import { computed, ref, shallowRef, watch } from "vue";
import { CheckIcon, CopyIcon, Loader2Icon, SquareIcon, Volume2Icon } from "@lucide/vue";
import ArtifactPreviews from "@/components/chat/ArtifactPreviews.vue";
import AssistantText from "@/components/chat/AssistantText.vue";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import type { TranscriptImage } from "@/lib/transcript-images";
import type { ResponseMetrics } from "@/lib/session-store";
import { speakText, speakingError, speakingKey, speakingLoading } from "@/lib/voice-player";
import { imageDataUrl } from "@/components/chat/composer-images";

const props = defineProps<{
  role: "user" | "assistant";
  text: string;
  /** Human attachments, either live wire images or compacted binary copies. */
  images?: TranscriptImage[];
  /** `HH:MM`, user turns only. */
  at?: string;
  /** True while this assistant bubble is actively streaming. */
  streaming?: boolean;
  /** Per-response timing, tokens, speed, and cost (assistant turns). */
  metrics?: ResponseMetrics;
  /** User preference toggle (`settings.general.showResponseMetrics`). */
  showMetrics?: boolean;
}>();

// URLs exist only while this bubble is mounted. A switch, history window reset
// or replacement releases the URLs without discarding the underlying images.
const imageSources = shallowRef<string[]>([]);
watch(() => props.images, (images, _, cleanup) => {
  const urls: string[] = [];
  cleanup(() => urls.forEach((url) => URL.revokeObjectURL(url)));
  imageSources.value = (images ?? []).map((image) => {
    if (!(image instanceof Blob)) return imageDataUrl(image);
    const url = URL.createObjectURL(image);
    urls.push(url);
    return url;
  });
}, { immediate: true });

function formatMetricDuration(ms: number): string {
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const secs = ms / 1000;
  if (secs < 60) return `${secs.toFixed(1)}s`;
  const mins = Math.floor(secs / 60);
  const rem = Math.round(secs % 60);
  return `${mins}m ${rem}s`;
}

function formatMetricTokens(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}k`;
  return String(n);
}

function formatMetricCost(usd: number): string {
  if (usd < 0.01) return `$${usd.toFixed(4)}`;
  return `$${usd.toFixed(3)}`;
}

const metricsLine = computed<string | null>(() => {
  if (!props.showMetrics || props.streaming || !props.metrics) return null;
  const m = props.metrics;
  const parts: string[] = [];
  if (m.durationMs !== undefined) {
    parts.push(formatMetricDuration(m.durationMs));
  }
  if (m.tokensPerSecond !== undefined && m.tokensPerSecond > 0) {
    parts.push(`${m.tokensPerSecond.toFixed(1)} tok/s`);
  }
  if (m.totalTokens !== undefined && m.totalTokens > 0) {
    if (m.inputTokens !== undefined && m.outputTokens !== undefined) {
      parts.push(
        `${formatMetricTokens(m.totalTokens)} tok (${formatMetricTokens(m.inputTokens)} in / ${formatMetricTokens(m.outputTokens)} out)`,
      );
    } else {
      parts.push(`${formatMetricTokens(m.totalTokens)} tok`);
    }
  } else if (m.outputTokens !== undefined && m.outputTokens > 0) {
    parts.push(`${formatMetricTokens(m.outputTokens)} out`);
  }
  if (m.costUsd !== undefined && m.costUsd > 0) {
    parts.push(formatMetricCost(m.costUsd));
  }
  return parts.length > 0 ? parts.join(" · ") : null;
});

const metricsTooltip = computed<string>(() => {
  const m = props.metrics;
  if (!m) return "";
  const lines: string[] = [];
  if (m.durationMs !== undefined) lines.push(`Duration: ${formatMetricDuration(m.durationMs)}`);
  if (m.ttftMs !== undefined) lines.push(`First token: ${formatMetricDuration(m.ttftMs)}`);
  if (m.tokensPerSecond !== undefined) lines.push(`Speed: ${m.tokensPerSecond.toFixed(1)} tok/s`);
  if (m.inputTokens !== undefined) lines.push(`Input: ${m.inputTokens.toLocaleString()} tok`);
  if (m.outputTokens !== undefined) lines.push(`Output: ${m.outputTokens.toLocaleString()} tok`);
  if (m.cacheReadTokens !== undefined && m.cacheReadTokens > 0) {
    lines.push(`Cache read: ${m.cacheReadTokens.toLocaleString()} tok`);
  }
  if (m.reasoningTokens !== undefined && m.reasoningTokens > 0) {
    lines.push(`Reasoning: ${m.reasoningTokens.toLocaleString()} tok`);
  }
  if (m.totalTokens !== undefined) lines.push(`Total: ${m.totalTokens.toLocaleString()} tok`);
  if (m.costUsd !== undefined && m.costUsd > 0) lines.push(`Cost: ${formatMetricCost(m.costUsd)}`);
  return lines.join("\n");
});

const copied = ref(false);
let resetHandle: number | null = null;
const bubbleSpeechKey = `msg-${Math.random().toString(36).slice(2, 10)}`;
const lastTriedThis = ref(false);
const isSpeakingThis = computed(() => speakingKey.value === bubbleSpeechKey);
const isLoadingThis = computed(
  () => isSpeakingThis.value && speakingLoading.value,
);

function toggleSpeak() {
  lastTriedThis.value = true;
  void speakText(bubbleSpeechKey, props.text);
}

async function copyText() {
  try {
    await navigator.clipboard.writeText(props.text);
    copied.value = true;
    if (resetHandle !== null) window.clearTimeout(resetHandle);
    resetHandle = window.setTimeout(() => {
      copied.value = false;
      resetHandle = null;
    }, 1500);
  } catch {
    // A denied clipboard write leaves the control in its idle state; there is
    // no toast layer yet to report it.
    copied.value = false;
  }
}
</script>

<template>
  <div v-if="role === 'user'" class="nabla-enter flex flex-col items-end gap-1">
    <div
      class="max-w-[80%] rounded-2xl rounded-br-sm border border-border bg-secondary px-4 py-2.5 text-[13px] leading-relaxed whitespace-pre-wrap text-secondary-foreground"
    >
      <div
        v-if="imageSources.length"
        class="mb-2 flex flex-wrap gap-1.5"
        :aria-label="t('chat.message.attachedImages')"
      >
        <img
          v-for="(source, index) in imageSources"
          :key="index"
          :src="source"
          loading="lazy"
          decoding="async"
          :alt="t('chat.message.imageAlt', { index: index + 1 })"
          class="max-h-48 max-w-48 rounded-md border border-border object-contain"
        />
      </div>
      {{ text }}
    </div>
    <ArtifactPreviews :text="text" :streaming="streaming" />
    <div class="flex items-center gap-1 font-mono text-[10px] text-muted-foreground">
      <span v-if="at">{{ at }}</span>
      <Button
        variant="ghost"
        size="icon-xs"
        class="text-muted-foreground hover:text-foreground"
        :aria-label="t('message.copy')"
        @click="copyText"
      >
        <CheckIcon v-if="copied" class="text-primary" />
        <CopyIcon v-else />
      </Button>
    </div>
  </div>

  <div v-else class="group/assistant-msg nabla-enter flex flex-col gap-1.5 text-[13px] leading-relaxed text-foreground">
    <AssistantText v-if="text !== ''" :text="text" chat-mermaid />
    <ArtifactPreviews :text="text" :streaming="streaming" />
    <div
      v-if="text !== ''"
      class="flex flex-wrap items-center gap-x-2 gap-y-1"
    >
      <div
        class="flex items-center gap-1 transition-opacity"
        :class="
          isSpeakingThis
            ? 'opacity-100'
            : 'opacity-0 group-hover/assistant-msg:opacity-100 focus-within:opacity-100'
        "
      >
        <Button
          variant="ghost"
          size="icon-xs"
          class="text-muted-foreground hover:text-foreground"
          :class="isSpeakingThis ? 'text-primary' : ''"
          :aria-label="isSpeakingThis ? t('message.stopListening') : t('message.listen')"
          :title="
            speakingError && isSpeakingThis
              ? speakingError
              : isSpeakingThis
                ? t('message.stopListening')
                : t('message.listen')
          "
          @click="toggleSpeak"
        >
          <Loader2Icon v-if="isLoadingThis" class="size-3.5 animate-spin" />
          <SquareIcon v-else-if="isSpeakingThis" class="size-3 fill-current" />
          <Volume2Icon v-else class="size-3.5" />
        </Button>
        <Button
          variant="ghost"
          size="icon-xs"
          class="text-muted-foreground hover:text-foreground"
          :aria-label="t('message.copy')"
          :title="t('message.copy')"
          @click="copyText"
        >
          <CheckIcon v-if="copied" class="size-3.5 text-primary" />
          <CopyIcon v-else class="size-3.5" />
        </Button>
        <span
          v-if="speakingError && (isSpeakingThis || lastTriedThis)"
          class="ml-1 truncate text-[11px] text-destructive"
        >
          {{ speakingError }}
        </span>
      </div>
      <span
        v-if="metricsLine"
        class="font-mono text-[10px] tabular-nums text-muted-foreground/80"
        :title="metricsTooltip"
      >
        {{ metricsLine }}
      </span>
    </div>
  </div>
</template>
