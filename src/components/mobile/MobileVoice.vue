<script setup lang="ts">
// On-device voice manager (S3, M4): the curated catalog the phone's runtime offers,
// downloads with progress and cancel, delete, the active STT model, TTS model and pack,
// speed, preview, a dictation test and opt-in reading. Audio never leaves the phone.
// `voiceDownloadModel` resolves when the download starts; progress and its end arrive
// as events, tracked app-wide in `mobile-app.ts`.
import { computed, onBeforeUnmount, onMounted, ref } from 'vue';
import { CircleAlertIcon, DownloadIcon, Loader2Icon, MicIcon, SquareIcon, Trash2Icon, Volume2Icon, XIcon } from '@lucide/vue';
import { Alert, AlertDescription } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { commandErrorMessage, voiceCancelDownload, voiceDeleteModel, voiceDownloadModel } from '@/contracts/commands';
import type { VoiceModelEntry, VoicePackStatus } from '@/contracts/types';
import { locale, t } from '@/lib/i18n';
import { dictation, downloadError, downloads, loadError, player, refreshVoiceModels, saving, settings, updateMobileSettings, voiceModels } from '@/lib/mobile-app';
import { TTS_SPEEDS } from '@/lib/mobile-settings';
import { appendTranscript, canDictate, canSpeak, chooseTtsModel, defaultVoicePack, formatBytes, progressPercent, usable } from '@/lib/mobile-voice';
import MobileChoice from './MobileChoice.vue';
import MobileHeader from './MobileHeader.vue';
import MobileSwitchRow from './MobileSwitchRow.vue';

const emit = defineEmits<{ back: [] }>();
const loading = ref(true);
/** Catalog and action failures; a later refresh never clears them on its own. */
const error = ref<string | null>(null);
const starting = ref<Record<string, boolean>>({});
const transcript = ref('');
const voice = computed(() => settings.value.voice);
const blocked = computed(() => !!loadError.value || saving.value);
const groups = computed(() => [
  { kind: 'stt', title: t('settings.voice.sttHeading'), models: voiceModels.value.filter(m => m.kind === 'stt') },
  { kind: 'tts', title: t('settings.voice.ttsHeading'), models: voiceModels.value.filter(m => m.kind === 'tts') },
]);
const speeds = TTS_SPEEDS.map(value => ({ value, label: `${value}×` }));
const errors = computed(() => [error.value, downloadError.value, player.error.value, dictation.error.value].filter((m): m is string => !!m));

async function refresh() {
  try { await refreshVoiceModels(); }
  catch (cause) { error.value = commandErrorMessage(cause); }
  finally { loading.value = false; }
}

/** Whether this model has a download in flight (the catalog marks the whole model). */
const busy = (model: VoiceModelEntry) => model.status === 'downloading' || !!downloads.value[model.id];
/** The pack being fetched right now, from the per-file events. */
const packInFlight = (model: VoiceModelEntry, pack: VoicePackStatus) => downloads.value[model.id]?.voiceId === pack.id;

async function download(model: VoiceModelEntry, pack?: VoicePackStatus) {
  if (starting.value[model.id] || busy(model)) return;
  const voices = pack ? [pack.id] : model.kind === 'tts' ? [defaultVoicePack(model, locale.value)].filter((id): id is string => !!id) : undefined;
  starting.value = { ...starting.value, [model.id]: true };
  error.value = null;
  downloadError.value = null;
  try { await voiceDownloadModel(model.id, voices); }
  catch (cause) { error.value = commandErrorMessage(cause); }
  finally {
    starting.value = { ...starting.value, [model.id]: false };
    await refresh();
  }
}
async function cancel(model: VoiceModelEntry) {
  try { await voiceCancelDownload(model.id); }
  catch (cause) { error.value = commandErrorMessage(cause); }
}
async function remove(model: VoiceModelEntry, pack?: VoicePackStatus) {
  error.value = null;
  try { await voiceDeleteModel(model.id, pack?.id); }
  catch (cause) { error.value = commandErrorMessage(cause); }
  await refresh();
}
const use = (patch: Parameters<typeof updateMobileSettings>[0]) => void updateMobileSettings(patch);
const previewKey = (model: VoiceModelEntry, pack: VoicePackStatus) => `preview:${model.id}:${pack.id}`;

// Same literal samples the desktop preview uses, picked by the voice's own language.
function preview(model: VoiceModelEntry, pack: VoicePackStatus) {
  const sample = pack.language.toLowerCase().startsWith('es')
    ? 'Hola, esta es la voz de Nabla funcionando en este móvil.'
    : "Hello, this is Nabla's voice running on this phone.";
  void player.speak(previewKey(model, pack), sample, { modelId: model.id, voiceId: pack.id, speed: voice.value.ttsSpeed, language: pack.language });
}

function toggleDictation() {
  if (dictation.state.value === 'idle') void dictation.start(text => { transcript.value = appendTranscript(transcript.value, text); });
  else void dictation.stop();
}

