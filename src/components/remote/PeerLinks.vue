<script setup lang="ts">
import { computed, ref } from 'vue';
import { QrCodeIcon, LinkIcon, CheckIcon, ChevronRightIcon, CircleAlertIcon, KeyRoundIcon, Loader2Icon, MonitorIcon, PlusIcon } from '@lucide/vue';
import { Alert, AlertDescription } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { useAppearance } from '@/lib/appearance';
import { themedBrand } from '@/lib/brand';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { remoteLink, remoteUnlink, scanPairCode } from '@/contracts/commands';
import type { RemoteStatus } from '@/contracts/types';
import { deviceState } from '@/lib/remote-routing';
import { t } from '@/lib/i18n';

defineProps<{ status:RemoteStatus; mobile?:boolean }>();
const emit=defineEmits<{changed:[];select:[peerId:string]}>();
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
// Mobile-only disclosure state: the code field and the extra pairing form.
const showCode=ref(false);
const adding=ref(false);
const {isDark}=useAppearance();
const markSource=computed(()=>themedBrand('mark',isDark.value));
const markFailed=ref(false);
const dotTone={connected:'bg-success',reconnecting:'bg-warning nabla-status-pulse',offline:'bg-muted-foreground/50'} as const;
async function unlink(id:string) {
  try { await remoteUnlink(id); emit('changed'); }
  catch {failed.value=true;}
}
</script>
<template>
  <div v-if="mobile" class="space-y-6 text-sm">
    <section v-if="status.config.outboundPeers.length" class="space-y-2">
      <h2 class="text-xs font-medium text-muted-foreground">{{ t('mobile.workstations') }}</h2>
      <article v-for="peer in status.config.outboundPeers" :key="peer.peerId" class="divide-y overflow-hidden rounded-xl border bg-card">
        <button type="button" class="flex min-h-14 w-full items-center gap-3 px-4 py-3 text-start transition-colors active:bg-accent" @click="emit('select',peer.peerId)">
          <MonitorIcon class="size-5 shrink-0 text-muted-foreground" />
          <span class="min-w-0 flex-1">
            <span class="block truncate font-semibold">{{ peer.name }}</span>
            <span class="mt-0.5 flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
              <span class="size-2 shrink-0 rounded-full" :class="dotTone[deviceState(status,peer.peerId)]" />
              <span class="truncate">{{ t(`remote.${deviceState(status,peer.peerId)}`) }}</span>
            </span>
          </span>
          <Badge variant="outline">{{ t(`remote.${peer.scope}`) }}</Badge>
          <ChevronRightIcon class="size-4 shrink-0 text-muted-foreground" />
        </button>
        <div class="flex items-start gap-2 py-1 ps-4 pe-1 text-xs text-muted-foreground">
          <details class="group min-w-0 flex-1">
            <summary class="flex min-h-11 cursor-pointer list-none flex-col justify-center [&::-webkit-details-marker]:hidden">
              <span class="block truncate">{{ t('remote.last',{time:new Date(peer.lastSeenAt*1000).toLocaleString()}) }}</span>
              <span class="block truncate font-mono text-[10px] group-open:hidden">{{ peer.peerId }}</span>
            </summary>
            <p class="pb-2 font-mono text-[10px] leading-relaxed break-all select-all">{{ peer.peerId }}</p>
          </details>
          <Button variant="ghost" class="h-11 shrink-0 text-destructive" @click="unlink(peer.peerId)">{{ t('remote.unlink') }}</Button>
        </div>
      </article>
    </section>

    <Alert v-if="failed && status.config.outboundPeers.length && !adding" variant="destructive">
      <CircleAlertIcon /><AlertDescription>{{ t('remote.failed') }}</AlertDescription>
    </Alert>
    <Button v-if="status.config.outboundPeers.length && !adding" variant="outline" class="h-11 w-full" @click="adding=true">
      <PlusIcon />{{ t('remote.link') }}
    </Button>

    <form v-else class="space-y-5" @submit.prevent="submit">
      <div v-if="!status.config.outboundPeers.length" class="flex flex-col items-center pt-4 text-center">
        <img v-if="!markFailed" :src="markSource" alt="" aria-hidden="true" class="size-14 rounded-xl object-contain" @error="markFailed=true" />
        <h1 class="mt-4 text-lg font-semibold text-balance">{{ t('mobile.pair.title') }}</h1>
        <p class="mt-2 leading-relaxed text-pretty text-muted-foreground">{{ t('mobile.pair.steps') }}</p>
      </div>
      <div v-else class="space-y-1">
        <h2 class="font-semibold">{{ t('remote.link') }}</h2>
        <p class="leading-relaxed text-muted-foreground">{{ t('mobile.pair.steps') }}</p>
      </div>

      <label class="block space-y-1.5">
        <span class="text-xs font-medium text-muted-foreground">{{ t('remote.name') }}</span>
        <Input v-model="name" class="h-11" :aria-label="t('remote.name')" :placeholder="t('remote.name')" maxlength="60" autocomplete="off" :disabled="waiting" required />
        <span class="block text-xs text-muted-foreground">{{ t('mobile.pair.nameHint') }}</span>
      </label>

      <div class="space-y-1">
        <Button type="button" size="lg" :variant="code.trim() ? 'outline' : 'default'" class="h-12 w-full text-base" :disabled="waiting || scanning" @click="scan">
          <Loader2Icon v-if="scanning" class="animate-spin" /><QrCodeIcon v-else />{{ t('remote.scan') }}
        </Button>
        <p v-if="code.trim()" role="status" class="flex min-h-11 items-center justify-center gap-2 font-medium text-success"><CheckIcon class="size-4" />{{ t('mobile.pair.ready') }}</p>
        <Button v-if="!showCode" type="button" variant="link" class="mx-auto flex h-11" @click="showCode=true">
          <KeyRoundIcon />{{ t('mobile.pair.useCode') }}
        </Button>
        <label v-else class="block space-y-1.5 pt-2">
          <span class="text-xs font-medium text-muted-foreground">{{ t('remote.code') }}</span>
          <Input v-model="code" type="password" autocomplete="off" class="h-11 font-mono" :aria-label="t('remote.code')" :placeholder="t('remote.code')" :disabled="waiting" maxlength="1024" required />
        </label>
      </div>

      <Button v-if="code.trim()" type="submit" size="lg" class="h-12 w-full text-base" :disabled="waiting || !code.trim() || !name.trim()">
        <Loader2Icon v-if="waiting" class="animate-spin" /><LinkIcon v-else />{{ t('mobile.pair.submit') }}
      </Button>
      <p v-if="waiting" role="status" class="flex items-center justify-center gap-2 text-muted-foreground"><Loader2Icon class="size-4 animate-spin" />{{ t('remote.wait') }}</p>
      <Alert v-if="failed" variant="destructive"><CircleAlertIcon /><AlertDescription>{{ t('remote.failed') }}</AlertDescription></Alert>
      <p v-if="status.nodeId" class="font-mono text-xs break-all text-muted-foreground">{{ t('remote.id',{id:status.nodeId}) }}</p>
    </form>
  </div>
  <section v-else class="space-y-3 text-sm">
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
