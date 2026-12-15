<script setup lang="ts">
import { computed } from "vue";
import { BellRingIcon } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { releaseNotesFor } from "@/lib/whats-new";
import { useI18n } from "@/lib/i18n";

const props = defineProps<{
  open: boolean;
  version: string;
}>();

const emit = defineEmits<{
  (e: "update:open", value: boolean): void;
  (e: "dismiss"): void;
}>();

const { locale, t } = useI18n();
const notes = computed(() => releaseNotesFor(props.version));
const lang = computed<"en" | "es">(() => (locale.value === "es" ? "es" : "en"));

function handleOpenChange(next: boolean): void {
  emit("update:open", next);
  if (!next) emit("dismiss");
}
</script>

<template>
  <Dialog :open="open" @update:open="handleOpenChange">
    <DialogContent v-if="notes" class="sm:max-w-xl">
      <DialogHeader>
        <DialogTitle class="flex items-center gap-2 text-base">
          <BellRingIcon class="size-4 text-primary" />
          {{ notes.title[lang] }}
        </DialogTitle>
        <DialogDescription>
          {{ notes.summary[lang] }}
          <span v-if="notes.date" class="mt-1 block font-mono text-[11px]">
            {{ notes.date }}
          </span>
        </DialogDescription>
      </DialogHeader>

      <div class="max-h-[55vh] space-y-4 overflow-y-auto pr-1">
        <section
          v-for="section in notes.sections"
          :key="section.id"
          :aria-labelledby="`whats-new-${section.id}`"
        >
          <h3
            :id="`whats-new-${section.id}`"
            class="mb-1.5 text-xs font-semibold tracking-wide text-foreground uppercase"
          >
            {{ section.title[lang] }}
          </h3>
          <ul class="list-disc space-y-1.5 pl-5 text-xs leading-relaxed text-muted-foreground">
            <li v-for="item in section.items[lang]" :key="item">
              {{ item }}
            </li>
          </ul>
        </section>
      </div>

      <DialogFooter>
        <Button type="button" size="sm" @click="handleOpenChange(false)">
          {{ t("whatsNew.gotIt") }}
        </Button>
      </DialogFooter>
    </DialogContent>
  </Dialog>
</template>