onMounted(refresh);
onBeforeUnmount(() => {
  if (player.speaking.value?.startsWith('preview:')) player.stop();
  dictation.cancel();
});
</script>
<template>
  <div class="flex min-h-0 flex-1 flex-col text-sm">
    <MobileHeader :back="t('mobile.settings')" :title="t('settings.section.voice')" @back="emit('back')" />
    <div class="min-h-0 flex-1 space-y-6 overflow-y-auto overscroll-contain px-4 pt-4 pb-[calc(env(safe-area-inset-bottom)+24px)]">
      <p class="text-xs leading-relaxed text-muted-foreground">{{ t('mobile.voice.hint') }}</p>
      <Alert v-if="loadError" variant="destructive"><CircleAlertIcon /><AlertDescription>{{ t('mobile.settings.loadFailed') }}</AlertDescription></Alert>
      <Alert v-for="message in errors" :key="message" variant="destructive">
        <CircleAlertIcon /><AlertDescription class="break-words">{{ message }}</AlertDescription>
      </Alert>
      <p v-if="loading" role="status" class="flex items-center justify-center gap-2 py-8 text-muted-foreground"><Loader2Icon class="size-4 animate-spin" />{{ t('common.loading') }}</p>

      <template v-else>
        <section v-for="group in groups" :key="group.kind" class="space-y-2">
          <h2 class="font-semibold">{{ group.title }}</h2>
          <p v-if="!group.models.length" class="rounded-xl border bg-card p-4 text-muted-foreground">{{ t('mobile.voice.empty') }}</p>
          <article v-for="model in group.models" :key="model.id" class="space-y-3 rounded-xl border bg-card p-3">
            <div class="flex items-start gap-2">
              <div class="min-w-0 flex-1">
                <h3 class="font-medium break-words">{{ model.name }}</h3>
                <p class="text-xs text-muted-foreground">{{ [model.variantLabel || model.params, formatBytes(model.approxBytes), model.languages.join(' · '), model.license].filter(Boolean).join(' · ') }}</p>
              </div>
              <Badge v-if="model.id===voice.sttModel || model.id===voice.ttsModel">{{ t('settings.voice.active') }}</Badge>
              <Badge v-else-if="usable(model)" variant="outline">{{ t('mobile.voice.installed') }}</Badge>
              <Badge v-else-if="model.recommended" variant="secondary">{{ t('settings.voice.recommended') }}</Badge>
            </div>
            <p v-if="!model.runtimeReady" class="text-xs text-warning">{{ t('mobile.voice.unavailable') }}</p>

            <!-- A model's first download: the whole card shows it. Pack downloads show on their row. -->
            <div v-if="busy(model) && !usable(model)" class="space-y-2">
              <div class="h-1.5 overflow-hidden rounded-full bg-muted" role="progressbar" :aria-valuenow="progressPercent(downloads[model.id])" aria-valuemin="0" aria-valuemax="100">
                <div class="h-full bg-primary transition-[width]" :class="downloads[model.id] ? '' : 'w-1/3 animate-pulse'" :style="downloads[model.id] ? { width: `${progressPercent(downloads[model.id])}%` } : undefined" />
              </div>
              <div class="flex items-center justify-between gap-2 text-xs text-muted-foreground">
                <span>{{ t('settings.voice.downloading') }}<template v-if="downloads[model.id]"> {{ progressPercent(downloads[model.id]) }}%</template></span>
                <Button variant="ghost" class="h-11" @click="cancel(model)"><XIcon />{{ t('common.cancel') }}</Button>
              </div>
            </div>
            <div v-else class="flex flex-wrap gap-2">
              <Button v-if="!usable(model)" variant="outline" class="h-11 flex-1" :disabled="!model.runtimeReady || starting[model.id]" @click="download(model)">
                <Loader2Icon v-if="starting[model.id]" class="animate-spin" /><DownloadIcon v-else />{{ t('settings.voice.download') }} · {{ formatBytes(model.approxBytes) }}
              </Button>
              <template v-else>
                <Button v-if="model.kind==='stt' && voice.sttModel!==model.id" class="h-11 flex-1" :disabled="blocked || !model.runtimeReady" @click="use({ voice: { sttModel: model.id } })">{{ t('settings.voice.use') }}</Button>
                <Button v-if="model.kind==='tts' && voice.ttsModel!==model.id" class="h-11 flex-1" :disabled="blocked || !model.runtimeReady || !model.voices.some(v => v.installed)" @click="use({ voice: chooseTtsModel(model, voice) })">{{ t('settings.voice.use') }}</Button>
                <Button variant="ghost" class="h-11 text-destructive" :disabled="busy(model)" @click="remove(model)"><Trash2Icon />{{ t('common.delete') }}</Button>
              </template>
            </div>

            <div v-if="model.kind==='tts' && usable(model) && model.voices.length" class="space-y-1">
              <p class="text-xs font-medium text-muted-foreground">{{ t('settings.voice.voicesHeading') }}</p>
              <div class="divide-y overflow-hidden rounded-lg border">
                <div v-for="pack in model.voices" :key="pack.id" class="space-y-2 px-3 py-2">
                  <div class="flex items-center gap-2">
                    <span class="min-w-0 flex-1">
                      <span class="block truncate">{{ pack.name }}</span>
                      <span class="text-xs text-muted-foreground">{{ pack.language }} · {{ formatBytes(pack.installed ? pack.installedBytes : pack.approxBytes) }}</span>
                    </span>
                    <Badge v-if="voice.ttsModel===model.id && voice.ttsVoice===pack.id">{{ t('settings.voice.active') }}</Badge>
                  </div>
                  <div v-if="packInFlight(model, pack)" class="flex items-center gap-2 text-xs text-muted-foreground">
                    <div class="h-1.5 flex-1 overflow-hidden rounded-full bg-muted"><div class="h-full bg-primary" :style="{ width: `${progressPercent(downloads[model.id])}%` }" /></div>
                    <span>{{ progressPercent(downloads[model.id]) }}%</span>
                    <Button variant="ghost" class="h-11" @click="cancel(model)"><XIcon />{{ t('common.cancel') }}</Button>
                  </div>
                  <div v-else class="flex flex-wrap gap-2">
                    <Button v-if="!pack.installed" variant="outline" class="h-11 flex-1" :disabled="!model.runtimeReady || busy(model) || starting[model.id]" @click="download(model, pack)"><DownloadIcon />{{ t('settings.voice.download') }}</Button>
                    <template v-else>
                      <Button variant="outline" class="h-11 flex-1" :disabled="!model.runtimeReady" :aria-pressed="player.speaking.value===previewKey(model, pack)" @click="preview(model, pack)">
                        <SquareIcon v-if="player.speaking.value===previewKey(model, pack)" class="fill-current" /><Volume2Icon v-else />{{ player.speaking.value===previewKey(model, pack) ? t('remote.stop') : t('mobile.voice.preview') }}
                      </Button>
                      <Button v-if="!(voice.ttsModel===model.id && voice.ttsVoice===pack.id)" class="h-11 flex-1" :disabled="blocked || !model.runtimeReady" @click="use({ voice: { ttsModel: model.id, ttsVoice: pack.id } })">{{ t('settings.voice.use') }}</Button>
                      <Button variant="ghost" size="icon-lg" class="size-11 text-destructive" :aria-label="`${t('common.delete')} ${pack.name}`" :disabled="busy(model)" @click="remove(model, pack)"><Trash2Icon /></Button>
                    </template>
                  </div>
                </div>
              </div>
              <!-- Catalog says downloading but no file event yet (subscribed late): still cancellable. -->
              <div v-if="busy(model) && !model.voices.some(v => packInFlight(model, v))" class="flex items-center justify-between gap-2 text-xs text-muted-foreground">
                <span class="flex items-center gap-2"><Loader2Icon class="size-3.5 animate-spin" />{{ t('settings.voice.downloading') }}</span>
                <Button variant="ghost" class="h-11" @click="cancel(model)"><XIcon />{{ t('common.cancel') }}</Button>
              </div>
            </div>
          </article>
        </section>

        <section class="space-y-2">
          <h2 class="font-semibold">{{ t('mobile.voice.usage') }}</h2>
          <div class="divide-y overflow-hidden rounded-xl border bg-card">
            <MobileChoice :label="t('settings.voice.speed')" :value="voice.ttsSpeed" :options="speeds" :disabled="blocked" @change="ttsSpeed => use({ voice: { ttsSpeed } })" />
            <MobileSwitchRow :label="t('mobile.voice.autoRead')" :hint="t('mobile.voice.autoReadHint')" :checked="voice.autoRead" :disabled="blocked || (!voice.autoRead && !canSpeak(voice))" @update:checked="autoRead => use({ voice: { autoRead } })" />
            <div v-if="canDictate(voice)" class="space-y-2 px-4 py-3">
              <p class="font-medium">{{ t('mobile.voice.testDictation') }}</p>
              <p class="text-xs text-muted-foreground">{{ t('mobile.voice.testHint') }}</p>
              <Button :variant="dictation.state.value==='idle' ? 'outline' : 'default'" class="h-11 w-full" :disabled="dictation.state.value==='transcribing'" @click="toggleDictation">
                <Loader2Icon v-if="dictation.state.value==='transcribing'" class="animate-spin" /><SquareIcon v-else-if="dictation.state.value==='recording'" class="fill-current" /><MicIcon v-else />
                {{ dictation.state.value==='recording' ? t('mobile.voice.recording', { seconds: dictation.elapsed.value, max: dictation.limit }) : dictation.state.value==='transcribing' ? t('mobile.voice.transcribing') : t('mobile.chat.dictate') }}
              </Button>
              <p v-if="transcript" class="rounded-lg border bg-background p-3 whitespace-pre-wrap">{{ transcript }}</p>
            </div>
          </div>
        </section>
      </template>
    </div>
  </div>
</template>
