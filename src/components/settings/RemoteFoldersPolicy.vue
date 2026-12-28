<script setup lang="ts">
// Local management only. A host-selected directory is a separate, revocable
// per-peer capability, not a side effect of granting session control.
import { ref } from 'vue';
import { FolderPlusIcon, FolderIcon } from '@lucide/vue';
import { Button } from '@/components/ui/button';
import { pickDirectory, remoteWorkspaceFolder } from '@/contracts/commands';
import type { RemoteFolderChange, RemotePeer } from '@/contracts/types';
import { t } from '@/lib/i18n';
const props=defineProps<{peer:RemotePeer;enabled:boolean;disabled:boolean}>();
const emit=defineEmits<{changed:[]}>();
const pending=ref('');
const busy=ref(false);
const failed=ref(false);
async function pick(){
  if(busy.value || props.disabled)return;
  busy.value=true;failed.value=false;
  try {pending.value=await pickDirectory(t('remote.folders.choose')) || '';}
  catch {failed.value=true;}
  finally {busy.value=false;}
}
async function apply(change:RemoteFolderChange){
  if(busy.value || props.disabled)return;
  busy.value=true;failed.value=false;
  try {
    await remoteWorkspaceFolder(props.peer.peerId,change);
    pending.value='';emit('changed');
  } catch {failed.value=true;}
  finally {busy.value=false;}
}
</script>
<template>
  <div class="space-y-2 border-t pt-3 text-xs">
    <p class="font-semibold">{{ t('remote.folders.title') }}</p>
    <p class="leading-relaxed text-muted-foreground">{{ t('remote.folders.hint') }}</p>
    <div v-for="root in peer.workspaceRoots" :key="root.id" class="flex items-center gap-2">
      <FolderIcon class="size-4 shrink-0" />
      <span class="min-w-0 flex-1 break-all font-mono">{{ root.path }}</span>
      <Button size="sm" variant="outline" :disabled="busy||disabled" @click="apply({kind:'remove',id:root.id})">{{ t('remote.folders.remove') }}</Button>
    </div>
    <div v-if="pending" class="space-y-2 rounded-xl border p-3">
      <p class="break-all font-mono">{{ pending }}</p>
      <p>{{ t('remote.folders.confirm',{name:peer.name}) }}</p>
      <div class="flex flex-wrap gap-2">
        <Button size="sm" variant="outline" :disabled="busy" @click="pending=''">{{ t('common.cancel') }}</Button>
        <Button size="sm" :disabled="busy||disabled||!enabled" @click="apply({kind:'share',path:pending})">{{ t('remote.folders.allow') }}</Button>
      </div>
    </div>
    <Button v-else-if="(peer.workspaceRoots?.length??0)<8" variant="outline" size="sm" :disabled="busy||disabled||!enabled" @click="pick"><FolderPlusIcon />{{ t('remote.folders.choose') }}</Button>
    <p v-if="failed" role="alert" class="text-destructive">{{ t('remote.folders.error') }}</p>
  </div>
</template>
