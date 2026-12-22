<script setup lang="ts">
// Schedule editor and next-occurrences preview (phase 2). Emits a fresh object
// on every edit so props are never mutated, and guards preview calls against
// stale responses and unmount races.
import { computed, onBeforeUnmount, ref, watch } from "vue";
import { ClockIcon, RotateCcwIcon } from "@lucide/vue";
import SettingsSwitch from "@/components/settings/SettingsSwitch.vue";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { commandErrorMessage, previewSchedule } from "@/contracts/commands";
import type { TaskSchedule } from "@/contracts/types";
import { useTaskI18n } from "./task-copy";
import {
  MISSED_POLICIES,
  SCHEDULE_KINDS,
  defaultSchedule,
  detectLocalZone,
  formatEpochSeconds,
  type MissedPolicy,
  type ScheduleKind,
} from "./task-form";

const props = defineProps<{
  modelValue: TaskSchedule | null;
  disabled?: boolean;
}>();

const emit = defineEmits<{
  "update:modelValue": [value: TaskSchedule | null];
}>();

const { locale, t } = useTaskI18n();
const schedule = computed(() => props.modelValue);

const previewTimes = ref<number[]>([]);
const previewLoading = ref(false);
const previewError = ref<string | null>(null);

let previewTimer: ReturnType<typeof setTimeout> | null = null;
let previewSeq = 0;
let disposed = false;

function clearTimer(): void {
  if (previewTimer !== null) {
    clearTimeout(previewTimer);
    previewTimer = null;
  }
}

function toggleSchedule(enabled: boolean): void {
  emit("update:modelValue", enabled ? defaultSchedule() : null);
}

function patch(update: Partial<TaskSchedule>): void {
  if (!schedule.value) return;
  emit("update:modelValue", { ...schedule.value, ...update });
}

function handleStart(value: string | number): void {
  patch({ start: String(value).slice(0, 16) });
}

function handleEvery(value: string | number): void {
  const parsed = Number(value);
  patch({ every: Number.isFinite(parsed) ? Math.trunc(parsed) : 0 });
}

function isPreviewable(s: TaskSchedule): boolean {
  if (!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$/.test(s.start.trim().slice(0, 16))) return false;
  if (s.zone.trim() === "") return false;
  if (s.kind === "interval" && (!Number.isInteger(s.every) || s.every < 1)) return false;
  return true;
}

async function runPreview(target: TaskSchedule, seq: number): Promise<void> {
  previewLoading.value = true;
  previewError.value = null;
  try {
    const times = await previewSchedule({
      ...target,
      zone: target.zone.trim(),
      start: target.start.trim().slice(0, 16),
    });
    if (disposed || seq !== previewSeq) return;
    previewTimes.value = times.slice(0, 3);
  } catch (cause) {
    if (disposed || seq !== previewSeq) return;
    previewTimes.value = [];
    previewError.value = commandErrorMessage(cause);
  } finally {
    if (!disposed && seq === previewSeq) previewLoading.value = false;
  }
}

watch(
  () =>
    schedule.value
      ? `${schedule.value.kind}|${schedule.value.zone}|${schedule.value.start}|${schedule.value.every}|${schedule.value.missed}`
      : "",
  () => {
    clearTimer();
    previewSeq += 1;
    const current = schedule.value;
    if (!current || !isPreviewable(current)) {
      previewTimes.value = [];
      previewError.value = null;
      previewLoading.value = false;
      return;
    }
    const seq = previewSeq;
    const snapshot: TaskSchedule = { ...current };
    previewTimer = setTimeout(() => {
      previewTimer = null;
      void runPreview(snapshot, seq);
    }, 250);
  },
  { immediate: true },
);

onBeforeUnmount(() => {
  disposed = true;
  previewSeq += 1;
  clearTimer();
});
</script>

