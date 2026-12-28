// On-device voice rules and controllers (S3, M4): model selection never points at
// missing files, transcripts only join the draft, recordings cancel cleanly and the
// read-aloud player plays segments in order and stops on demand.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import { registerHooks } from 'node:module';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import type { VoiceModelEntry, VoicePreferences } from '../src/contracts/types.ts';

// `mobile-speech.ts` imports `./voice-text` without an extension, as Vite allows.
registerHooks({
  resolve(specifier, context, nextResolve) {
    if (!path.extname(specifier) && specifier.startsWith('.') && context.parentURL) {
      const candidate = new URL(specifier + '.ts', context.parentURL);
      if (existsSync(fileURLToPath(candidate))) return nextResolve(candidate.href, context);
    }
    return nextResolve(specifier, context);
  },
});

const voice = await import('../src/lib/mobile-voice.ts');
const { createSpeechPlayer } = await import('../src/lib/mobile-speech.ts');

const prefs = (patch: Partial<VoicePreferences> = {}): VoicePreferences =>
  ({ sttModel: '', ttsModel: '', ttsVoice: '', ttsSpeed: 1, autoRead: false, ...patch });

function model(patch: Partial<VoiceModelEntry>): VoiceModelEntry {
  return {
    id: 'm', kind: 'tts', engine: 'kokoro', family: 'Kokoro', variantLabel: '', name: 'Kokoro', description: '',
    params: '82M', languages: ['es', 'en'], streaming: '', license: '', repoId: '', approxBytes: 0, minRamGb: 0,
    recommended: false, runtimeReady: true, status: 'installed', installedBytes: 0, voices: [], custom: false, ...patch,
  };
}
const pack = (id: string, language: string, installed: boolean) =>
  ({ id, name: id, language, gender: '', approxBytes: 1, installed, installedBytes: installed ? 1 : 0 });

const kokoro = model({ id: 'kokoro', voices: [pack('af_heart', 'en-US', true), pack('ef_dora', 'es-ES', false), pack('em_alex', 'es-ES', true)] });
const moonshine = model({ id: 'moonshine-tiny-es', kind: 'stt', engine: 'moonshine', voices: [] });

test('formatting and download progress are bounded', () => {
  assert.equal(voice.formatBytes(0), '—');
  assert.equal(voice.formatBytes(2048), '2 KB');
  assert.equal(voice.formatBytes(82 * 1024 * 1024), '82.0 MB');
  assert.equal(voice.formatBytes(3 * 1024 ** 3), '3.00 GB');
  const p = { modelId: 'm', voiceId: null, fileName: '', downloadedBytes: 50, totalBytes: 200, status: 'downloading' as const, error: null };
  assert.equal(voice.progressPercent(p), 25);
  assert.equal(voice.progressPercent({ ...p, downloadedBytes: 900 }), 100);
  assert.equal(voice.progressPercent({ ...p, totalBytes: 0 }), 0);
  assert.equal(voice.progressPercent(undefined), 0);
});

test('reconcile drops selections whose files are gone and never keeps a voice without its model', () => {
  const current = prefs({ sttModel: 'moonshine-tiny-es', ttsModel: 'kokoro', ttsVoice: 'af_heart' });
  assert.equal(voice.reconcileVoicePrefs([kokoro, moonshine], current), current, 'unchanged → same object, no save');
  assert.deepEqual(voice.reconcileVoicePrefs([kokoro], current), { ...current, sttModel: '' });
  assert.deepEqual(voice.reconcileVoicePrefs([moonshine], current), { ...current, ttsModel: '', ttsVoice: '' });
  // The chosen pack was deleted: fall back to another installed pack of the same model.
  assert.equal(voice.reconcileVoicePrefs([kokoro], prefs({ ttsModel: 'kokoro', ttsVoice: 'ef_dora' })).ttsVoice, 'af_heart');
  assert.deepEqual(voice.reconcileVoicePrefs([kokoro], prefs({ ttsVoice: 'af_heart' })), prefs(), 'voice without model is cleared');
  assert.equal(voice.reconcileVoicePrefs([kokoro], prefs({ sttModel: 'kokoro' })).sttModel, '', 'a TTS id is not an STT model');
});

