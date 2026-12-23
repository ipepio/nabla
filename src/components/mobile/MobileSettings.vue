<script setup lang="ts">
// Phone settings (S1, S2, S5). Everything here is this device's: it never reads or
// writes a workstation's settings. Reachable offline and before any pairing.
import { computed, ref } from 'vue';
import { ChevronRightIcon, CircleAlertIcon, Loader2Icon, MonitorIcon, PlusIcon } from '@lucide/vue';
import { Alert, AlertDescription } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import type { RemoteStatus } from '@/contracts/types';
import { deviceState } from '@/lib/remote-routing';
import { t } from '@/lib/i18n';
import { appLock, loadError, loadMobileSettings, saveError, saving, settings, updateMobileSettings, voiceModels } from '@/lib/mobile-app';
import { MOBILE_LANGUAGES, MOBILE_TEXT_SIZES, MOBILE_THEMES, type MobileSettingsPatch } from '@/lib/mobile-settings';
import MobileChoice from './MobileChoice.vue';
import MobileHeader from './MobileHeader.vue';
import MobileSwitchRow from './MobileSwitchRow.vue';
import MobileVoice from './MobileVoice.vue';

// `status` is the remote panel's own polled value: settings never poll a second time.
const props = defineProps<{ status: RemoteStatus | null; failed: boolean }>();
const emit = defineEmits<{ close: []; show: [peerId: string] }>();
const peers = computed(() => props.status?.config.outboundPeers ?? []);
const stateOf = (peerId: string) => deviceState(props.failed ? null : props.status, peerId);
const dotTone = { connected: 'bg-success', reconnecting: 'bg-warning nabla-status-pulse', offline: 'bg-muted-foreground/50' } as const;
const page = ref<'main' | 'voice'>('main');
const authFailed = ref(false);
const blocked = computed(() => !!loadError.value || saving.value);

const languageLabel = { system: 'settings.general.appearance.system', es: 'settings.general.language.spanish', en: 'settings.general.language.english' } as const;
const themeLabel = { system: 'settings.general.appearance.system', light: 'settings.general.appearance.light', dark: 'settings.general.appearance.dark' } as const;
const languages = computed(() => MOBILE_LANGUAGES.map(value => ({ value, label: t(languageLabel[value]) })));
const themes = computed(() => MOBILE_THEMES.map(value => ({ value, label: t(themeLabel[value]) })));
const sizes = computed(() => MOBILE_TEXT_SIZES.map(value => ({ value, label: t(`mobile.settings.textSize.${value}`) })));

function save(patch: MobileSettingsPatch) {
  authFailed.value = false;
  void updateMobileSettings(patch);
}
// Either direction of the lock asks the phone first; a refusal changes nothing.
async function setLock(next: boolean) {
  authFailed.value = false;
  if (!(await appLock.confirm())) { authFailed.value = true; return; }
  await updateMobileSettings({ appLock: next });
}