<template>
  <section class="space-y-3 rounded-lg border border-border bg-secondary/20 p-3">
    <div class="flex items-start justify-between gap-3">
      <div class="min-w-0">
        <p class="text-sm font-medium">{{ t("schedule.toggle") }}</p>
        <p class="text-xs text-muted-foreground">{{ t("schedule.toggleHint") }}</p>
      </div>
      <SettingsSwitch
        :label="t('schedule.toggle')"
        :checked="schedule !== null"
        :disabled="disabled"
        @update:checked="toggleSchedule"
      />
    </div>

    <div v-if="schedule" class="space-y-3 border-t border-border pt-3">
      <div class="grid gap-3 sm:grid-cols-2">
        <div class="space-y-1">
          <label class="text-xs font-medium" for="task-schedule-kind">
            {{ t("schedule.kind") }}
          </label>
          <Select
            :model-value="schedule.kind"
            :disabled="disabled"
            @update:model-value="patch({ kind: String($event) as ScheduleKind })"
          >
            <SelectTrigger id="task-schedule-kind" class="h-8 w-full text-xs">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem v-for="kind in SCHEDULE_KINDS" :key="kind" :value="kind">
                {{ t(`schedule.kind.${kind}`) }}
              </SelectItem>
            </SelectContent>
          </Select>
        </div>

        <div class="space-y-1">
          <label class="text-xs font-medium" for="task-schedule-start">
            {{ t("schedule.start") }}
          </label>
          <Input
            id="task-schedule-start"
            type="datetime-local"
            class="h-8 text-xs"
            :model-value="schedule.start"
            :disabled="disabled"
            @update:model-value="handleStart"
          />
        </div>
      </div>

      <div class="grid gap-3 sm:grid-cols-2">
        <div v-if="schedule.kind === 'interval'" class="space-y-1">
          <label class="text-xs font-medium" for="task-schedule-every">
            {{ t("schedule.every") }}
          </label>
          <Input
            id="task-schedule-every"
            type="number"
            min="1"
            step="1"
            class="h-8 text-xs"
            :model-value="schedule.every"
            :disabled="disabled"
            @update:model-value="handleEvery"
          />
        </div>

        <div class="space-y-1" :class="schedule.kind !== 'interval' ? 'sm:col-span-2' : ''">
          <label class="text-xs font-medium" for="task-schedule-zone">
            {{ t("schedule.zone") }}
          </label>
          <div class="flex items-center gap-1.5">
            <Input
              id="task-schedule-zone"
              type="text"
              autocomplete="off"
              spellcheck="false"
              class="h-8 flex-1 font-mono text-xs"
              :model-value="schedule.zone"
              :disabled="disabled"
              @update:model-value="patch({ zone: String($event) })"
            />
            <Button
              type="button"
              variant="outline"
              size="xs"
              class="h-8 shrink-0"
              :disabled="disabled"
              @click="patch({ zone: detectLocalZone() })"
            >
              <RotateCcwIcon class="size-3" aria-hidden="true" />
              {{ t("schedule.zoneLocal") }}
            </Button>
          </div>
        </div>
      </div>

      <div class="space-y-1">
        <label class="text-xs font-medium" for="task-schedule-missed">
          {{ t("schedule.missed") }}
        </label>
        <Select
          :model-value="schedule.missed"
          :disabled="disabled"
          @update:model-value="patch({ missed: String($event) as MissedPolicy })"
        >
          <SelectTrigger id="task-schedule-missed" class="h-8 w-full text-xs">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem v-for="policy in MISSED_POLICIES" :key="policy" :value="policy">
              {{ t(`schedule.missed.${policy}`) }}
            </SelectItem>
          </SelectContent>
        </Select>
        <p class="text-[11px] text-muted-foreground">
          {{ t(`schedule.missedHint.${schedule.missed}`) }}
        </p>
      </div>

      <div class="space-y-1.5 rounded-md border border-border bg-card px-2.5 py-2">
        <p class="flex items-center gap-1.5 text-[11px] font-medium text-muted-foreground">
          <ClockIcon class="size-3" aria-hidden="true" />
          {{ t("schedule.preview", { zone: schedule.zone || "UTC" }) }}
        </p>
        <p v-if="previewLoading" class="text-xs text-muted-foreground">
          {{ t("schedule.previewLoading") }}
        </p>
        <Alert v-else-if="previewError" variant="destructive" class="py-2">
          <AlertDescription class="text-xs">{{ previewError }}</AlertDescription>
        </Alert>
        <ul v-else-if="previewTimes.length > 0" class="space-y-0.5 text-xs tabular-nums">
          <li v-for="(sec, index) in previewTimes" :key="`${sec}-${index}`">
            {{ formatEpochSeconds(sec, locale, schedule.zone) }}
          </li>
        </ul>
        <p v-else class="text-xs text-muted-foreground">
          {{ t("schedule.previewEmpty") }}
        </p>
      </div>
    </div>
  </section>
</template>