test('choosing a TTS model keeps the installed voice, otherwise picks an installed pack', () => {
  assert.deepEqual(voice.chooseTtsModel(kokoro, prefs({ ttsVoice: 'em_alex' })), { ttsModel: 'kokoro', ttsVoice: 'em_alex' });
  assert.deepEqual(voice.chooseTtsModel(kokoro, prefs({ ttsVoice: 'ef_dora' })), { ttsModel: 'kokoro', ttsVoice: 'af_heart' });
  assert.equal(voice.defaultVoicePack(kokoro, 'es'), 'ef_dora');
  assert.equal(voice.defaultVoicePack(kokoro, 'de'), 'af_heart');
  assert.equal(voice.voiceLanguage([kokoro], prefs({ ttsModel: 'kokoro', ttsVoice: 'em_alex' })), 'es-ES');
  assert.equal(voice.voiceLanguage([], prefs({ ttsModel: 'kokoro', ttsVoice: 'em_alex' })), null);
  assert.equal(voice.canDictate(prefs()), false);
  assert.equal(voice.canSpeak(prefs({ ttsModel: 'kokoro' })), false);
  assert.equal(voice.canSpeak(prefs({ ttsModel: 'kokoro', ttsVoice: 'af_heart' })), true);
});

test('a transcript is appended to the draft for review, never replacing it', () => {
  assert.equal(voice.appendTranscript('', '  hola  '), 'hola');
  assert.equal(voice.appendTranscript('Revisa esto', 'y el test'), 'Revisa esto y el test');
  assert.equal(voice.appendTranscript('Línea\n', 'nueva'), 'Línea\nnueva');
  assert.equal(voice.appendTranscript('Borrador', '   '), 'Borrador');
});

test('dictation: the transcript is delivered once; a cancel discards a late result', async () => {
  const calls: string[] = [];
  const heard: string[] = [];
  let finish!: (value: { text: string }) => void;
  const dictation = voice.createDictation({
    start: async () => { calls.push('start'); },
    stop: () => { calls.push('stop'); return new Promise(ok => { finish = ok; }); },
    cancel: async () => { calls.push('cancel'); },
    describe: cause => String((cause as Error).message),
  });
  await dictation.stop();
  assert.deepEqual(calls, [], 'nothing to stop');
  assert.equal(await dictation.start(text => heard.push(text)), true);
  assert.equal(dictation.state.value, 'recording');
  assert.equal(await dictation.start(() => {}), false, 'no second recorder');
  const result = dictation.stop();
  assert.equal(dictation.state.value, 'transcribing');
  finish({ text: 'hola' });
  await result;
  assert.deepEqual(heard, ['hola']);
  assert.equal(dictation.state.value, 'idle');

  await dictation.start(text => heard.push(text));
  const late = dictation.stop();
  dictation.cancel();
  assert.equal(dictation.state.value, 'idle');
  finish({ text: 'stale' });
  await late;
  assert.deepEqual(heard, ['hola'], 'a cancelled transcription never reaches the draft');
  assert.deepEqual(calls, ['start', 'stop', 'start', 'stop', 'cancel']);
});

test('dictation: the 30 s limit is shown and stops the recording itself', async (t) => {
  t.mock.timers.enable({ apis: ['setInterval'] });
  const heard: string[] = [];
  let stops = 0;
  const dictation = voice.createDictation({
    start: async () => {},
    stop: async () => { stops++; return { text: 'treinta segundos' }; },
    cancel: async () => {},
    describe: String,
  });
  assert.equal(voice.DICTATION_LIMIT_S, 30);
  assert.equal(dictation.limit, 30);
  await dictation.start(text => heard.push(text));
  t.mock.timers.tick(29_000);
  assert.equal(dictation.elapsed.value, 29);
  assert.equal(dictation.state.value, 'recording');
  t.mock.timers.tick(1_000);
  assert.equal(dictation.elapsed.value, 30);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(stops, 1);
  assert.deepEqual(heard, ['treinta segundos'], 'the limit delivers like a manual stop, without sending');
  assert.equal(dictation.state.value, 'idle');
  t.mock.timers.tick(5_000);
  assert.equal(stops, 1, 'the timer is gone after stopping');
});

