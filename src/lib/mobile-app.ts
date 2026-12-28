// State of the iPhone shell: device preferences, app lock, local voice. One instance per
// webview; everything goes through the contracts seam and stays on the phone. Nothing
// here reads or writes a workstation's settings (S1, S2 of `mobile-settings-voice.md`).
import { computed, ref, shallowRef } from 'vue';
import {
  commandErrorMessage, mobileAuthenticate, mobileNotify, mobileSettings, saveMobileSettings, subscribeVoiceDownloadProgress,
  voiceListModels, voiceRecordCancel, voiceRecordStart, voiceRecordStopAndTranscribe, voiceSynthesizeSegment,
} from '../contracts/commands';
import type { MobileSettings, VoiceModelEntry } from '../contracts/types';
import { useAppearance } from './appearance';
import { setLocale, t } from './i18n';
import { createAppLock, shouldNotifyTurnEnd, turnEnded } from './mobile-lock';
import type { MobileChatContext } from './mobile-context';
import { DEFAULT_MOBILE_SETTINGS, patchMobileSettings, resolveMobileLocale, type MobileSettingsPatch } from './mobile-settings';
import { createSpeechPlayer, type AudioContextLike } from './mobile-speech';
import { canDictate, canSpeak, createDictation, reconcileVoicePrefs, trackDownload, voiceLanguage, type DownloadMap } from './mobile-voice';

export const settings = shallowRef<MobileSettings>(DEFAULT_MOBILE_SETTINGS);
/** Set when the stored file could not be read. Saving stays blocked so a lock is never downgraded. */
export const loadError = ref<string | null>(null);
export const saveError = ref<string | null>(null);
export const saving = ref(false);
export const voiceModels = shallowRef<VoiceModelEntry[]>([]);

export const appLock = createAppLock(mobileAuthenticate);
export const player = createSpeechPlayer({
  synthesize: voiceSynthesizeSegment,
  // The DOM node types its `onended` with a `this` binding the narrow test seam omits.
  createContext: () => new AudioContext() as unknown as AudioContextLike,
  describe: commandErrorMessage,
});
export const dictation = createDictation({
  start: voiceRecordStart,
  stop: voiceRecordStopAndTranscribe,
  cancel: voiceRecordCancel,
  describe: commandErrorMessage,
});

function apply(value: MobileSettings) {
  useAppearance().setMode(value.theme);
  void setLocale(resolveMobileLocale(value.language, navigator.language));
}

export async function loadMobileSettings(): Promise<boolean> {
  try {
    settings.value = await mobileSettings();
    loadError.value = null;
    return true;
  } catch (cause) {
    loadError.value = commandErrorMessage(cause);
    return false;
  } finally {
    apply(settings.value);
  }
}

let queue: Promise<unknown> = Promise.resolve();
/** Saves are serialized and each patch applies to the latest saved value. */
export function updateMobileSettings(patch: MobileSettingsPatch): Promise<boolean> {
  const run = queue.then(async () => {
    if (loadError.value) return false;
    const next = patchMobileSettings(settings.value, patch);
    saving.value = true;
    try {
      await saveMobileSettings(next);
      settings.value = next;
      saveError.value = null;
      apply(next);
      return true;
    } catch (cause) {
      saveError.value = commandErrorMessage(cause);
      return false;
    } finally { saving.value = false; }
  });
  queue = run.catch(() => {});
  return run;
}

/** Re-read the local catalog and drop selections whose files are gone. */
export async function refreshVoiceModels(): Promise<void> {
  voiceModels.value = await voiceListModels();
  const voice = reconcileVoicePrefs(voiceModels.value, settings.value.voice);
  if (voice !== settings.value.voice) await updateMobileSettings({ voice });
}

/** Live download per model, fed from app start so no event is lost off the voice screen. */
export const downloads = shallowRef<DownloadMap>({});
/** The last download that ended in error; cleared when the owner starts another. */
export const downloadError = ref<string | null>(null);
let listening: Promise<unknown> | null = null;
export function watchVoiceDownloads(): Promise<unknown> {
  listening ??= subscribeVoiceDownloadProgress(event => {
    const { downloads: next, end } = trackDownload(downloads.value, event);
    downloads.value = next;
    if (!end) return;
    if (end.status === 'error') downloadError.value = end.error || t('mobile.voice.downloadFailed');
    // Every terminal event refreshes the catalog; a failed refresh leaves the old list.
    void refreshVoiceModels().catch(() => {});
  }).catch(() => { listening = null; });
  return listening;
}

/** Leaving the foreground: close the gate, silence audio, discard a recording. */
export function backgrounded() {
  if (settings.value.appLock || loadError.value) appLock.lock();
  player.stop();
  dictation.cancel();
}

// Settings hide, but do not unmount, the remote view. Keep the draft, never the microphone.
let chatVisible = true;
export function setChatVisible(visible: boolean) {
  chatVisible = visible;
  if (!visible) {
    dictation.cancel();
    player.stop();
  }
}
const unlocked = () => appLock.status.value === 'unlocked';

export function speakReply(key: string, text: string) {
  const voice = settings.value.voice;
  if (!chatVisible || document.hidden || !canSpeak(voice) || !unlocked() || dictation.state.value !== 'idle') return;
  void player.speak(key, text, {
    modelId: voice.ttsModel, voiceId: voice.ttsVoice, speed: voice.ttsSpeed,
    language: voiceLanguage(voiceModels.value, voice),
  });
}

let autoReads = 0;
export const chatContext: MobileChatContext = {
  visible: () => chatVisible,
  canDictate: computed(() => canDictate(settings.value.voice)),
  canSpeak: computed(() => canSpeak(settings.value.voice)),
  dictation,
  player,
  speak: speakReply,
  turnChanged(previous, current) {
    if (shouldNotifyTurnEnd(previous, current, { enabled: settings.value.notifications, hidden: document.hidden, locked: !unlocked() })) {
      void mobileNotify().catch(() => {});
    }
    return chatVisible && turnEnded(previous, current) && settings.value.voice.autoRead;
  },
  primeForAutoRead() {
    if (settings.value.voice.autoRead && canSpeak(settings.value.voice)) player.prime();
  },
  // Automatic reading is opt-in, foreground only and never while the lock covers the chat.
  autoRead(text) {
    if (!settings.value.voice.autoRead || document.hidden || !unlocked() || !text.trim()) return;
    speakReply(`auto:${++autoReads}`, text);
  },
};
