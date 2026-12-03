<script setup lang="ts">
// The Browser pane's internal tab strip: one or more page tabs the human drives,
// plus one tab per popup any page opened (`odd/tasks/drawer-responsiveness-oauth.md`, S3/L3).
//
// PRESENTATION ONLY. The tab model lives in `browser-tabs.ts` and is pinned by
// `tests/browser-tabs.test.ts`. This component draws the strip and emits the
// three intents it supports: select a tab, close a tab, or open a new tab.
import { GlobeIcon, PlusIcon, XIcon } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import type { BrowserTabStripItem } from "./browser-tabs";

withDefaults(
  defineProps<{
    /** The tabs in draw order, already resolved to what the strip shows. */
    items: BrowserTabStripItem[];
    /** Disable the `+` button while a new view is being created or at the view cap. */
    canAdd?: boolean;
  }>(),
  { canAdd: true },
);

const emit = defineEmits<{
  /** Draw this tab: the pane places its view on the body rect and shows it. */
  select: [id: string];
  /** Close this tab (popup, or any page tab while at least one other survives). */
  close: [id: string];
  /** Open a new blank page tab inside the Browser pane. */
  newTab: [];
}>();
</script>

<template>
  <div
    class="flex shrink-0 items-center gap-1 border-b border-border bg-secondary/30 px-1.5 py-1"
    role="tablist"
  >
    <div class="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto">
      <div
        v-for="item in items"
        :key="item.id"
        class="group/btab flex min-w-0 shrink-0 items-center overflow-hidden rounded-md border transition-colors"
        :class="
          item.active
            ? 'border-border bg-background text-foreground shadow-2xs'
            : 'border-transparent bg-transparent text-muted-foreground hover:bg-secondary/70 hover:text-foreground'
        "
        @mousedown.middle.prevent
        @auxclick.middle="item.closable && emit('close', item.id)"
      >
        <button
          type="button"
          role="tab"
          class="flex max-w-44 items-center gap-1.5 truncate py-0.5 pl-2 text-xs outline-hidden focus-visible:ring-1 focus-visible:ring-ring"
          :class="[
            item.closable ? 'pr-1' : 'pr-2',
            item.active ? 'font-medium text-foreground' : 'text-muted-foreground',
          ]"
          :aria-selected="item.active"
          :title="item.label"
          @click="emit('select', item.id)"
        >
          <GlobeIcon
            class="size-3 shrink-0 opacity-65"
            aria-hidden="true"
          />
          <span class="truncate">{{ item.label }}</span>
        </button>
        <Button
          v-if="item.closable"
          variant="ghost"
          size="icon-xs"
          class="me-0.5 size-5 shrink-0 opacity-50 group-hover/btab:opacity-100"
          :class="item.active ? 'opacity-80' : ''"
          :aria-label="t('tools.tabs.close')"
          :title="t('tools.tabs.close')"
          @click.stop="emit('close', item.id)"
        >
          <XIcon />
        </Button>
      </div>
    </div>

    <Button
      variant="ghost"
      size="icon-xs"
      class="size-6 shrink-0 text-muted-foreground hover:bg-secondary hover:text-foreground"
      :disabled="!canAdd"
      :aria-label="t('tools.browser.newTab')"
      :title="t('tools.browser.newTab')"
      @click="emit('newTab')"
    >
      <PlusIcon />
    </Button>
  </div>
</template>
