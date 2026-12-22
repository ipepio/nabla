<script setup lang="ts">
// Opt-in advanced automation controls (phases 6.1–6.3): carried context,
// manual task memory reset, single input file, and exclusive file/predecessor
// triggers. Defers `listTasks` until the user opens `<details>`.
import { computed, onBeforeUnmount, ref, watch } from "vue";
import { ChevronRightIcon, RefreshCwIcon, RotateCcwIcon } from "@lucide/vue";
import SettingsSwitch from "@/components/settings/SettingsSwitch.vue";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Textarea } from "@/components/ui/textarea";
import { commandErrorMessage, listTasks } from "@/contracts/commands";
import type { TaskAutomation, TaskDefinition } from "@/contracts/types";
import { locale, type Locale } from "@/lib/i18n";

const props = defineProps<{
  modelValue: TaskAutomation | null;
  workspaceId: number;
  taskId: string | null;
  disabled?: boolean;
}>();

const emit = defineEmits<{
  "update:modelValue": [value: TaskAutomation | null];
}>();

type TriggerKind = "none" | "watch" | "after";

const MAX_MEMORY_CHARS = 4096;
const NO_PREDECESSOR = "__none";

const copy = {
  en: {
    summary: "Advanced automation (optional)",
    configured: "Configured",
    previousLabel: "Carry previous successful summary",
    previousHint: "Adds a bounded excerpt from this task's last completed run only. Treated as data.",
    memoryLabel: "Task-scoped memory",
    memoryPlaceholder: "Optional notes carried across runs of this task…",
    memoryHint: "Explicit user text only (max 4096 chars). Treated strictly as data, never permissions.",
    memoryReset: "Reset memory",
    inputFileLabel: "Input file (optional)",
    inputFilePlaceholder: "data/input.md",
    inputFileHint: "Single safe workspace-relative text file. No dotfiles, symlinks, or secrets.",
    triggerLabel: "Event trigger (replaces schedule)",
    triggerHint: "Configure at most one trigger: schedule, watched file, or predecessor task.",
    triggerNone: "None (manual or schedule)",
    triggerWatch: "Watch workspace file",
    triggerAfter: "After predecessor task completes",
    watchFileLabel: "Watched file",
    watchFilePlaceholder: "inbox/report.csv",
    watchFileHint: "Workspace-relative regular file. Debounced and rate-limited to 1 run/min.",
    afterLabel: "Predecessor task",
    afterPlaceholder: "Select a task in this workspace",
    afterNone: "None",
    afterLoading: "Loading workspace tasks…",
    afterEmpty: "No other tasks in this workspace yet.",
    afterRefresh: "Refresh tasks",
    afterHint: "Runs only when the selected predecessor completes (max 4 chained tasks, no cycles).",
  },
  es: {
    summary: "Automatización avanzada (opcional)",
    configured: "Configurado",
    previousLabel: "Incluir resumen del último éxito",
    previousHint: "Agrega un extracto acotado solo de la última ejecución completada. Se trata como datos.",
    memoryLabel: "Memoria de la tarea",
    memoryPlaceholder: "Notas opcionales para las próximas ejecuciones de esta tarea…",
    memoryHint: "Solo texto explícito (máx. 4096 caracteres). Se trata solo como datos, nunca permisos.",
    memoryReset: "Borrar memoria",
    inputFileLabel: "Archivo de entrada (opcional)",
    inputFilePlaceholder: "data/input.md",
    inputFileHint: "Un solo archivo de texto relativo al espacio. Sin archivos ocultos, enlaces ni secretos.",
    triggerLabel: "Disparador por evento (reemplaza horario)",
    triggerHint: "Configura como máximo un disparador: horario, archivo observado o tarea previa.",
    triggerNone: "Ninguno (manual u horario)",
    triggerWatch: "Observar archivo del espacio",
    triggerAfter: "Al completar tarea previa",
    watchFileLabel: "Archivo observado",
    watchFilePlaceholder: "inbox/report.csv",
    watchFileHint: "Archivo regular relativo al espacio. Con espera y límite de 1 ejecución/min.",
    afterLabel: "Tarea previa",
    afterPlaceholder: "Elegir una tarea de este espacio",
    afterNone: "Ninguna",
    afterLoading: "Cargando tareas del espacio…",
    afterEmpty: "Aún no hay otras tareas en este espacio.",
    afterRefresh: "Actualizar tareas",
    afterHint: "Se ejecuta solo si la tarea previa se completa (máx. 4 encadenadas, sin ciclos).",
  },
} as const;

