<script setup lang="ts">
import { computed, useId } from "vue";
import { useI18n } from "@/lib/i18n";
import {
  compactionModel,
  contextOptions,
  nextPromptEnabled,
  nextPromptModel,
  predictiveTextEnabled,
  setNextPromptModel,
  setPredictiveText,
  preventiveCompaction,
  queueMessages,
  setCompactionModel,
  setPreventiveCompaction,
  setQueueMessages,
  setShowChatPreviews,
  setShowReasoning,
  setShowResponseMetrics,
  setShowToolDetails,
  showChatPreviews,
  showReasoning,
  showResponseMetrics,
  showToolDetails,
} from "@/lib/preferences";
import { compactionModelGroups, compactionModelValues } from "@/lib/compaction-model";
import { providerModels } from "@/lib/provider-models";
import SettingsSwitch from "./SettingsSwitch.vue";
import type { useSettingsForm } from "./use-settings-form";

const { t } = useI18n();
const props = defineProps<{ form: ReturnType<typeof useSettingsForm> }>();
const { saving, setNextPromptEnabled, setContextOption } = props.form;
const id = useId();

const modelGroups = computed(() => compactionModelGroups(providerModels.value));
const knownModels = computed(() => compactionModelValues(modelGroups.value));
const compactionModelUnknown = computed(
  () =>
    compactionModel.value !== null &&
    providerModels.value.length > 0 &&
    !knownModels.value.has(compactionModel.value),
);
const nextPromptModelUnknown = computed(
  () =>
    nextPromptModel.value !== null &&
    providerModels.value.length > 0 &&
    !knownModels.value.has(nextPromptModel.value),
);

function handleCompactionModel(event: Event) {
  const next = (event.target as HTMLSelectElement).value;
  void setCompactionModel(next === "" ? null : next);
}

function handleNextPromptModel(event: Event) {
  const next = (event.target as HTMLSelectElement).value;
  void setNextPromptModel(next === "" ? null : next);
}

// Keep the live refs, not a snapshot. AI suggestions still use the form's verified opt-in.
const rows = [
  { key: "showReasoning", checked: showReasoning, update: setShowReasoning },
  { key: "predictiveText", checked: predictiveTextEnabled, update: setPredictiveText },
  { key: "nextPrompt", checked: nextPromptEnabled, update: setNextPromptEnabled },
  { key: "showToolDetails", checked: showToolDetails, update: setShowToolDetails },
  { key: "showResponseMetrics", checked: showResponseMetrics, update: setShowResponseMetrics },
  { key: "showChatPreviews", checked: showChatPreviews, update: setShowChatPreviews },
  { key: "queueMessages", checked: queueMessages, update: setQueueMessages },
  { key: "preventiveCompaction", checked: preventiveCompaction, update: setPreventiveCompaction },
  ...(Object.keys(contextOptions) as (keyof typeof contextOptions)[]).map(key => ({
    key, checked: contextOptions[key], update: (next: boolean) => setContextOption(key, next),
  })),
] as const;
</script>

<template>
  <section class="space-y-3 rounded-xl border border-border bg-secondary/40 p-4">
    <div class="min-w-0">
      <h3 class="text-xs font-semibold text-foreground">
        {{ t("settings.general.chat") }}
      </h3>
      <p class="mt-0.5 text-[11px] text-muted-foreground">
        {{ t("settings.general.chat.description") }}
      </p>
    </div>

    <div class="divide-y divide-sidebar-border">
      <div
        v-for="row in rows"
        :key="row.key"
        class="flex items-start justify-between gap-4 py-2.5 first:pt-0 last:pb-0"
      >
        <div class="min-w-0">
          <label :for="`${id}-${row.key}`" class="block text-xs font-medium text-foreground">
            {{ t(`settings.general.${row.key}`) }}
          </label>
          <p :id="`${id}-${row.key}-hint`" class="mt-0.5 text-[11px] text-muted-foreground">
            {{ t(`settings.general.${row.key}.description`) }}
          </p>
        </div>
        <SettingsSwitch
          :id="`${id}-${row.key}`"
          class="mt-0.5"
          :label="t(`settings.general.${row.key}`)"
          :aria-describedby="`${id}-${row.key}-hint`"
          :checked="row.checked.value"
          :disabled="saving"
          @update:checked="void row.update($event)"
        />
      </div>
    </div>

    <div class="flex flex-wrap items-start justify-between gap-3 border-t border-sidebar-border pt-2.5">
      <div class="min-w-0">
        <label
          :for="`${id}-compaction-model`"
          class="block text-xs font-medium text-foreground"
        >
          {{ t("settings.general.compactionModel") }}
        </label>
        <p
          :id="`${id}-compaction-model-hint`"
          class="mt-0.5 text-[11px] text-muted-foreground"
        >
          {{ t("settings.general.compactionModel.description") }}
        </p>
        <p
          v-if="compactionModelUnknown"
          class="mt-0.5 text-[11px] text-warning"
        >
          {{ t("settings.general.compactionModel.unknown") }}
        </p>
      </div>
      <select
        :id="`${id}-compaction-model`"
        :value="compactionModel ?? ''"
        :aria-describedby="`${id}-compaction-model-hint`"
        :disabled="saving"
        class="h-8 min-w-[200px] max-w-64 rounded-lg border border-input bg-card px-2.5 text-xs font-medium text-foreground disabled:opacity-50"
        @change="handleCompactionModel"
      >
        <option value="">
          {{ t("settings.general.compactionModel.inherit") }}
        </option>
        <option v-if="compactionModelUnknown" :value="compactionModel ?? ''">
          {{ compactionModel }} · {{ t("settings.general.compactionModel.unavailable") }}
        </option>
        <optgroup v-for="group in modelGroups" :key="group.provider" :label="group.name">
          <option v-for="option in group.options" :key="option.value" :value="option.value">
            {{ option.label }}
          </option>
        </optgroup>
      </select>
    </div>

    <div class="flex flex-wrap items-start justify-between gap-3 border-t border-sidebar-border pt-2.5">
      <div class="min-w-0">
        <label
          :for="`${id}-next-prompt-model`"
          class="block text-xs font-medium text-foreground"
        >
          {{ t("settings.general.nextPromptModel") }}
        </label>
        <p
          :id="`${id}-next-prompt-model-hint`"
          class="mt-0.5 text-[11px] text-muted-foreground"
        >
          {{ t("settings.general.nextPromptModel.description") }}
        </p>
        <p
          v-if="nextPromptModelUnknown"
          class="mt-0.5 text-[11px] text-warning"
        >
          {{ t("settings.general.nextPromptModel.unknown") }}
        </p>
      </div>
      <select
        :id="`${id}-next-prompt-model`"
        :value="nextPromptModel ?? ''"
        :aria-describedby="`${id}-next-prompt-model-hint`"
        :disabled="saving"
        class="h-8 min-w-[200px] max-w-64 rounded-lg border border-input bg-card px-2.5 text-xs font-medium text-foreground disabled:opacity-50"
        @change="handleNextPromptModel"
      >
        <option value="">
          {{ t("settings.general.nextPromptModel.inherit") }}
        </option>
        <option v-if="nextPromptModelUnknown" :value="nextPromptModel ?? ''">
          {{ nextPromptModel }} · {{ t("settings.general.compactionModel.unavailable") }}
        </option>
        <optgroup v-for="group in modelGroups" :key="group.provider" :label="group.name">
          <option v-for="option in group.options" :key="option.value" :value="option.value">
            {{ option.label }}
          </option>
        </optgroup>
      </select>
    </div>
  </section>
</template>
