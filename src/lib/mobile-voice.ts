// On-device voice for the iPhone client (S3, M4). Pure helpers plus the dictation
// controller; the native recorder and the ONNX engines live behind the contracts seam.
import { ref } from 'vue';
import type { VoiceDownloadProgress, VoiceModelEntry, VoicePreferences } from '../contracts/types';

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '—';
  if (bytes < 1024 * 1024) return `${Math.max(1, Math.round(bytes / 1024))} KB`;
  if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  return `${(bytes / 1024 ** 3).toFixed(2)} GB`;
}

export function progressPercent(progress: VoiceDownloadProgress | undefined): number {
  if (!progress || progress.totalBytes <= 0) return 0;
  return Math.min(100, Math.max(0, Math.round((progress.downloadedBytes / progress.totalBytes) * 100)));
}

const installed = (model: VoiceModelEntry | undefined) => model?.status === 'installed';

/**
 * The catalog reports `downloading` for the whole model while any of its files (a
 * voice pack too) downloads. A TTS model with an installed pack stays usable then; a
 * downloading STT model is the model itself and is not.
 */
export function usable(model: VoiceModelEntry | undefined): boolean {
  if (!model) return false;
  if (model.status === 'installed') return true;
  return model.status === 'downloading' && model.kind === 'tts' && model.voices.some(v => v.installed);
}

/** Latest progress per model. Each file event carries its voiceId; the end is voiceId null. */
export type DownloadMap = Readonly<Record<string, VoiceDownloadProgress>>;
export type DownloadEnd = { modelId: string; status: 'completed' | 'cancelled' | 'error'; error: string | null };

export function trackDownload(downloads: DownloadMap, event: VoiceDownloadProgress): { downloads: DownloadMap; end: DownloadEnd | null } {
  if (event.status === 'downloading') return { downloads: { ...downloads, [event.modelId]: event }, end: null };
  // A per-file terminal event is not the end of the model's download.
  if (event.voiceId !== null) return { downloads, end: null };
  const { [event.modelId]: _finished, ...rest } = downloads;
  return { downloads: rest, end: { modelId: event.modelId, status: event.status, error: event.status === 'error' ? (event.error ?? '') : null } };
}

/**
 * Drop selections the phone can no longer honour (model or pack deleted, never
 * installed). Returns the same object when nothing changes so callers can skip a save.
 */
export function reconcileVoicePrefs(models: VoiceModelEntry[], prefs: VoicePreferences): VoicePreferences {
  const stt = models.find(m => m.id === prefs.sttModel && m.kind === 'stt');
  const tts = models.find(m => m.id === prefs.ttsModel && m.kind === 'tts');
  const next = { ...prefs };
  // A download in progress never clears what is selected; the end of it reconciles again.
  if (prefs.sttModel && !installed(stt) && stt?.status !== 'downloading') next.sttModel = '';
  // A voice never stands without its model (the Rust validator rejects it).
  if (!prefs.ttsModel || (!usable(tts) && tts?.status !== 'downloading')) { next.ttsModel = ''; next.ttsVoice = ''; }
  else if (tts && tts.status !== 'downloading' && !tts.voices.some(v => v.id === prefs.ttsVoice && v.installed)) {
    next.ttsVoice = tts.voices.find(v => v.installed)?.id ?? '';
  }
  const same = next.sttModel === prefs.sttModel && next.ttsModel === prefs.ttsModel && next.ttsVoice === prefs.ttsVoice;
  return same ? prefs : next;
}

/** Selecting a TTS model keeps the current voice when that model has it installed. */
export function chooseTtsModel(model: VoiceModelEntry, current: VoicePreferences): Pick<VoicePreferences, 'ttsModel' | 'ttsVoice'> {
  const keep = model.voices.some(v => v.id === current.ttsVoice && v.installed);
  return { ttsModel: model.id, ttsVoice: keep ? current.ttsVoice : (model.voices.find(v => v.installed)?.id ?? '') };
}

/** First pack to fetch with a model: one in the phone's language when the catalog has it. */
export function defaultVoicePack(model: VoiceModelEntry, locale: string): string | undefined {
  const lang = locale.toLowerCase().split('-')[0];
  return (model.voices.find(v => v.language.toLowerCase().startsWith(lang)) ?? model.voices[0])?.id;
}

export function voiceLanguage(models: VoiceModelEntry[], prefs: VoicePreferences): string | null {
  return models.find(m => m.id === prefs.ttsModel)?.voices.find(v => v.id === prefs.ttsVoice)?.language ?? null;
}

export const canDictate = (prefs: VoicePreferences) => prefs.sttModel !== '';
export const canSpeak = (prefs: VoicePreferences) => prefs.ttsModel !== '' && prefs.ttsVoice !== '';

/** A transcript joins the draft for review; it is never sent on its own. */
export function appendTranscript(draft: string, transcript: string): string {
  const text = transcript.trim();
  if (!text) return draft;
  if (!draft.trim()) return text;
  return /\s$/.test(draft) ? draft + text : `${draft} ${text}`;
}

export type DictationState = 'idle' | 'recording' | 'transcribing';
/** The native recorder keeps at most 30 s; the UI shows it and stops there itself. */
export const DICTATION_LIMIT_S = 30;

export function createDictation(engine: {
  start: () => Promise<void>;
  stop: () => Promise<{ text: string }>;
  cancel: () => Promise<void>;
  describe: (cause: unknown) => string;
}, limitSeconds = DICTATION_LIMIT_S) {
  const state = ref<DictationState>('idle');
  const error = ref<string | null>(null);
  const elapsed = ref(0);
  let run = 0;
  let starting = false;
  let discarding: Promise<void> | null = null;
  let ticker: ReturnType<typeof setInterval> | undefined;
  let deliver: (text: string) => void = () => {};

  function halt() { clearInterval(ticker); ticker = undefined; }

  /** `onText` receives the transcript whether the owner stops or the limit does. */
  async function start(onText: (text: string) => void): Promise<boolean> {
    if (state.value !== 'idle' || starting || discarding) return false;
    const id = ++run;
    starting = true;
    deliver = onText;
    error.value = null;
    elapsed.value = 0;
    state.value = 'recording';
    try {
      await engine.start();
      if (id !== run) {
        // Cancellation may have overtaken the IPC start. Drain it before another
        // screen can own the recorder, then discard a late native success as well.
        await discarding;
        await engine.cancel();
        return false;
      }
    } catch (cause) {
      if (id === run) { state.value = 'idle'; error.value = engine.describe(cause); }
      return false;
    } finally { starting = false; }
    ticker = setInterval(() => {
      if (id !== run) return halt();
      elapsed.value++;
      if (elapsed.value >= limitSeconds) void stop();
    }, 1000);
    return true;
  }

  async function stop(): Promise<void> {
    if (state.value !== 'recording') return;
    if (starting) { cancel(); return; }
    halt();
    const id = run;
    state.value = 'transcribing';
    try {
      const { text } = await engine.stop();
      if (id === run && text.trim()) deliver(text);
    } catch (cause) {
      if (id === run) error.value = engine.describe(cause);
    } finally { if (id === run) state.value = 'idle'; }
  }

  /** Lock, background or leaving the screen: discard the audio, keep the draft. */
  function cancel() {
    if (state.value === 'idle') return;
    halt();
    run++;
    state.value = 'idle';
    discarding = engine.cancel().catch(() => {}).finally(() => { discarding = null; });
  }

  return { state, error, elapsed, limit: limitSeconds, start, stop, cancel };
}

export type Dictation = ReturnType<typeof createDictation>;