type CopyKey = keyof typeof copy.en;
type ExactKeySet<A extends string, B extends string> = [A] extends [B]
  ? [B] extends [A]
    ? true
    : never
  : never;
const COPY_IN_SYNC: ExactKeySet<CopyKey, keyof typeof copy.es> = true;
void COPY_IN_SYNC;

function t(key: CopyKey): string {
  const lang: Locale = locale.value;
  return (copy[lang] ?? copy.en)[key];
}

const expanded = ref(false);
const definitions = ref<TaskDefinition[]>([]);
const loadingDefs = ref(false);
const loadError = ref<string | null>(null);
const selectedTrigger = ref<TriggerKind>(inferTrigger(props.modelValue));

let loadSeq = 0;
let loadedWorkspaceId: number | null = null;
let disposed = false;

function inferTrigger(value: TaskAutomation | null): TriggerKind {
  if (value?.watchFile) return "watch";
  if (value?.afterTaskId) return "after";
  return "none";
}

function emptyAutomation(): TaskAutomation {
  return {
    previous: false,
    memory: null,
    watchFile: null,
    afterTaskId: null,
    inputFile: null,
  };
}

const current = computed<TaskAutomation>(() => props.modelValue ?? emptyAutomation());

const hasConfig = computed<boolean>(() => {
  const v = props.modelValue;
  if (!v) return false;
  return (
    v.previous ||
    (v.memory !== null && v.memory !== "") ||
    (v.watchFile !== null && v.watchFile.trim() !== "") ||
    (v.afterTaskId !== null && v.afterTaskId.trim() !== "") ||
    (v.inputFile !== null && v.inputFile.trim() !== "")
  );
});

const predecessorOptions = computed(() =>
  definitions.value.filter((def) => def.id !== props.taskId),
);

const unknownPredecessor = computed(() => {
  const chosen = current.value.afterTaskId;
  if (!chosen) return false;
  return !predecessorOptions.value.some((def) => def.id === chosen);
});

function normalize(next: TaskAutomation): TaskAutomation | null {
  const memory = next.memory === null || next.memory === "" ? null : next.memory;
  const watchFile =
    next.watchFile === null || next.watchFile.trim() === "" ? null : next.watchFile;
  const afterTaskId =
    next.afterTaskId === null || next.afterTaskId.trim() === ""
      ? null
      : next.afterTaskId.trim();
  const inputFile =
    next.inputFile === null || next.inputFile.trim() === "" ? null : next.inputFile;
  if (!next.previous && memory === null && watchFile === null && afterTaskId === null && inputFile === null) {
    return null;
  }
  return { previous: next.previous, memory, watchFile, afterTaskId, inputFile };
}

function patch(update: Partial<TaskAutomation>): void {
  emit("update:modelValue", normalize({ ...current.value, ...update }));
}

function handleMemory(value: string): void {
  patch({ memory: value === "" ? null : value.slice(0, MAX_MEMORY_CHARS) });
}

function handleResetMemory(): void {
  patch({ memory: null });
}

function handleInputFile(value: string): void {
  patch({ inputFile: value === "" ? null : value });
}

function handleTriggerChange(raw: string): void {
  const mode: TriggerKind = raw === "watch" || raw === "after" ? raw : "none";
  selectedTrigger.value = mode;
  if (mode === "none") {
    patch({ watchFile: null, afterTaskId: null });
  } else if (mode === "watch") {
    patch({ afterTaskId: null });
  } else {
    patch({ watchFile: null });
    if (expanded.value && loadedWorkspaceId !== props.workspaceId && !loadingDefs.value) {
      void loadDefinitions();
    }
  }
}

