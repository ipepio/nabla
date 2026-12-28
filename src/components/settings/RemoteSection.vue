<script setup lang="ts">
import { ref, watch } from 'vue';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import PeerLinks from '../remote/PeerLinks.vue';
import SettingsSwitch from './SettingsSwitch.vue';
import RemoteFoldersPolicy from './RemoteFoldersPolicy.vue';
import { remoteConfigure, remoteOffer, remoteDecide, remoteGrant } from '@/contracts/commands';
import type { RemoteOffer, RemoteScope } from '@/contracts/types';
import { t } from '@/lib/i18n';
import { useRemotePeers } from '@/lib/remote-peers';

const {status, failed, refresh} = useRemotePeers();
const name = ref('');
const relay = ref('');
const error = ref(false);
const busy = ref(false);
const offer = ref<RemoteOffer|null>(null);
const scope = ref<RemoteScope>('read');
watch(status,(s,old)=>{
  if(!s)return;
  if(!old){name.value=s.config.name;relay.value=s.config.relay??'';}
  if(s.pending?.requestId!==old?.pending?.requestId) scope.value='read';
  if(s.pending || (offer.value && Date.now()>=offer.value.expiresAt*1000)) offer.value=null;
});
async function run(op:()=>Promise<unknown>) {
  if(busy.value) return;
  busy.value=true;
  error.value=false;
  try { await op(); }
  catch {error.value=true;}
  finally {await refresh();busy.value=false;}
}
function configure(enabled:boolean) {
  void run(async()=>{
    offer.value=null;
    await remoteConfigure(enabled,name.value,relay.value.trim()||null);
  });
}
function decide(requestId:string,grant:RemoteScope|null) {
  void run(()=>remoteDecide(requestId,grant));
}
</script>
<template>
  <div class="space-y-5 py-5 text-sm">
    <h2 class="font-semibold">{{t('settings.section.remote')}}</h2>
    <p class="text-xs text-muted-foreground">{{t('remote.help')}}</p>
    <p v-if="failed || error" role="alert" class="text-destructive">{{t('remote.failed')}}</p>
    <p v-if="!status && !failed" role="status">{{t('remote.loading')}}</p>
    <template v-if="status">
      <div class="space-y-3 rounded-xl border p-4">
        <div class="flex items-center justify-between gap-3">
          <span>{{t('remote.host')}}</span>
          <SettingsSwitch :label="t('remote.host')" :disabled="busy" :checked="status.config.hostEnabled" @update:checked="configure" />
        </div>
        <Input v-model="name" maxlength="60" :aria-label="t('remote.name')" :placeholder="t('remote.name')" />
        <Input v-model="relay" :aria-label="t('remote.relay')" :placeholder="t('remote.relay')" />
        <div class="flex flex-wrap gap-2">
          <Button size="sm" variant="outline" :disabled="busy" @click="configure(status.config.hostEnabled)">{{t('remote.save')}}</Button>
          <Button v-if="status.config.hostEnabled && !status.pending" size="sm" :disabled="busy" @click="run(async()=>{offer=await remoteOffer()})">{{t('remote.offer')}}</Button>
        </div>
        <div v-if="offer" class="space-y-2">
          <img class="mx-auto w-56" :src="offer.qr" :alt="t('remote.offer')" />
          <p class="text-xs">{{t('remote.secret',{time:new Date(offer.expiresAt*1000).toLocaleTimeString()})}}</p>
          <textarea readonly :value="offer.code" :aria-label="t('remote.code')" rows="4" class="w-full resize-none rounded-md border bg-background p-2 font-mono text-xs break-all" @focus="($event.target as HTMLTextAreaElement).select()" />
        </div>
      </div>
      <p class="text-xs text-muted-foreground">{{t('remote.access')}}</p>
      <div v-if="status.pending" :key="status.pending.requestId" class="space-y-3 rounded-xl border border-primary p-4">
        <strong>{{status.pending.name}} · {{status.pending.platform}}</strong>
        <p class="font-mono text-xs break-all">{{status.pending.peerId}}</p>
        <label v-for="level in (['read','control'] as const)" :key="level" class="me-4 inline-flex items-center gap-2">
          <input v-model="scope" type="radio" :value="level" />{{t(`remote.${level}`)}}
        </label>
        <div class="flex gap-2">
          <Button variant="outline" :disabled="busy" @click="decide(status.pending.requestId,null)">{{t('remote.deny')}}</Button>
          <Button :disabled="busy" @click="decide(status.pending.requestId,scope)">{{t('remote.allow')}}</Button>
        </div>
      </div>
      <section v-if="status.config.inboundPeers.length" class="space-y-2">
        <h3 class="font-semibold">{{t('remote.inbound')}}</h3>
        <div v-for="peer in status.config.inboundPeers" :key="peer.peerId" class="space-y-2 rounded-xl border p-3">
          <p>{{peer.name}} · {{peer.platform}} · {{t(status.accepting.includes(peer.peerId)?'remote.connected':'remote.offline')}}</p>
          <p class="font-mono text-[10px] break-all">{{peer.peerId}}</p>
          <p class="text-xs text-muted-foreground">{{t('remote.last',{time:new Date(peer.lastSeenAt*1000).toLocaleString()})}}</p>
          <div class="flex flex-wrap gap-2">
            <Button v-for="level in (['read','control'] as const)" :key="level" size="sm" :variant="peer.scope===level?'default':'outline'" :disabled="busy || !status.config.hostEnabled || peer.scope===level" @click="run(()=>remoteGrant(peer.peerId,level))">{{t(`remote.${level}`)}}</Button>
            <Button size="sm" variant="destructive" :disabled="busy" @click="run(()=>remoteGrant(peer.peerId,null))">{{t('remote.revoke')}}</Button>
          </div>
          <RemoteFoldersPolicy v-if="peer.scope==='control'" :peer="peer" :enabled="status.config.hostEnabled" :disabled="busy" @changed="refresh" />
        </div>
      </section>
      <PeerLinks :status="status" @changed="refresh" />
    </template>
  </div>
</template>
