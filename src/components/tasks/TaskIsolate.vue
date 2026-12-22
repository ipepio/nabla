<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { Button } from "@/components/ui/button";
import { commandErrorMessage, exportTaskOutput } from "@/contracts/commands";
import type { TaskRun } from "@/contracts/types";
import { locale } from "@/lib/i18n";

const props = defineProps<{ run: TaskRun; text: string }>();

const COPY = {
  en: {
    summary: "Export output to isolated Git worktree",
    consequences: "Creates a detached Git worktree in a new sibling folder outside this workspace and writes only the previewed text as a standalone Markdown file. Your workspace, branches, and commits stay untouched; nothing is committed, merged, or pushed.",
    empty: "(No output text available to export.)",
    confirm: "I reviewed the text above and want to create a detached sibling worktree now.",
    exportBtn: "Export to detached worktree",
    exporting: "Exporting…",
    exported: "Exported artifact:",
    manualHint: "Inspect or diff with git diff --no-index. Remove manually with git worktree remove when done.",
    recovery: "Your workspace was not changed. If a partial sibling worktree exists, inspect or remove it manually.",
  },
  es: {
    summary: "Exportar resultado a un worktree de Git aislado",
    consequences: "Crea un worktree de Git separado en una nueva carpeta hermana fuera de este espacio de trabajo y guarda solo el texto previsualizado como archivo Markdown. Tu espacio de trabajo, ramas y commits quedan intactos; nada se confirma, fusiona ni sube.",
    empty: "(No hay texto disponible para exportar.)",
    confirm: "Revisé el texto anterior y quiero crear ahora un worktree hermano separado.",
    exportBtn: "Exportar a worktree separado",
    exporting: "Exportando…",
    exported: "Artefacto exportado:",
    manualHint: "Inspecciona o compara con git diff --no-index. Elimínalo manualmente con git worktree remove.",
    recovery: "Tu espacio de trabajo no cambió. Si quedó un worktree parcial, inspecciónalo o elimínalo manualmente.",
  },
} as const;

const copy = computed(() => COPY[locale.value]);
const confirmed = ref(false);
const busy = ref(false);
const exportedPath = ref<string | null>(null);
const errorMessage = ref<string | null>(null);
let requestSeq = 0;

watch(
  () => [props.run.id, props.text] as const,
  () => {
    requestSeq += 1;
    busy.value = false;
    confirmed.value = false;
    exportedPath.value = null;
    errorMessage.value = null;
  },
);

const canExport = computed(() => !busy.value && confirmed.value && props.text.trim().length > 0);

async function handleExport(): Promise<void> {
  if (!canExport.value) return;
  const seq = ++requestSeq;
  busy.value = true;
  confirmed.value = false;
  exportedPath.value = null;
  errorMessage.value = null;
  try {
    const path = await exportTaskOutput(props.run.task.workspaceId, props.run.id, props.text);
    if (seq === requestSeq) exportedPath.value = path;
  } catch (err: unknown) {
    if (seq === requestSeq) errorMessage.value = commandErrorMessage(err);
  } finally {
    if (seq === requestSeq) busy.value = false;
  }
}
</script>

<template>
  <details class="rounded-md border border-border bg-muted/20 p-3 text-xs">
    <summary class="cursor-pointer select-none font-medium text-foreground">{{ copy.summary }}</summary>
    <p class="mt-2 leading-relaxed text-muted-foreground">{{ copy.consequences }}</p>
    <pre class="mt-2 max-h-44 overflow-auto rounded border border-border bg-background p-2 font-mono text-[11px] whitespace-pre-wrap break-words text-foreground">{{ text || copy.empty }}</pre>
    <label class="mt-2.5 flex items-start gap-2 text-foreground">
      <input v-model="confirmed" type="checkbox" :disabled="busy" class="mt-0.5 accent-primary" />
      <span>{{ copy.confirm }}</span>
    </label>
    <div class="mt-2.5">
      <Button variant="outline" size="sm" :disabled="!canExport" @click="void handleExport()">
        {{ busy ? copy.exporting : copy.exportBtn }}
      </Button>
    </div>
    <div v-if="exportedPath !== null" class="mt-2.5 rounded border border-border bg-background p-2">
      <p class="font-medium text-success">{{ copy.exported }}</p>
      <code class="mt-1 block break-all font-mono text-[11px] text-foreground">{{ exportedPath }}</code>
      <p class="mt-1 text-muted-foreground">{{ copy.manualHint }}</p>
    </div>
    <div v-if="errorMessage !== null" role="alert" class="mt-2.5 rounded border border-destructive/40 bg-destructive/10 p-2 text-destructive">
      <p class="font-medium">{{ errorMessage }}</p>
      <p class="mt-1 opacity-90">{{ copy.recovery }}</p>
    </div>
  </details>
</template>
