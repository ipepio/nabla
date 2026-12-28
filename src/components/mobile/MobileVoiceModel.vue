<script setup lang="ts">
import { computed, ref } from 'vue';
import { CheckIcon, DownloadIcon, Loader2Icon, MicIcon, SearchIcon, SquareIcon, Trash2Icon, Volume2Icon, XIcon } from '@lucide/vue';
import { Button } from '@/components/ui/button';
import type { VoiceModelEntry, VoicePackStatus } from '@/contracts/types';
import { t } from '@/lib/i18n';
import { downloads, player } from '@/lib/mobile-app';
import { chooseTtsModel, formatBytes, progressPercent, usable } from '@/lib/mobile-voice';
import { voiceMatches } from '@/lib/mobile-presentation';
import type { useMobileLibrary } from './use-mobile-library';

const props=defineProps<{model:VoiceModelEntry; library:ReturnType<typeof useMobileLibrary>}>();
const {blocked,voice,busy,preview,download,cancel,use,removing}=props.library;
const search=ref('');
const installed=ref(false);
const language=ref('');
const languages=computed(()=>[...new Set(props.model.voices.map(p=>p.language.toLowerCase().split('-')[0]))]);
const matches=computed(()=>props.model.voices.filter(p=>voiceMatches(p,search.value,language.value,installed.value))
  .sort((a,b)=>Number(b.installed)-Number(a.installed)));
