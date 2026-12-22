<script setup lang="ts">
import { ref } from 'vue';
import { QrCodeIcon, LinkIcon } from '@lucide/vue';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { remoteLink, remoteUnlink, scanPairCode } from '@/contracts/commands';
import type { RemoteStatus } from '@/contracts/types';
import { deviceState } from '@/lib/remote-routing';
import { t } from '@/lib/i18n';

defineProps<{ status:RemoteStatus; mobile?:boolean }>();
const emit=defineEmits<{changed:[]}>();
const name=ref('');
const code=ref('');
const waiting=ref(false);
const scanning=ref(false);
const failed=ref(false);
async function submit() {
  if(waiting.value || !name.value.trim() || !code.value.trim()) return;
  waiting.value=true;
  failed.value=false;
  try { await remoteLink(code.value.trim(), name.value.trim()); code.value=''; emit('changed'); }
  catch {failed.value=true;}
  finally {waiting.value=false;}
}
async function scan() {
  if (scanning.value) return;
  scanning.value=true;
  failed.value=false;
  try {
    const result = await scanPairCode();
    if (!result.content?.startsWith('nabla-pair://v1?')) throw Error('Invalid QR');
    code.value=result.content;
  } catch {failed.value=true;}
  finally {scanning.value=false;}
}
async function unlink(id:string) {
  try { await remoteUnlink(id); emit('changed'); }
  catch {failed.value=true;}
}
</script>
<template>
  <section class="space-y-3 text-sm">
    <h3 class="font-semibold">{{ t('remote.title') }}</h3>
    <p v-if="!status.config.outboundPeers.length" class="text-xs text-muted-foreground">{{ t('remote.empty') }}</p>
    <div v-for="peer in status.config.outboundPeers" :key="peer.peerId" class="flex items-center justify-between gap-2 rounded-xl border p-3">
      <div class="min-w-0">
        <p class="truncate font-medium">{{ peer.name }} · {{ t(`remote.${peer.scope}`) }}</p>
        <p class="text-xs text-muted-foreground">{{ t(`remote.${deviceState(status,peer.peerId)}`) }}</p>
        <p class="text-xs text-muted-foreground">{{ t('remote.last',{time:new Date(peer.lastSeenAt*1000).toLocaleString()}) }}</p>
        <p class="font-mono text-[10px] break-all">{{peer.peerId}}</p>
      </div>
      <Button variant="outline" size="sm" @click="unlink(peer.peerId)">{{t('remote.unlink')}}</Button>
    </div>
    <form class="space-y-3 rounded-xl border bg-background p-4" @submit.prevent="submit">
      <h3 class="font-semibold">{{t('remote.link')}}</h3>
      <Input v-model="name" :aria-label="t('remote.name')" :placeholder="t('remote.name')" maxlength="60" :disabled="waiting" required />
      <Input v-model="code" type="password" autocomplete="off" :aria-label="t('remote.code')" :placeholder="t('remote.code')" :disabled="waiting" maxlength="1024" required />
      <div class="flex flex-wrap gap-2">
        <Button v-if="mobile" type="button" variant="outline" :disabled="waiting || scanning" @click="scan"><QrCodeIcon/>{{t('remote.scan')}}</Button>
        <Button type="submit" :disabled="waiting || !code.trim() || !name.trim()"><LinkIcon/>{{t('remote.link')}}</Button>
      </div>
      <p v-if="waiting" role="status">{{t('remote.wait')}}</p>
      <p v-if="status.nodeId" class="font-mono text-xs break-all text-muted-foreground">{{t('remote.id',{id:status.nodeId})}}</p>
      <p v-if="failed" role="alert" class="text-destructive">{{t('remote.failed')}}</p>
    </form>
  </section>
</template>
