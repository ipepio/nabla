<script setup lang="ts">
// Rendered only for a complete assistant answer in an ordinary chat. No IPC on
// mount: opening a transcript must never create a task or resume a schedule.
import { computed, onBeforeUnmount, ref } from 'vue';
import { CalendarClockIcon } from '@lucide/vue';
import { Button } from '@/components/ui/button';
import { commandErrorMessage, deleteTask, listTasks, pauseTask } from '@/contracts/commands';
import type { TaskDefinition, TaskDraft, WorkspaceInfo } from '@/contracts/types';
import { locale } from '@/lib/i18n';
import type { ChatProposal } from './chat-proposal';
import TaskEditor from './TaskEditor.vue';
import { hasTrigger } from './task-form';

const props = defineProps<{ offer: ChatProposal; workspace: WorkspaceInfo }>();
const es = computed(() => locale.value === 'es');
const action = computed(() => ({
  create: es.value ? 'Crear tarea' : 'Create task',
  edit: es.value ? 'Editar tarea' : 'Edit task',
  pause: es.value ? 'Pausar tarea' : 'Pause task',
  resume: es.value ? 'Reanudar tarea' : 'Resume task',
  delete: es.value ? 'Eliminar tarea' : 'Delete task',
})[props.offer.action]);
const busy = ref(false);
const error = ref<string | null>(null);
const done = ref(false);
const editor = ref(false);
const editing = ref<TaskDefinition | null>(null);
const seed = ref<TaskDraft | null>(null);
const pending = ref<TaskDefinition | null>(null);
let disposed = false;
onBeforeUnmount(() => { disposed = true; });

async function review() {
  if (busy.value || done.value) return;
  error.value = null;
  const { offer, workspace } = props;
  if (offer.draft) {
    seed.value = offer.draft;
    editor.value = true;
    return;
  }
  busy.value = true;
  try {
    const snapshot = await listTasks(workspace.id);
    if (disposed || props.workspace.id !== workspace.id || props.offer !== offer) return;
    const matches = snapshot.definitions.filter(d => d.workspaceId === workspace.id && d.draft.name === offer.name);
    if (matches.length !== 1) {
      error.value = es.value ? 'No hay una coincidencia única. Revisa la lista de tareas.' : 'No unique match. Review the Tasks list.';
      return;
    }
    const target = matches[0];
    if (offer.action === 'edit') {
      editing.value = target;
      const draft = { ...target.draft, ...offer.changes };
      if (!hasTrigger(draft)) draft.automatic = false;
      seed.value = draft;
      editor.value = true;
    } else {
      pending.value = target;
    }
  } catch (cause) { error.value = commandErrorMessage(cause); }
  finally { busy.value = false; }
}

async function confirmChange() {
  const task = pending.value;
  if (!task || busy.value || task.workspaceId !== props.workspace.id) return;
  const kind = props.offer.action;
  busy.value = true;
  pending.value = null;
  error.value = null;
  try {
    if (kind === 'delete') await deleteTask(task.workspaceId, task.id, task.revision);
    else if (kind === 'pause' || kind === 'resume') await pauseTask(task.workspaceId, task.id, task.revision, kind === 'pause');
    else return;
    done.value = true;
  } catch (cause) { error.value = commandErrorMessage(cause); }
  finally { busy.value = false; }
}
</script>

<template>
  <section class="my-2 space-y-2 rounded-xl border bg-card p-3 text-xs text-card-foreground">
    <header class="flex items-center gap-2">
      <CalendarClockIcon class="size-4 shrink-0" />
      <strong class="break-words">{{ action }} · {{ offer.name }}</strong>
      <span class="ml-auto truncate text-muted-foreground">{{ workspace.name }}</span>
    </header>
    <p v-if="offer.changes.instructions" class="whitespace-pre-wrap break-words">{{ offer.changes.instructions }}</p>
    <p v-if="offer.changes.schedule" class="text-muted-foreground">
      {{ offer.changes.schedule.kind }} · {{ offer.changes.schedule.start }} · {{ offer.changes.schedule.zone }}
    </p>
    <p v-if="error" role="alert" class="text-destructive">{{ error }}</p>
    <p v-if="done" role="status" class="text-success">{{ es ? 'Cambio guardado en Tareas.' : 'Saved in Tasks.' }}</p>
    <div v-else-if="pending" class="space-y-2">
      <p class="whitespace-pre-wrap break-words">{{ pending.draft.instructions }}</p>
      <p>{{ pending.draft.mode }} · {{ pending.draft.model }} · {{ pending.draft.access?.mode ?? '—' }} · rev {{ pending.revision }}</p>
      <p v-if="offer.action === 'delete'">{{ es ? 'Se eliminará la programación. Se conservará el historial.' : 'Remove the schedule and keep past runs.' }}</p>
      <p v-if="offer.action === 'resume' && pending.draft.automatic" class="text-warning">{{ es ? 'Se reactivarán las ejecuciones automáticas.' : 'Automatic starts will resume.' }}</p>
      <Button size="sm" variant="outline" @click="pending = null">{{ es ? 'Cancelar' : 'Cancel' }}</Button>
      <Button size="sm" class="ml-2" :disabled="busy" @click="void confirmChange()">{{ action }}</Button>
    </div>
    <Button v-else size="sm" variant="outline" :disabled="busy" @click="void review()">
      {{ es ? 'Revisar propuesta' : 'Review proposal' }}
    </Button>
    <TaskEditor v-if="editor" :open="editor" :workspace="workspace" :editing="editing" :initial-draft="seed"
      @saved="done = true" @update:open="editor = $event" />
  </section>
</template>