const progress=computed(()=>downloads.value[props.model.id]);
const active=computed(()=>[voice.value.ttsModel,voice.value.sttModel].includes(props.model.id));
const current=(pack:VoicePackStatus)=>active.value && voice.value.ttsVoice===pack.id;
const speaking=(pack:VoicePackStatus)=>player.speaking.value===`preview:${props.model.id}:${pack.id}`;
function select(pack?:VoicePackStatus){
  const m=props.model;
  if(m.kind==='stt')use({voice:{sttModel:m.id}});
  else use({voice:pack?{ttsModel:m.id,ttsVoice:pack.id}:chooseTtsModel(m,voice.value)});
}
</script>
<template>
  <div class="m-push space-y-5">
    <section class="m-card space-y-3 p-4">
      <div class="flex items-center gap-3">
        <span class="m-icon"><MicIcon v-if="model.kind==='stt'" class="size-5" /><Volume2Icon v-else class="size-5" /></span>
        <div class="min-w-0 flex-1">
          <h2 class="font-semibold">{{ t(model.kind==='stt'?'mobile.voice.dictation':'mobile.voice.reading') }}</h2>
          <p class="mt-1 text-xs text-muted-foreground">{{ [model.variantLabel || model.params,formatBytes(model.approxBytes),model.languages.join(' · '),model.license].filter(Boolean).join(' · ') }}</p>
        </div>
      </div>
      <p v-if="!model.runtimeReady" class="text-xs text-warning">{{ t('mobile.voice.unavailable') }}</p>
      <template v-if="busy(model)">
        <div class="h-1.5 overflow-hidden rounded-full bg-muted" role="progressbar" :aria-label="model.name" :aria-valuenow="progress?progressPercent(progress):undefined" aria-valuemin="0" aria-valuemax="100">
          <div class="h-full bg-primary transition-[width]" :class="progress?'':'w-1/3 animate-pulse'" :style="progress?{width:`${progressPercent(progress)}%`}:undefined" />
        </div>
        <div class="flex items-center justify-between gap-2 text-xs">
          <span>{{ t('settings.voice.downloading') }} {{ progress?`${progressPercent(progress)}%`:'' }}</span>
          <Button class="h-11" variant="ghost" @click="cancel(model)"><XIcon />{{ t('common.cancel') }}</Button>
        </div>
      </template>
      <Button v-else-if="!usable(model)" class="h-12 w-full" :disabled="!model.runtimeReady" @click="download(model)"><DownloadIcon />{{ t('settings.voice.download') }} · {{ formatBytes(model.approxBytes) }}</Button>
      <template v-else>
        <div v-if="active" class="flex items-center gap-2 text-xs font-medium text-primary"><CheckIcon class="size-4" />{{ t('settings.voice.active') }}</div>
        <Button v-else-if="model.kind==='stt'||model.voices.some(p=>p.installed)" class="h-11 w-full" :disabled="blocked||!model.runtimeReady" @click="select()">{{ t('settings.voice.use') }}</Button>
      </template>
    </section>
    <section v-if="model.kind==='tts' && usable(model)" class="space-y-3">
      <div class="sticky top-0 z-10 space-y-2 bg-background pb-2">
        <h2 class="m-heading">{{ t('mobile.voice.packs') }} <span class="m-caption">· {{ matches.length }}</span></h2>
        <label class="flex h-11 items-center gap-2 rounded-xl border bg-card px-3 text-muted-foreground">
          <SearchIcon class="size-4" />
          <input v-model="search" type="search" class="min-w-0 flex-1 bg-transparent text-foreground" :aria-label="t('mobile.voice.filter')" :placeholder="t('mobile.voice.filter')" />
        </label>
        <div class="flex flex-wrap gap-2">
          <select v-model="language" :aria-label="t('settings.general.language')" class="h-11 min-w-0 flex-1 rounded-xl border bg-card px-2">
            <option value="">{{ t('mobile.voice.all') }}</option>
            <option v-for="l in languages" :key="l" :value="l">{{ l==='es'?t('settings.general.language.spanish'):l==='en'?t('settings.general.language.english'):l }}</option>
          </select>
          <Button class="h-11 text-xs" :variant="installed?'secondary':'outline'" :aria-pressed="installed" @click="installed=!installed"><CheckIcon v-if="installed" />{{ t('mobile.voice.onDevice') }}</Button>
        </div>
      </div>
      <p v-if="!matches.length" class="p-4 text-center text-muted-foreground">{{ t('mobile.voice.noMatch') }}</p>
      <div v-else class="m-card divide-y">
        <div v-for="p in matches" :key="p.id" class="flex flex-wrap items-center gap-1 px-3 py-2">
          <div class="min-w-20 flex-1">
            <p class="flex items-center gap-1 font-medium" :class="current(p)?'text-primary':''">{{ p.name }}<CheckIcon v-if="current(p)" class="size-4" :aria-label="t('settings.voice.active')" /></p>
            <p class="text-xs text-muted-foreground">{{ p.language }} · {{ formatBytes(p.installed?p.installedBytes:p.approxBytes) }}</p>
          </div>
          <template v-if="p.installed">
            <Button class="size-11" variant="ghost" :disabled="!model.runtimeReady" :aria-label="`${t(speaking(p)?'remote.stop':'mobile.voice.preview')} ${p.name}`" @click="preview(model,p)">
              <SquareIcon v-if="speaking(p)" class="fill-current" /><Volume2Icon v-else />
            </Button>
            <Button v-if="!current(p)" class="h-11" variant="outline" :disabled="blocked||!model.runtimeReady" @click="select(p)">{{ t('settings.voice.use') }}</Button>
            <Button class="size-11 text-muted-foreground" variant="ghost" :disabled="busy(model)" :aria-label="`${t('common.delete')} ${p.name}`" @click="removing={model,pack:p}"><Trash2Icon /></Button>
          </template>
          <Button v-else-if="progress?.voiceId===p.id" variant="outline" class="h-11" @click="cancel(model)"><Loader2Icon class="animate-spin" />{{ t('common.cancel') }}</Button>
          <Button v-else variant="ghost" class="size-11 text-primary" :disabled="busy(model)||!model.runtimeReady" :aria-label="`${t('settings.voice.download')} ${p.name}`" @click="download(model,p)"><DownloadIcon /></Button>
        </div>
      </div>
    </section>
    <Button v-if="usable(model)" variant="ghost" class="h-11 w-full text-destructive" :disabled="busy(model)" @click="removing={model}"><Trash2Icon />{{ t('common.delete') }} · {{ formatBytes(model.installedBytes) }}</Button>
  </div>
</template>
