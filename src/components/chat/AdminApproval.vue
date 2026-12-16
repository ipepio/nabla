<script setup lang="ts">
// Approval is a boolean, never a password. Keep the system authentication
// surface separate; the composer only shows the request and its exact command.
import { onMounted, ref, useId } from "vue";
import { LockKeyholeIcon, ShieldCheckIcon } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";

const props = defineProps<{
  command: string;
  busy: boolean;
  position: number;
  total: number;
  maxWidth?: number;
}>();
const emit = defineEmits<{ allow: []; cancel: []; next: []; previous: [] }>();
const root = ref<HTMLElement | null>(null);
const id = useId();

// A keystroke meant for the previous composer must not authorize anything.
// Preserve native button activation and Tab access to both choices.
onMounted(() => root.value?.focus({ preventScroll: true }));
function keydown(event: KeyboardEvent) {
  if (event.key === "Escape") {
    event.preventDefault();
    if (!props.busy) emit("cancel");
  } else if (event.key === "Tab" && props.total > 1) {
    const buttons = root.value?.querySelectorAll("button");
    const atEdge = event.shiftKey
      ? event.target === root.value || event.target === buttons?.[0]
      : event.target === buttons?.[1];
    if (atEdge) {
      event.preventDefault();
      if (event.shiftKey) emit("previous");
      else emit("next");
    }
  }
}
</script>

<template>
  <section
    ref="root"
    :style="{ maxWidth: maxWidth ? `${maxWidth}px` : undefined }"
    :aria-labelledby="id"
    :aria-describedby="`${id}-command ${id}-hint`"
    tabindex="-1"
    class="nabla-enter mx-auto w-full min-w-0 overflow-hidden rounded-2xl border border-border bg-card text-card-foreground shadow-sm outline-none focus-visible:border-ring/60"
    @keydown="keydown"
  >
    <div class="flex items-center gap-3 px-4 pt-3.5">
      <span class="flex size-9 shrink-0 items-center justify-center rounded-xl bg-primary/10 text-primary">
        <ShieldCheckIcon class="size-5" aria-hidden="true" />
      </span>
      <div class="min-w-0 flex-1">
        <h3 :id="id" class="text-sm font-semibold">{{ t("chat.admin.title") }}</h3>
        <p class="mt-0.5 text-xs text-muted-foreground">{{ t("chat.admin.review") }}</p>
      </div>
      <span v-if="total > 1" class="text-xs tabular-nums text-muted-foreground">{{ position }} / {{ total }}</span>
    </div>
    <pre
      :id="`${id}-command`"
      dir="ltr"
      tabindex="0"
      class="mx-4 my-3 max-h-32 overflow-auto rounded-lg border border-border bg-background px-3 py-2.5 font-mono text-xs leading-relaxed whitespace-pre-wrap text-foreground [overflow-wrap:anywhere]"
    ><code>{{ command }}</code></pre>
    <div class="flex flex-wrap items-center justify-end gap-3 border-t border-border bg-secondary/40 px-4 py-3">
      <p :id="`${id}-hint`" class="flex min-w-0 flex-1 basis-52 items-start gap-1.5 text-xs leading-relaxed text-muted-foreground">
        <LockKeyholeIcon class="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
        {{ t("chat.admin.systemHint") }}
      </p>
      <div class="flex flex-wrap justify-end gap-2">
        <Button type="button" size="sm" variant="outline" :disabled="busy" @click="emit('cancel')">
          {{ t("common.cancel") }}
        </Button>
        <Button type="button" size="sm" :disabled="busy" @click="emit('allow')">
          {{ t("chat.admin.allow") }}
        </Button>
      </div>
    </div>
  </section>
</template>
