<script setup lang="ts">
import { computed, onUnmounted, ref } from "vue";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Textarea } from "@/components/ui/textarea";
import { commandErrorMessage, sessionHistoryPage } from "@/contracts/commands";
import type { TaskDraft, TaskRun, WorkspaceInfo } from "@/contracts/types";
import { locale } from "@/lib/i18n";
import { activeSession, enqueuePrompt, isSessionSpawning, newSession, sendUserTurn } from "@/lib/session-store";
import TaskBoard from "./TaskBoard.vue";
import TaskDesktop from "./TaskDesktop.vue";
import TaskProposal from "./TaskProposal.vue";

const props = defineProps<{ workspace: WorkspaceInfo }>();
const emit = defineEmits<{ close: []; enter: [run: TaskRun]; select: [workspace: WorkspaceInfo] }>();
const es = computed(() => locale.value === "es");
const draft = ref<TaskDraft | null>(null);
const proposing = ref(false);
const source = computed(() => activeSession.value?.workspaceId === props.workspace.id
  ? activeSession.value.sessionId : null);
const review = ref(false);
const text = ref("");
const busy = ref(false);
const failure = ref<string | null>(null);
let disposed = false;
onUnmounted(() => { disposed = true; });

async function prepare(run: TaskRun) {
  if (run.sessionId === null || busy.value) return;
  busy.value = true;
  failure.value = null;
  try {
    const page = await sessionHistoryPage(String(run.sessionId), null, false);
    const result = page.messages.slice().reverse().find(m => m.role === "assistant")?.text ?? "";
    text.value = `Tasks / ${run.task.draft.name} / ${run.id}\n\n${result.slice(0, 8000)}`;
    review.value = true;
  } catch (error) { failure.value = commandErrorMessage(error); }
  finally { busy.value = false; }
}

async function continueChat() {
  if (busy.value || !text.value.trim()) return;
  busy.value = true;
  const ws = props.workspace;
  const prompt = text.value;
  try {
    const session = await newSession(ws.id, () => !disposed);
    if (activeSession.value?.sessionId !== session.sessionId) return;
    emit("select", ws);
    if (isSessionSpawning(session.sessionId)) enqueuePrompt(session.sessionId, prompt, ws.id);
    else await sendUserTurn(session.sessionId, ws.id, prompt);
    emit("close");
  } catch (error) { failure.value = commandErrorMessage(error); }
  finally { busy.value = false; }
}
</script>

<template>
  <p v-if="failure" class="p-2 text-sm text-destructive" role="alert">{{ failure }}</p>
  <TaskBoard :workspace="workspace" :initial-draft="draft" @close="emit('close')"
    @enter="emit('enter', $event)" @continue="void prepare($event)">
    <template #extras>
      <TaskProposal v-if="proposing" :workspace="workspace" :session-id="source"
        @draft="draft = $event; proposing = false" @close="proposing = false" @manage="proposing = false" />
      <div v-else class="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
        <span>{{ es ? 'También puedes pedirle al agente que programe una tarea desde el chat.' : 'You can also ask your agent to schedule a task in chat.' }}</span>
        <Button size="sm" variant="outline" @click="proposing = true">
          {{ es ? 'Borrador local sin IA' : 'Local draft without AI' }}
        </Button>
      </div>
      <details class="rounded-lg border p-3 text-xs">
        <summary class="cursor-pointer font-medium">{{ es ? 'Ejecución en segundo plano' : 'Desktop background settings' }}</summary>
        <TaskDesktop />
      </details>
    </template>
  </TaskBoard>
  <Dialog v-model:open="review">
    <DialogContent>
      <DialogTitle>{{ es ? 'Continuar en una sesión nueva' : 'Continue in a new session' }}</DialogTitle>
      <DialogDescription>{{ es ? 'Revisa el texto que se enviará al modelo del nuevo chat. La ejecución original no cambiará.' : 'Review what will be sent to the new chat model. The original run stays unchanged.' }}</DialogDescription>
      <Textarea v-model="text" rows="8" :aria-label="es ? 'Contexto' : 'Context'" />
      <Button :disabled="busy || !text.trim()" @click="void continueChat()">{{ es ? 'Crear y enviar' : 'Create and send' }}</Button>
    </DialogContent>
  </Dialog>
</template>