function handleWatchFile(value: string): void {
  patch({ watchFile: value === "" ? null : value, afterTaskId: null });
}

function handleAfterTask(raw: string): void {
  patch({ afterTaskId: raw === NO_PREDECESSOR ? null : raw, watchFile: null });
}

async function loadDefinitions(): Promise<void> {
  const seq = ++loadSeq;
  const wsId = props.workspaceId;
  loadingDefs.value = true;
  loadError.value = null;
  try {
    const snapshot = await listTasks(wsId);
    if (disposed || seq !== loadSeq || props.workspaceId !== wsId) return;
    definitions.value = snapshot.definitions;
    loadedWorkspaceId = wsId;
  } catch (cause) {
    if (disposed || seq !== loadSeq || props.workspaceId !== wsId) return;
    loadError.value = commandErrorMessage(cause);
  } finally {
    if (!disposed && seq === loadSeq) loadingDefs.value = false;
  }
}

function handleToggle(event: Event): void {
  const isOpen = (event.target as HTMLDetailsElement | null)?.open ?? false;
  expanded.value = isOpen;
  if (isOpen && loadedWorkspaceId !== props.workspaceId && !loadingDefs.value) {
    void loadDefinitions();
  }
}

watch(
  () => [props.taskId, props.modelValue?.watchFile ?? null, props.modelValue?.afterTaskId ?? null] as const,
  ([nextId, nextWatch, nextAfter], [prevId]) => {
    if (nextWatch) selectedTrigger.value = "watch";
    else if (nextAfter) selectedTrigger.value = "after";
    else if (nextId !== prevId) selectedTrigger.value = "none";
  },
);

watch(
  () => props.workspaceId,
  () => {
    definitions.value = [];
    loadError.value = null;
    loadedWorkspaceId = null;
    loadSeq += 1;
    if (expanded.value) void loadDefinitions();
  },
);

onBeforeUnmount(() => {
  disposed = true;
  loadSeq += 1;
});
</script>