test('dictation: stopping during permission cannot restart the timer', async (t) => {
  t.mock.timers.enable({ apis: ['setInterval'] });
  const permission = Promise.withResolvers<void>();
  const dictation = voice.createDictation({
    start: () => permission.promise,
    stop: async () => ({ text: '' }),
    cancel: async () => {},
    describe: String,
  });
  const start = dictation.start(() => {});
  await dictation.stop();
  permission.resolve();
  assert.equal(await start, false);
  t.mock.timers.tick(1000);
  assert.equal(dictation.elapsed.value, 0);
});

test('an in-flight start cannot resurrect audio after the owner leaves, or cancel the next owner', async () => {
  const permission = Promise.withResolvers<void>();
  let recording = false;
  const dictation = voice.createDictation({
    start: async () => { await permission.promise; recording = true; },
    stop: async () => ({ text: '' }),
    cancel: async () => { recording = false; },
    describe: String,
  });
  const late = dictation.start(() => assert.fail('stale audio'));
  dictation.cancel();
  assert.equal(dictation.state.value, 'idle');
  assert.equal(await Promise.race([dictation.start(() => {}), Promise.resolve('second request')]), false);
  permission.resolve();
  assert.equal(await late, false);
  assert.equal(recording, false);
  assert.equal(await dictation.start(() => {}), true);
  assert.equal(recording, true);
  dictation.cancel();
});

test('dictation: microphone denial is reported and leaves it idle', async () => {
  const dictation = voice.createDictation({
    start: async () => { throw new Error('Microphone permission denied'); },
    stop: async () => ({ text: '' }),
    cancel: async () => {},
    describe: cause => (cause as Error).message,
  });
  assert.equal(await dictation.start(() => assert.fail('no text without a recording')), false);
  assert.equal(dictation.state.value, 'idle');
  assert.equal(dictation.error.value, 'Microphone permission denied');
  dictation.cancel();
});

test('downloads: per-file events update one model entry; only the voiceId=null event ends it', () => {
  const event = (patch: Record<string, unknown>) => ({ modelId: 'kokoro', voiceId: null, fileName: 'f', downloadedBytes: 1, totalBytes: 4, status: 'downloading', error: null, ...patch }) as Parameters<typeof voice.trackDownload>[1];
  let state: Record<string, unknown> = {};
  let r = voice.trackDownload({}, event({ fileName: 'model.onnx' }));
  assert.equal(r.end, null);
  r = voice.trackDownload(r.downloads, event({ voiceId: 'ef_dora', fileName: 'ef_dora.bin', downloadedBytes: 2 }));
  assert.equal(r.downloads.kokoro.voiceId, 'ef_dora');
  assert.equal(voice.progressPercent(r.downloads.kokoro), 50);
  const other = voice.trackDownload(r.downloads, event({ modelId: 'moonshine' }));
  r = voice.trackDownload(other.downloads, event({ voiceId: 'ef_dora', status: 'completed' }));
  assert.equal(r.end, null, 'a file finishing is not the model finishing');
  assert.ok(r.downloads.kokoro);
  r = voice.trackDownload(r.downloads, event({ status: 'error', error: 'HTTP 404' }));
  assert.deepEqual(r.end, { modelId: 'kokoro', status: 'error', error: 'HTTP 404' });
  assert.equal(r.downloads.kokoro, undefined, 'every progress of the model is cleared');
  assert.ok(r.downloads.moonshine, 'other models keep theirs');
  state = r.downloads;
  r = voice.trackDownload(state as never, event({ modelId: 'moonshine', status: 'cancelled' }));
  assert.deepEqual(r.end, { modelId: 'moonshine', status: 'cancelled', error: null });
  assert.deepEqual(r.downloads, {});
  r = voice.trackDownload({}, event({ status: 'completed' }));
  assert.deepEqual(r.end, { modelId: 'kokoro', status: 'completed', error: null }, 'a late subscriber still sees the end');
});