const modelName = (id: string) => voiceModels.value.find(m => m.id === id)?.name ?? (id || t('mobile.voice.none'));
const voiceSummary = computed(() => t('mobile.settings.voiceSummary', {
  stt: modelName(settings.value.voice.sttModel),
  tts: settings.value.voice.ttsModel ? modelName(settings.value.voice.ttsModel) : t('mobile.voice.none'),
}));
</script>
<template>
  <MobileVoice v-if="page==='voice'" @back="page='main'" />
  <div v-else class="flex min-h-0 flex-1 flex-col text-sm">
    <MobileHeader :back="t('mobile.back')" :title="t('mobile.settings')" @back="emit('close')" />
    <div class="min-h-0 flex-1 space-y-6 overflow-y-auto overscroll-contain px-4 pt-4 pb-[calc(env(safe-area-inset-bottom)+24px)]">
      <Alert v-if="loadError" variant="destructive">
        <CircleAlertIcon />
        <AlertDescription>
          <p>{{ t('mobile.settings.loadFailed') }}</p>
          <Button variant="outline" size="sm" class="mt-2 h-11 px-4" @click="loadMobileSettings()">{{ t('mobile.retry') }}</Button>
        </AlertDescription>
      </Alert>
      <Alert v-else-if="saveError || authFailed" variant="destructive">
        <CircleAlertIcon /><AlertDescription>{{ t(authFailed ? 'mobile.settings.authFailed' : 'mobile.settings.saveFailed') }}</AlertDescription>
      </Alert>

      <section class="space-y-2">
        <div class="space-y-0.5">
          <h2 class="font-semibold">{{ t('mobile.settings.device') }}</h2>
          <p class="text-xs leading-relaxed text-muted-foreground">{{ t('mobile.settings.deviceHint') }}</p>
        </div>
        <div class="divide-y overflow-hidden rounded-xl border bg-card">
          <MobileChoice :label="t('settings.general.language')" :value="settings.language" :options="languages" :disabled="blocked" @change="language => save({ language })" />
          <MobileChoice :label="t('settings.general.appearance')" :value="settings.theme" :options="themes" :disabled="blocked" @change="theme => save({ theme })" />
          <MobileChoice :label="t('mobile.settings.textSize')" :value="settings.textSize" :options="sizes" :disabled="blocked" @change="textSize => save({ textSize })">
            <p class="pt-1 text-muted-foreground">{{ t('mobile.settings.textSize.preview') }}</p>
          </MobileChoice>
        </div>
      </section>

      <section class="space-y-2">
        <h2 class="font-semibold">{{ t('mobile.settings.privacy') }}</h2>
        <div class="divide-y overflow-hidden rounded-xl border bg-card">
          <MobileSwitchRow :label="t('mobile.settings.lock')" :hint="t('mobile.settings.lockHint')" :checked="settings.appLock" :disabled="blocked || appLock.status.value==='authenticating'" @update:checked="setLock" />
          <MobileSwitchRow :label="t('mobile.settings.notifications')" :hint="t('mobile.settings.notificationsHint')" :checked="settings.notifications" :disabled="blocked" @update:checked="notifications => save({ notifications })" />
        </div>
      </section>

      <section class="space-y-2">
        <h2 class="font-semibold">{{ t('settings.section.voice') }}</h2>
        <button type="button" class="flex min-h-14 w-full items-center gap-3 overflow-hidden rounded-xl border bg-card px-4 py-3 text-start transition-colors active:bg-accent" @click="page='voice'">
          <span class="min-w-0 flex-1">
            <span class="block font-medium">{{ t('settings.section.voice') }}</span>
            <span class="mt-0.5 block truncate text-xs text-muted-foreground">{{ voiceSummary }}</span>
          </span>
          <ChevronRightIcon class="size-4 shrink-0 text-muted-foreground" />
        </button>
      </section>

      <section class="space-y-2">
        <div class="space-y-0.5">
          <h2 class="font-semibold">{{ t('mobile.workstations') }}</h2>
          <p class="text-xs leading-relaxed text-muted-foreground">{{ t('mobile.settings.hostHint') }}</p>
        </div>
        <p v-if="!status" role="status" class="flex items-center gap-2 rounded-xl border bg-card p-4 text-muted-foreground">
          <template v-if="failed"><CircleAlertIcon class="size-4 shrink-0 text-destructive" />{{ t('remote.failed') }}</template>
          <template v-else><Loader2Icon class="size-4 animate-spin" />{{ t('remote.loading') }}</template>
        </p>
        <div v-else-if="peers.length" class="divide-y overflow-hidden rounded-xl border bg-card">
          <button v-for="peer in peers" :key="peer.peerId" type="button" class="flex min-h-14 w-full items-center gap-3 px-4 py-3 text-start transition-colors active:bg-accent" @click="emit('show', peer.peerId)">
            <MonitorIcon class="size-5 shrink-0 text-muted-foreground" />
            <span class="min-w-0 flex-1">
              <span class="block truncate font-medium">{{ peer.name }}</span>
              <span class="mt-0.5 flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
                <span class="size-2 shrink-0 rounded-full" :class="dotTone[stateOf(peer.peerId)]" />
                <span class="truncate">{{ t(`remote.${stateOf(peer.peerId)}`) }} · {{ t('remote.last', { time: new Date(peer.lastSeenAt * 1000).toLocaleString() }) }}</span>
              </span>
            </span>
            <Badge variant="outline">{{ t(`remote.${peer.scope}`) }}</Badge>
            <ChevronRightIcon class="size-4 shrink-0 text-muted-foreground" />
          </button>
        </div>
        <div v-else class="space-y-3 rounded-xl border bg-card p-4">
          <p class="text-muted-foreground">{{ t('remote.empty') }}</p>
          <Button class="h-11 w-full" @click="emit('show', '')"><PlusIcon />{{ t('mobile.settings.pair') }}</Button>
        </div>
      </section>
    </div>
  </div>
</template>
