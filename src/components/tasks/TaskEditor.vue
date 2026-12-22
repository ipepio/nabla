<script setup lang="ts">
// Task creation and editing dialog (phases 1–3). Enforces bounded timeout,
// restricted-access explanation and explicit review before enabling autorun.
import { computed, ref, watch } from "vue";
import TaskPermissions from "./TaskPermissions.vue";
import SettingsSwitch from "@/components/settings/SettingsSwitch.vue";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectLabel,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Textarea } from "@/components/ui/textarea";
import { commandErrorMessage, getSettings, saveTask } from "@/contracts/commands";
import type { TaskDefinition, TaskDraft, TaskSchedule, WorkspaceInfo } from "@/contracts/types";
import { THINKING_LEVELS } from "@/lib/preferences";
import { loadProviderModels, providerModels } from "@/lib/provider-models";
import TaskScheduleEditor from "./TaskSchedule.vue";
import TaskAutomation from "./TaskAutomation.vue";
import { useTaskI18n } from "./task-copy";
import {
  MAX_TIMEOUT_MINUTES,
  MAX_WAIT_MINUTES,
  MIN_TIMEOUT_MINUTES,
  TASK_MODES,
  cloneTaskDraft,
  defaultTaskDraft,
  hasTrigger,
  normalizeTaskDraft,
  requiresAutorunReview,
  validateTaskDraft,
  type TaskMode,
} from "./task-form";

const props = defineProps<{
  open: boolean;
  workspace: WorkspaceInfo;
  editing: TaskDefinition | null;
  initialDraft?: TaskDraft | null;
}>();

const emit = defineEmits<{
  "update:open": [open: boolean];
  saved: [definition: TaskDefinition];
}>();

const { t } = useTaskI18n();
const PAIR_SEP = "\u0000";
const NO_EFFORT = "__none";

const draft = ref<TaskDraft>(defaultTaskDraft());
const originalDraft = ref<TaskDraft | null>(null);
const reviewConfirmed = ref(false);
const saving = ref(false);
const saveError = ref<string | null>(null);
const attempted = ref(false);
let openSeq = 0;

const modelGroups = computed(() =>
  providerModels.value
    .filter((entry) => !entry.provider.startsWith("acp:"))
    .map((entry) => ({
      provider: entry.provider,
      name: entry.name.trim() === "" ? entry.provider : entry.name,
      options: entry.models
        .filter((m) => m.enabled && m.hidden !== true)
        .map((m) => ({
          value: `${entry.provider}${PAIR_SEP}${m.id}`,
          label: m.name.trim() === "" ? m.id : m.name,
        })),
    }))
    .filter((group) => group.options.length > 0),
);

const selectedModelPair = computed(() =>
  draft.value.provider && draft.value.model
    ? `${draft.value.provider}${PAIR_SEP}${draft.value.model}`
    : "",
);

const selectedPairUnknown = computed(() => {
  const pair = selectedModelPair.value;
  if (!pair) return false;
  return !modelGroups.value.some((g) => g.options.some((o) => o.value === pair));
});

const validationErrors = computed(() => validateTaskDraft(draft.value));
const needsReview = computed(() => requiresAutorunReview(draft.value, originalDraft.value));
const canSubmit = computed(
  () => !saving.value && (!needsReview.value || reviewConfirmed.value),
);

async function initForm(): Promise<void> {
  const seq = ++openSeq;
  saveError.value = null;
  reviewConfirmed.value = false;
  attempted.value = false;

  // An edit offered in chat can seed changed fields, but the original
  // revision and grant remain the comparison point for explicit review.
  const initial = props.initialDraft ?? props.editing?.draft;
  const seed = initial ? cloneTaskDraft(initial) : defaultTaskDraft();

  draft.value = seed;
  originalDraft.value = props.editing ? cloneTaskDraft(props.editing.draft) : null;
  void loadProviderModels();

  if (!seed.provider || !seed.model) {
    try {
      const settings = await getSettings();
      if (seq !== openSeq) return;
      if (!settings.provider?.startsWith('acp:')) {
        if (!draft.value.provider && settings.provider) draft.value.provider = settings.provider;
        if (!draft.value.model && settings.model) draft.value.model = settings.model;
      }
      if (draft.value.effort === null && !props.editing && !props.initialDraft && settings.thinkingLevel) {
        draft.value.effort = settings.thinkingLevel;
      }
    } catch {
      // Keep manual fields usable even if settings could not be read.
    }
  }
}