test('a pack download keeps the installed selection usable; a first download does not count', () => {
  const current = prefs({ sttModel: 'moonshine-tiny-es', ttsModel: 'kokoro', ttsVoice: 'af_heart' });
  const packing = { ...kokoro, status: 'downloading' as const };
  assert.equal(voice.usable(packing), true);
  assert.equal(voice.reconcileVoicePrefs([packing, { ...moonshine, status: 'downloading' }], current), current, 'nothing cleared mid-download');
  assert.equal(voice.usable({ ...kokoro, status: 'downloading', voices: kokoro.voices.map(v => ({ ...v, installed: false })) }), false);
  assert.equal(voice.usable({ ...moonshine, status: 'downloading' }), false);
  assert.equal(voice.usable({ ...moonshine, status: 'not_installed' }), false);
});

function fakeAudio() {
  const played: string[] = [];
  const rates: number[] = [];
  const ctx = {
    state: 'suspended',
    resumes: 0,
    destination: {},
    async resume() { this.resumes++; this.state = 'running'; },
    async decodeAudioData(data: ArrayBuffer) { return new TextDecoder().decode(data); },
    createBufferSource() {
      const node = {
        buffer: null as unknown, onended: null as null | (() => void),
        connect() {}, disconnect() {},
        playbackRate: { value: 1 },
        start() { rates.push(node.playbackRate.value); played.push(String(node.buffer)); queueMicrotask(() => node.onended?.()); },
        stop() { node.onended?.(); },
      };
      return node;
    },
  };
  return { ctx, played, rates };
}
const b64 = (text: string) => Buffer.from(text).toString('base64');
const options = { modelId: 'kokoro', voiceId: 'af_heart', speed: 1, language: 'en' };

test('Phonon uses playback speed once; Kokoro applies speed during synthesis', async () => {
  const { ctx, rates } = fakeAudio();
  const player = createSpeechPlayer({
    synthesize: async ({ text }) => ({ wavBase64: b64(text) }),
    createContext: () => ctx, describe: String,
  });
  await player.speak('phonon', 'Hola.', { modelId: 'phonon-40m-es', voiceId: 'b6FvJAiokjdqIti4', language: 'es-ES', speed: 1.15 });
  await player.speak('kokoro', 'Hello.', { ...options, speed: 1.15 });
  assert.deepEqual(rates, [1.15, 1]);
});

test('player: prime resumes audio in the gesture and segments play in order', async () => {
  const { ctx, played } = fakeAudio();
  const synthesized: string[] = [];
  const player = createSpeechPlayer({
    synthesize: async ({ text }) => { synthesized.push(text); return { wavBase64: b64(text) }; },
    createContext: () => ctx, describe: String,
  });
  player.prime();
  assert.equal(ctx.resumes, 1);
  const long = 'First sentence is here. '.repeat(30) + 'Last one.';
  await player.speak('reply', long, options);
  assert.ok(synthesized.length > 1, 'long text is segmented');
  assert.deepEqual(played, synthesized);
  assert.equal(player.speaking.value, null);
  assert.equal(player.loading.value, false);
});

test('player: tapping the same reply stops it; a synthesis error is surfaced', async () => {
  const { ctx, played } = fakeAudio();
  let release!: () => void;
  const player = createSpeechPlayer({
    synthesize: ({ text }) => new Promise(ok => { release = () => ok({ wavBase64: b64(text) }); }),
    createContext: () => ctx, describe: cause => (cause as Error).message,
  });
  const run = player.speak('a', 'Hello there.', options);
  assert.equal(player.speaking.value, 'a');
  await player.speak('a', 'Hello there.', options);
  assert.equal(player.speaking.value, null);
  release();
  await run;
  assert.deepEqual(played, [], 'stopped before audio: nothing plays');

  const failing = createSpeechPlayer({
    synthesize: async () => { throw new Error('model missing'); },
    createContext: () => ctx, describe: cause => (cause as Error).message,
  });
  await failing.speak('b', 'Hello.', options);
  assert.equal(failing.error.value, 'model missing');
  assert.equal(failing.speaking.value, null);
});
