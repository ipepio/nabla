<script setup lang="ts">
import { computed, ref } from 'vue';
import { ChevronRightIcon, CircleAlertIcon, DownloadIcon, HardDriveIcon, Loader2Icon, MicIcon, PlayIcon, SquareIcon, Trash2Icon, Volume2Icon } from '@lucide/vue';
import { Button } from '@/components/ui/button';
import { t } from '@/lib/i18n';
import { dictation, downloads, player, voiceModels } from '@/lib/mobile-app';
import { TTS_SPEEDS } from '@/lib/mobile-settings';
import { canDictate, canSpeak, formatBytes, progressPercent, usable } from '@/lib/mobile-voice';
import MobileHeader from './MobileHeader.vue';
import MobileSwitchRow from './MobileSwitchRow.vue';
import MobileSheet from './MobileSheet.vue';
import MobileLevel from './MobileLevel.vue';
import MobileVoiceModel from './MobileVoiceModel.vue';
import { useMobileLibrary } from './use-mobile-library';
const emit=defineEmits<{back:[]}>();
const library=useMobileLibrary();
const {loading,errors,blocked,voice,selected,pack,stt,used,transcript,removing,stop,toggleDictation,preview,use,busy,remove,refresh}=library;
const modelId=ref('');
const storage=ref(false);
const testing=ref(false);
const model=computed(()=>voiceModels.value.find(m=>m.id===modelId.value));
const heading=computed(()=>model.value?.name || t(storage.value?'mobile.voice.storage':'settings.section.voice'));
const list=computed(()=>storage.value?voiceModels.value.filter(m=>m.installedBytes>0):voiceModels.value);
function go(id:string){
  stop();testing.value=false;
  modelId.value=id;
}
function pick(kind:'tts'|'stt'){
  const chosen=kind==='tts'?selected.value:stt.value;
  const first=chosen || list.value.find(m=>m.kind===kind && usable(m)) || list.value.find(m=>m.kind===kind);
  if(first)go(first.id);
}
function back(){
  if(modelId.value)go('');
  else if(storage.value)storage.value=false;
  else emit('back');
}
</script>
<template>
  <div class="m-push flex min-h-0 flex-1 flex-col text-sm">
    <MobileHeader :back="model || storage ? t('mobile.back') : t('mobile.settings')" :title="heading" @back="back" />
    <Button v-if="model && player.speaking.value" variant="secondary" class="h-11 w-full rounded-none text-primary" @click="player.stop()"><SquareIcon class="fill-current" />{{ t('mobile.chat.stopListening') }}</Button>
    <div :key="heading" class="m-inset min-h-0 flex-1 space-y-5 overflow-y-auto overscroll-contain px-4 pt-4">
      <p v-if="loading" role="status" class="flex items-center justify-center gap-2 py-8"><Loader2Icon class="size-4 animate-spin" />{{ t('common.loading') }}</p>
      <div v-if="errors.length" role="alert" class="space-y-2 rounded-xl border border-destructive/40 p-3 text-destructive">
        <p v-for="message in errors" :key="message" class="break-words"><CircleAlertIcon class="me-1 inline size-4" />{{ message }}</p>
        <Button v-if="!voiceModels.length" class="h-11" variant="outline" @click="refresh">{{ t('mobile.retry') }}</Button>
      </div>
      <MobileVoiceModel v-if="model" :model="model" :library="library" />
      <template v-else-if="!loading">
        <section v-if="!storage" class="space-y-2.5">
          <h2 class="m-heading">{{ t('mobile.voice.usage') }}</h2>
          <div class="m-card divide-y">
            <div class="flex items-center pe-2">
              <button class="m-row min-w-0 flex-1" :disabled="!list.length" @click="pick('tts')">
                <span class="m-icon"><Volume2Icon class="size-5" /></span>
                <span class="min-w-0 flex-1"><span class="m-caption block">{{ t('mobile.voice.reading') }}</span>
                  <span class="mt-0.5 block font-medium">{{ selected?.name || t('mobile.voice.choose') }}<span v-if="pack" class="text-primary"> · {{ pack.name }}</span></span>
                </span>
                <ChevronRightIcon class="size-4 text-muted-foreground" />
              </button>
              <Button v-if="selected && pack" class="size-11 rounded-full" variant="secondary" :aria-label="t(player.speaking.value?'remote.stop':'mobile.voice.preview')" :disabled="dictation.state.value!=='idle'" @click="preview(selected,pack)">
                <SquareIcon v-if="player.speaking.value" class="fill-current" /><PlayIcon v-else class="fill-current" />
              </Button>
            </div>
            <button class="m-row" :disabled="!list.length" @click="pick('stt')">
              <span class="m-icon"><MicIcon class="size-5" /></span>
              <span class="min-w-0 flex-1"><span class="m-caption block">{{ t('mobile.voice.dictation') }}</span><span class="mt-0.5 block font-medium">{{ stt?.name || t('mobile.voice.choose') }}</span></span>
              <ChevronRightIcon class="size-4 text-muted-foreground" />
            </button>
            <label class="flex min-h-14 items-center justify-between gap-2 px-4">
              {{ t('settings.voice.speed') }}
              <select :value="voice.ttsSpeed" :disabled="blocked" class="h-11 rounded-lg bg-card px-2 text-primary" @change="use({voice:{ttsSpeed:Number(($event.target as HTMLSelectElement).value)}})">
                <option v-for="speed in TTS_SPEEDS" :key="speed" :value="speed">{{ speed }}×</option>
              </select>
            </label>
            <MobileSwitchRow :label="t('mobile.voice.autoRead')" :hint="!canSpeak(voice)?t('mobile.voice.autoReadHint'):undefined" :checked="voice.autoRead" :disabled="blocked||(!voice.autoRead&&!canSpeak(voice))" @update:checked="autoRead=>use({voice:{autoRead}})" />
          </div>
          <Button v-if="canDictate(voice)" class="h-11 w-full" variant="outline" @click="testing=true"><MicIcon />{{ t('mobile.voice.testDictation') }}</Button>
        </section>
        <section class="space-y-2.5">
          <h2 class="m-heading">{{ storage?t('mobile.voice.space'):t('mobile.voice.models') }} <span v-if="storage" class="text-primary">· {{ used?formatBytes(used):'0 MB' }}</span></h2>
          <p v-if="!list.length" class="m-caption">{{ t('mobile.voice.empty') }}</p>
          <div v-else class="m-card divide-y">
            <div v-for="m in list" :key="m.id" class="flex items-center">
              <button class="m-row min-w-0 flex-1" @click="go(m.id)">
                <MicIcon v-if="m.kind==='stt'" class="size-4 shrink-0 text-muted-foreground" /><Volume2Icon v-else class="size-4 shrink-0 text-muted-foreground" />
                <span class="min-w-0 flex-1">
                  <span class="block font-medium">{{ m.name }}</span>
                  <span class="mt-1 flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground">
                    <template v-if="busy(m)"><Loader2Icon class="size-3 animate-spin" />{{ t('settings.voice.downloading') }} {{ downloads[m.id]?`${progressPercent(downloads[m.id])}%`:'' }}</template>
                    <template v-else-if="usable(m)"><span class="size-1.5 rounded-full bg-primary" />{{ t('mobile.voice.installed') }}</template>
                    <template v-else><DownloadIcon class="size-3" />{{ t('settings.voice.download') }}</template>
                    · {{ formatBytes(storage||usable(m)?m.installedBytes:m.approxBytes) }}
                  </span>
                </span>
                <ChevronRightIcon class="size-4 shrink-0 text-muted-foreground" />
              </button>
              <Button v-if="storage" class="me-2 size-11 text-destructive" variant="ghost" :aria-label="`${t('common.delete')} ${m.name}`" :disabled="busy(m)" @click="removing={model:m}"><Trash2Icon /></Button>
            </div>
          </div>
          <button v-if="!storage" class="m-row m-card" @click="stop();storage=true">
            <HardDriveIcon class="size-4 shrink-0 text-muted-foreground" /><span class="min-w-0 flex-1">{{ t('mobile.voice.storage') }}</span>
            <span class="m-caption">{{ used?formatBytes(used):'0 MB' }}</span><ChevronRightIcon class="size-4 text-muted-foreground" />
          </button>
        </section>
        <p class="text-xs leading-relaxed text-muted-foreground">{{ t('mobile.voice.hint') }}</p>
      </template>
    </div>
    <MobileSheet v-if="testing" :title="t('mobile.voice.testDictation')" @close="stop();testing=false">
      <p class="m-caption">{{ t('mobile.voice.testHint') }}</p>
      <Button class="h-12 w-full" :disabled="dictation.state.value==='transcribing'" @click="toggleDictation">
        <template v-if="dictation.state.value==='recording'"><SquareIcon class="fill-current" /><MobileLevel />{{ dictation.elapsed.value }}/{{ dictation.limit }} s</template>
        <template v-else><MicIcon />{{ t(dictation.state.value==='idle'?'mobile.chat.dictate':'mobile.voice.transcribing') }}</template>
      </Button>
      <p v-if="dictation.error.value" role="alert" class="text-destructive">{{ dictation.error.value }}</p>
      <p v-if="transcript" class="break-words whitespace-pre-wrap">{{ transcript }}</p>
    </MobileSheet>
    <MobileSheet v-if="removing" :title="t('common.delete')" @close="removing=null">
      <p>{{ t('mobile.voice.remove',{name:removing.pack?.name || removing.model.name}) }}</p>
      <Button variant="destructive" class="h-12 w-full" @click="remove"><Trash2Icon />{{ t('common.delete') }}</Button>
      <Button variant="ghost" class="h-11 w-full" @click="removing=null">{{ t('common.cancel') }}</Button>
    </MobileSheet>
  </div>
</template>