<template>
  <details
    class="rounded-lg border border-border bg-secondary/20"
    :open="expanded"
    @toggle="handleToggle"
  >
    <summary
      class="flex cursor-pointer list-none items-center justify-between gap-2 px-3 py-2.5 text-xs font-medium select-none"
    >
      <span class="flex items-center gap-1.5">
        <ChevronRightIcon
          class="size-3.5 text-muted-foreground transition-transform"
          :class="expanded ? 'rotate-90' : ''"
          aria-hidden="true"
        />
        {{ t("summary") }}
      </span>
      <Badge v-if="hasConfig" variant="secondary">{{ t("configured") }}</Badge>
    </summary>

    <div class="space-y-3 border-t border-border px-3 py-3">
      <div class="flex items-start justify-between gap-3">
        <div class="min-w-0">
          <p class="text-xs font-medium">{{ t("previousLabel") }}</p>
          <p class="text-[11px] text-muted-foreground">{{ t("previousHint") }}</p>
        </div>
        <SettingsSwitch
          :label="t('previousLabel')"
          :checked="current.previous"
          :disabled="disabled"
          @update:checked="patch({ previous: $event })"
        />
      </div>

      <div class="space-y-1">
        <div class="flex items-center justify-between gap-2">
          <label class="text-xs font-medium" for="task-auto-memory">
            {{ t("memoryLabel") }}
          </label>
          <Button
            type="button"
            variant="ghost"
            size="xs"
            class="h-6 px-2 text-[11px]"
            :disabled="disabled || !current.memory"
            @click="handleResetMemory"
          >
            <RotateCcwIcon class="size-3" aria-hidden="true" />
            {{ t("memoryReset") }}
          </Button>
        </div>
        <Textarea
          id="task-auto-memory"
          rows="2"
          :maxlength="MAX_MEMORY_CHARS"
          class="text-xs"
          :model-value="current.memory ?? ''"
          :disabled="disabled"
          :placeholder="t('memoryPlaceholder')"
          @update:model-value="handleMemory(String($event))"
        />
        <p class="text-[11px] text-muted-foreground">{{ t("memoryHint") }}</p>
      </div>

      <div class="space-y-1">
        <label class="text-xs font-medium" for="task-auto-input-file">
          {{ t("inputFileLabel") }}
        </label>
        <Input
          id="task-auto-input-file"
          class="h-8 font-mono text-xs"
          autocomplete="off"
          spellcheck="false"
          :model-value="current.inputFile ?? ''"
          :disabled="disabled"
          :placeholder="t('inputFilePlaceholder')"
          @update:model-value="handleInputFile(String($event))"
        />
        <p class="text-[11px] text-muted-foreground">{{ t("inputFileHint") }}</p>
      </div>

      <div class="space-y-2 border-t border-border pt-3">
        <div class="space-y-1">
          <label class="text-xs font-medium" for="task-auto-trigger">
            {{ t("triggerLabel") }}
          </label>
          <Select
            :model-value="selectedTrigger"
            :disabled="disabled"
            @update:model-value="handleTriggerChange(String($event))"
          >
            <SelectTrigger id="task-auto-trigger" class="h-8 w-full text-xs">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="none">{{ t("triggerNone") }}</SelectItem>
              <SelectItem value="watch">{{ t("triggerWatch") }}</SelectItem>
              <SelectItem value="after">{{ t("triggerAfter") }}</SelectItem>
            </SelectContent>
          </Select>
          <p class="text-[11px] text-muted-foreground">{{ t("triggerHint") }}</p>
        </div>

        <div v-if="selectedTrigger === 'watch'" class="space-y-1">
          <label class="text-xs font-medium" for="task-auto-watch-file">
            {{ t("watchFileLabel") }}
          </label>
          <Input
            id="task-auto-watch-file"
            class="h-8 font-mono text-xs"
            autocomplete="off"
            spellcheck="false"
            :model-value="current.watchFile ?? ''"
            :disabled="disabled"
            :placeholder="t('watchFilePlaceholder')"
            @update:model-value="handleWatchFile(String($event))"
          />
          <p class="text-[11px] text-muted-foreground">{{ t("watchFileHint") }}</p>
        </div>

        <div v-else-if="selectedTrigger === 'after'" class="space-y-1.5">
          <div class="flex items-center justify-between gap-2">
            <label class="text-xs font-medium" for="task-auto-after">
              {{ t("afterLabel") }}
            </label>
            <Button
              type="button"
              variant="ghost"
              size="icon-xs"
              :aria-label="t('afterRefresh')"
              :disabled="disabled || loadingDefs"
              @click="void loadDefinitions()"
            >
              <RefreshCwIcon :class="loadingDefs ? 'animate-spin' : ''" />
            </Button>
          </div>

          <Alert v-if="loadError" variant="destructive" class="py-2">
            <AlertDescription class="text-xs">{{ loadError }}</AlertDescription>
          </Alert>

          <Select
            :model-value="current.afterTaskId ?? NO_PREDECESSOR"
            :disabled="disabled || loadingDefs"
            @update:model-value="handleAfterTask(String($event))"
          >
            <SelectTrigger id="task-auto-after" class="h-8 w-full text-xs">
              <SelectValue :placeholder="t('afterPlaceholder')" />
            </SelectTrigger>
            <SelectContent>
              <SelectItem :value="NO_PREDECESSOR">{{ t("afterNone") }}</SelectItem>
              <SelectItem v-if="unknownPredecessor && current.afterTaskId" :value="current.afterTaskId">
                <span class="font-mono text-xs">{{ current.afterTaskId }}</span>
              </SelectItem>
              <SelectItem v-for="def in predecessorOptions" :key="def.id" :value="def.id">
                {{ def.draft.name }}
              </SelectItem>
            </SelectContent>
          </Select>

          <p v-if="loadingDefs" class="text-[11px] text-muted-foreground">
            {{ t("afterLoading") }}
          </p>
          <p v-else-if="predecessorOptions.length === 0 && !loadError" class="text-[11px] text-muted-foreground">
            {{ t("afterEmpty") }}
          </p>
          <p v-else class="text-[11px] text-muted-foreground">{{ t("afterHint") }}</p>
        </div>
      </div>
    </div>
  </details>
</template>