watch(
  () => props.open,
  (isOpen) => {
    if (isOpen) void initForm();
  },
  { immediate: true },
);

watch(
  draft,
  () => {
    reviewConfirmed.value = false;
  },
  { deep: true },
);

function handleModelSelect(value: string): void {
  const idx = value.indexOf(PAIR_SEP);
  if (idx === -1) return;
  draft.value.provider = value.slice(0, idx);
  draft.value.model = value.slice(idx + 1);
}

function handleScheduleUpdate(next: TaskSchedule | null): void {
  draft.value.schedule = next;
  if (next && draft.value.automation) {
    draft.value.automation = { ...draft.value.automation, watchFile: null, afterTaskId: null };
  }
  if (!hasTrigger(draft.value)) draft.value.automatic = false;
}

function handleTimeout(value: string | number): void {
  const parsed = Number(value);
  draft.value.timeoutMinutes = Number.isFinite(parsed) ? Math.trunc(parsed) : 0;
}

async function handleSubmit(): Promise<void> {
  attempted.value = true;
  if (!canSubmit.value || validationErrors.value.length > 0) return;
  saving.value = true;
  saveError.value = null;
  try {
    const normalized = normalizeTaskDraft(draft.value);
    const saved = await saveTask(
      props.workspace.id,
      props.editing?.id ?? null,
      props.editing?.revision ?? null,
      normalized,
    );
    emit("saved", saved);
    emit("update:open", false);
  } catch (cause) {
    saveError.value = commandErrorMessage(cause);
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <Dialog :open="open" @update:open="emit('update:open', $event)">
    <DialogContent class="flex max-h-[min(88vh,48rem)] flex-col gap-0 overflow-hidden p-0 sm:max-w-xl">
      <DialogHeader class="border-b border-border px-5 py-3.5">
        <DialogTitle class="text-sm font-semibold">
          {{ editing ? t("editor.editTitle") : t("editor.newTitle") }}
        </DialogTitle>
        <DialogDescription class="text-xs text-muted-foreground">
          {{ t("editor.subtitle", { workspace: workspace.name }) }}
        </DialogDescription>
      </DialogHeader>

      <form class="min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4" @submit.prevent="handleSubmit">
        <div class="space-y-1">
          <label class="text-xs font-medium" for="task-name">{{ t("editor.name") }}</label>
          <Input
            id="task-name"
            :model-value="draft.name"
            class="h-8 text-sm"
            :disabled="saving"
            :placeholder="t('editor.namePlaceholder')"
            @update:model-value="draft.name = String($event)"
          />
        </div>

        <div class="space-y-1">
          <label class="text-xs font-medium" for="task-instructions">{{ t("editor.instructions") }}</label>
          <Textarea
            id="task-instructions"
            :model-value="draft.instructions"
            rows="4"
            class="text-sm"
            :disabled="saving"
            :placeholder="t('editor.instructionsPlaceholder')"
            @update:model-value="draft.instructions = String($event)"
          />
        </div>

        <div class="grid gap-3 sm:grid-cols-2">
          <div class="space-y-1">
            <label class="text-xs font-medium" for="task-mode">{{ t("editor.mode") }}</label>
            <Select
              :model-value="draft.mode"
              :disabled="saving"
              @update:model-value="draft.mode = String($event) as TaskMode"
            >
              <SelectTrigger id="task-mode" class="h-8 w-full text-xs">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem v-for="mode in TASK_MODES" :key="mode" :value="mode">
                  {{ t(`mode.${mode}`) }}
                </SelectItem>
              </SelectContent>
            </Select>
            <p class="text-[11px] text-muted-foreground">{{ t(`mode.desc.${draft.mode}`) }}</p>
          </div>

          <div class="space-y-1">
            <label class="text-xs font-medium" for="task-effort">{{ t("editor.effort") }}</label>
            <Select
              :model-value="draft.effort ?? NO_EFFORT"
              :disabled="saving"
              @update:model-value="draft.effort = String($event) === NO_EFFORT ? null : String($event)"
            >
              <SelectTrigger id="task-effort" class="h-8 w-full text-xs">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem :value="NO_EFFORT">{{ t("editor.effortDefault") }}</SelectItem>
                <SelectItem v-for="level in THINKING_LEVELS" :key="level" :value="level">
                  {{ level }}
                </SelectItem>
              </SelectContent>
            </Select>
          </div>
        </div>

        <div v-if="modelGroups.length > 0" class="space-y-1">
          <label class="text-xs font-medium" for="task-model">{{ t("editor.model") }}</label>
          <Select
            :model-value="selectedModelPair"
            :disabled="saving"
            @update:model-value="handleModelSelect(String($event))"
          >
            <SelectTrigger id="task-model" class="h-8 w-full text-xs">
              <SelectValue :placeholder="t('editor.modelPlaceholder')" />
            </SelectTrigger>
            <SelectContent>
              <SelectItem v-if="selectedPairUnknown" :value="selectedModelPair">
                <span class="font-mono text-xs">{{ draft.provider }} / {{ draft.model }}</span>
              </SelectItem>
              <SelectGroup v-for="group in modelGroups" :key="group.provider">
                <SelectLabel>{{ group.name }}</SelectLabel>
                <SelectItem v-for="option in group.options" :key="option.value" :value="option.value">
                  {{ option.label }}
                </SelectItem>
              </SelectGroup>
            </SelectContent>
          </Select>
        </div>
        <div v-else class="grid gap-3 sm:grid-cols-2">
          <div class="space-y-1">
            <label class="text-xs font-medium" for="task-provider">{{ t("editor.provider") }}</label>
            <Input
              id="task-provider"
              :model-value="draft.provider"
              class="h-8 font-mono text-xs"
              :disabled="saving"
              @update:model-value="draft.provider = String($event)"
            />
          </div>
          <div class="space-y-1">
            <label class="text-xs font-medium" for="task-model-id">{{ t("editor.modelId") }}</label>
            <Input
              id="task-model-id"
              :model-value="draft.model"
              class="h-8 font-mono text-xs"
              :disabled="saving"
              @update:model-value="draft.model = String($event)"
            />
          </div>
        </div>

        <div class="grid gap-3 sm:grid-cols-2">
          <div class="space-y-1">
            <label class="text-xs font-medium" for="task-timeout">{{ t("editor.timeout") }}</label>
            <Input
              id="task-timeout"
              type="number"
              :min="MIN_TIMEOUT_MINUTES"
              :max="MAX_TIMEOUT_MINUTES"
              step="1"
              class="h-8 text-xs"
              :model-value="draft.timeoutMinutes"
              :disabled="saving"
              @update:model-value="handleTimeout"
            />
            <p class="text-[11px] text-muted-foreground">{{ t("editor.timeoutHint") }}</p>
          </div>

          <div class="space-y-1">
            <label class="text-xs font-medium" for="task-wait-timeout">{{ t('editor.waitTimeout') }}</label>
            <Input id="task-wait-timeout" type="number" :min="1" :max="MAX_WAIT_MINUTES" step="1"
              class="h-8 text-xs" :model-value="draft.waitTimeoutMinutes" :disabled="saving"
              @update:model-value="draft.waitTimeoutMinutes = Number($event)" />
            <p class="text-[11px] text-muted-foreground">{{ t('editor.waitTimeoutHint') }}</p>
          </div>
          <div class="space-y-1 sm:col-span-2">
            <label class="text-xs font-medium" for="task-required-file">{{ t("editor.requiredFile") }}</label>
            <Input
              id="task-required-file"
              class="h-8 font-mono text-xs"
              :model-value="draft.requiredFile ?? ''"
              :disabled="saving"
              :placeholder="t('editor.requiredFilePlaceholder')"
              @update:model-value="draft.requiredFile = String($event) === '' ? null : String($event)"
            />
            <p class="text-[11px] text-muted-foreground">{{ t("editor.requiredFileHint") }}</p>
          </div>
        </div>

        <TaskPermissions v-model="draft.access" :disabled="saving" />

        <TaskAutomation :model-value="draft.automation" :workspace-id="workspace.id"
          :task-id="editing?.id ?? null" :disabled="saving"
          @update:model-value="value => {
            draft.automation = value;
            if (value?.watchFile || value?.afterTaskId) draft.schedule = null;
            if (!hasTrigger(draft)) draft.automatic = false;
          }" />
        <TaskScheduleEditor
          :model-value="draft.schedule"
          :disabled="saving"
          @update:model-value="handleScheduleUpdate"
        />

        <div class="flex items-start justify-between gap-3 rounded-lg border border-border p-3">
          <div class="min-w-0">
            <p class="text-sm font-medium">{{ t("editor.automatic") }}</p>
            <p class="text-xs text-muted-foreground">{{ t("editor.automaticHint") }}</p>
          </div>
          <SettingsSwitch
            :label="t('editor.automatic')"
            :checked="draft.automatic"
            :disabled="saving || !hasTrigger(draft)"
            @update:checked="draft.automatic = $event"
          />
        </div>

        <div
          v-if="needsReview"
          class="space-y-2 rounded-lg border border-warning/50 bg-warning/10 p-3 text-xs"
        >
          <p class="font-semibold text-foreground">{{ t("editor.reviewTitle") }}</p>
          <ul class="space-y-0.5 text-muted-foreground">
            <li>{{ t("editor.reviewWorkspace", { name: workspace.name, path: workspace.path }) }}</li>
            <li>
              {{
                t("editor.reviewDetails", {
                  mode: t(`mode.${draft.mode}`),
                  model: `${draft.provider}/${draft.model}`,
                  timeout: draft.timeoutMinutes,
                  wait: draft.waitTimeoutMinutes,
                })
              }}
            </li>
            <li v-if="draft.schedule">
              {{
                t("editor.reviewSchedule", {
                  kind: t(`schedule.kind.${draft.schedule.kind}`),
                  start: draft.schedule.start,
                  zone: draft.schedule.zone,
                  missed: t(`schedule.missed.${draft.schedule.missed}`),
                })
              }}
            </li>
            <li v-if="draft.access" class="break-all font-medium">
              {{ t(`access.${draft.access.mode}`) }} · {{ t(`approval.${draft.access.approval}`) }}
              <span v-if="draft.access.mcpTools.length"> · MCP: {{ draft.access.mcpTools.join(', ') }}</span>
            </li>
            <li v-if="draft.automation" class="break-all font-mono">
              {{ draft.automation.inputFile }} {{ draft.automation.watchFile }} {{ draft.automation.afterTaskId }}
            </li>
            <li>
              {{
                draft.requiredFile?.trim()
                  ? t("editor.reviewFile", { file: draft.requiredFile.trim() })
                  : t("editor.reviewFileNone")
              }}
            </li>
          </ul>
          <label class="flex items-start gap-2 pt-1 text-foreground">
            <input
              v-model="reviewConfirmed"
              type="checkbox"
              class="mt-0.5 size-4 shrink-0 accent-primary"
              :disabled="saving"
            />
            <span>{{ t("editor.reviewConfirm") }}</span>
          </label>
        </div>

        <Alert v-if="attempted && validationErrors.length > 0" variant="destructive">
          <AlertDescription class="space-y-0.5 text-xs">
            <p v-for="code in validationErrors" :key="code">{{ t(`error.${code}`) }}</p>
          </AlertDescription>
        </Alert>

        <Alert v-if="saveError" variant="destructive">
          <AlertDescription class="text-xs">{{ saveError }}</AlertDescription>
        </Alert>

        <DialogFooter class="border-t border-border pt-3">
          <Button type="button" variant="ghost" size="sm" :disabled="saving" @click="emit('update:open', false)">
            {{ t("editor.cancel") }}
          </Button>
          <Button type="submit" size="sm" :disabled="!canSubmit">
            {{ saving ? t("editor.saving") : t("editor.save") }}
          </Button>
        </DialogFooter>
      </form>
    </DialogContent>
  </Dialog>
</template>
