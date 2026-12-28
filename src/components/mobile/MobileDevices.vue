<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { ChevronRightIcon, EllipsisIcon, MonitorIcon, UnlinkIcon } from '@lucide/vue';
import { Button } from '@/components/ui/button';
import { locale,t } from '@/lib/i18n';
import { relativeActivity } from '@/lib/mobile-presentation';
import { vHold } from '@/lib/mobile-gestures';
import { deviceState } from '@/lib/remote-routing';
import type { RemotePeer, RemoteStatus } from '@/contracts/types';
import MobileSheet from './MobileSheet.vue';
const props=defineProps<{status:RemoteStatus; unavailable?:boolean}>();
const emit=defineEmits<{select:[id:string];unlink:[id:string]}>();
const details=ref('');
const confirming=ref(false);
const peer=computed(()=>props.status.config.outboundPeers.find(p=>p.peerId===details.value));
const tone={connected:'bg-success',reconnecting:'bg-warning nabla-status-pulse',offline:'bg-muted-foreground/50'};
const state=(id:string)=>deviceState(props.unavailable?null:props.status,id);
function activity(p:RemotePeer){
  const time=relativeActivity(p.lastSeenAt,Date.now()/1000,locale.value);
  return time===null?t('mobile.devices.never'):time||t('mobile.devices.now');
}
function close(){details.value='';confirming.value=false;}
function unlink(){
  if(!peer.value)return;
  if(!confirming.value){confirming.value=true;return;}
  emit('unlink',peer.value.peerId);
  close();
}
watch(peer,p=>{if(!p)close();});
</script>
<template>
  <section class="space-y-3">
    <h1 class="text-xl font-semibold tracking-tight">{{ t('mobile.workstations') }}</h1>
    <div class="m-card divide-y">
      <div v-for="p in status.config.outboundPeers" :key="p.peerId" class="flex items-center pe-2">
        <button data-hold v-hold="()=>details=p.peerId" class="m-row min-w-0 flex-1" @click="emit('select',p.peerId)">
          <span class="m-icon relative"><MonitorIcon class="size-5" /><span class="absolute -end-0.5 -bottom-0.5 size-3.5 rounded-full border-[3px] border-card" :class="tone[state(p.peerId)]" /></span>
          <span class="min-w-0 flex-1">
            <span class="block truncate font-semibold">{{ p.name }}</span>
            <span class="mt-0.5 block truncate text-xs text-muted-foreground">{{ t(`remote.${state(p.peerId)}`) }} · {{ t(`remote.${p.scope}`) }}</span>
            <span class="mt-1 block text-xs text-muted-foreground">{{ activity(p) }}</span>
          </span>
          <ChevronRightIcon class="size-4 shrink-0 text-muted-foreground" />
        </button>
        <Button variant="ghost" class="size-11 text-muted-foreground" :aria-label="t('mobile.devices.more',{name:p.name})" @click="details=p.peerId"><EllipsisIcon /></Button>
      </div>
    </div>
    <MobileSheet v-if="peer" :title="peer.name" @close="close">
      <template v-if="!confirming">
        <p>{{ t(`remote.${peer.scope}`) }} · {{ activity(peer) }}</p>
        <p class="m-caption">{{ t('mobile.devices.id') }}</p>
        <p class="select-all rounded-xl bg-muted p-3 font-mono text-xs break-all">{{ peer.peerId }}</p>
      </template>
      <p v-else>{{ t('mobile.devices.unlink',{name:peer.name}) }}</p>
      <Button :variant="confirming?'destructive':'outline'" class="h-12 w-full" @click="unlink"><UnlinkIcon />{{ t('remote.unlink') }}</Button>
      <Button v-if="confirming" variant="ghost" class="h-11 w-full" @click="close">{{ t('common.cancel') }}</Button>
    </MobileSheet>
  </section>
</template>
