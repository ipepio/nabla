<script setup lang="ts">
import { computed } from 'vue';
import { InboxIcon, MessageSquareIcon, ShieldCheckIcon } from '@lucide/vue';
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Button } from '@/components/ui/button';
import { locale } from '@/lib/i18n';
import type { PendingRequest } from '@/contracts/types';

const props = defineProps<{ items: PendingRequest[]; busy: string | null; error: string | null }>();
const emit = defineEmits<{ close: []; review: [ticket: string] }>();
const es = computed(() => locale.value === 'es');
const format = computed(() => new Intl.DateTimeFormat(locale.value, { dateStyle: 'medium', timeStyle: 'short' }));
</script>

<template>
  <Dialog :open="true" @update:open="value => { if (!value) emit('close') }">
    <DialogContent class="max-h-[80vh] overflow-y-auto sm:max-w-xl">
      <DialogHeader>
        <DialogTitle>{{ es ? 'Solicitudes pendientes' : 'Pending requests' }} · {{ props.items.length }}</DialogTitle>
        <DialogDescription>{{ es ? 'Tareas y chats de todos los espacios. Abre la sesión para revisar y responder.' : 'Tasks and chats across all workspaces. Open the session to review and answer.' }}</DialogDescription>
      </DialogHeader>
      <p v-if="error" role="alert" class="text-sm text-destructive">{{ error }}</p>
      <div v-if="!items.length" class="flex flex-col items-center gap-2 py-8 text-sm text-muted-foreground">
        <InboxIcon class="size-6" />{{ es ? 'No tienes solicitudes pendientes.' : 'No pending requests.' }}
      </div>
      <ul v-else class="divide-y">
        <li v-for="item in items" :key="item.ticket" class="flex items-center gap-3 py-3">
          <ShieldCheckIcon v-if="item.permission" class="size-5 shrink-0 text-warning" />
          <MessageSquareIcon v-else class="size-5 shrink-0 text-muted-foreground" />
          <div class="min-w-0 flex-1 space-y-1">
            <p class="truncate text-xs text-muted-foreground">{{ item.workspaceName }} · {{ item.isTask ? (es ? 'Tarea' : 'Task') : 'Chat' }} · {{ item.sessionTitle || `#${item.sessionId}` }}</p>
            <p class="line-clamp-2 break-words text-sm font-medium">{{ item.title || (es ? 'Requiere respuesta' : 'Needs an answer') }}</p>
            <p v-if="item.expiresAt !== null" class="text-xs text-muted-foreground">{{ es ? 'Límite de espera:' : 'Wait deadline:' }} {{ format.format(item.expiresAt * 1000) }}</p>
          </div>
          <Button size="sm" variant="outline" :disabled="busy !== null" @click="emit('review', item.ticket)">{{ es ? 'Revisar' : 'Review' }}</Button>
        </li>
      </ul>
    </DialogContent>
  </Dialog>
</template>
