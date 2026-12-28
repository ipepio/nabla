// Wiring of the iPhone shell state (`src/lib/mobile-app.ts`) against a stubbed contracts
// seam: device settings load/save, fail-closed lock, background handling, download
// events and the opt-in turn-end notice / auto-read (M2, M4, M6).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import { registerHooks } from 'node:module';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import type { MobileSettings, VoiceDownloadProgress, VoiceModelEntry } from '../src/contracts/types.ts';

type Stub = {
  stored: MobileSettings | Error;
  saves: MobileSettings[];
  saveError: Error | null;
  auth: () => Promise<void>;
  notices: number;
  modes: string[];
  locales: string[];
  recorder: string[];
  catalog: VoiceModelEntry[];
  lists: number;
  progress: ((event: VoiceDownloadProgress) => void) | null;
  subscriptions: number;
};
const stub: Stub = {
  stored: new Error('unreadable'), saves: [], saveError: null, auth: async () => {}, notices: 0,
  modes: [], locales: [], recorder: [], catalog: [], lists: 0, progress: null, subscriptions: 0,
};
// Vue's DOM runtime probes `document` once at import; load it before the stand-in.
await import('vue');
Object.assign(globalThis, { __mobileStub: stub, document: { hidden: false } });

const module = (source: string) => `data:text/javascript,${encodeURIComponent(source)}`;
const commands = module(`
  const s = globalThis.__mobileStub;
  export const commandErrorMessage = e => e instanceof Error ? e.message : String(e);
  export const mobileSettings = async () => { if (s.stored instanceof Error) throw s.stored; return structuredClone(s.stored); };
  export const saveMobileSettings = async v => { if (s.saveError) throw s.saveError; s.saves.push(v); s.stored = structuredClone(v); };
  export const mobileAuthenticate = () => s.auth();
  export const mobileNotify = async () => { s.notices++; };
  export const subscribeVoiceDownloadProgress = async h => { s.subscriptions++; s.progress = h; return () => {}; };
  export const voiceListModels = async () => { s.lists++; return s.catalog; };
  export const voiceRecordStart = async () => { s.recorder.push('start'); };
  export const voiceRecordStopAndTranscribe = async () => { s.recorder.push('stop'); return { text: '', durationMs: 0 }; };
  export const voiceRecordCancel = async () => { s.recorder.push('cancel'); };
  export const voiceSynthesizeSegment = async () => ({ wavBase64: '', sampleRate: 24000, durationMs: 0 });
`);
const appearance = module(`export const useAppearance = () => ({ setMode: m => globalThis.__mobileStub.modes.push(m) });`);
const i18n = module(`
  export const setLocale = async l => { globalThis.__mobileStub.locales.push(l); };
  export const t = key => key;
`);

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (/^(\.\.?\/)+contracts\/commands$/.test(specifier)) return { url: commands, shortCircuit: true };
    if (specifier === './appearance') return { url: appearance, shortCircuit: true };
    if (specifier === './i18n') return { url: i18n, shortCircuit: true };
    if (!path.extname(specifier) && specifier.startsWith('.') && context.parentURL?.startsWith('file:')) {
      const candidate = new URL(specifier + '.ts', context.parentURL);
      if (existsSync(fileURLToPath(candidate))) return nextResolve(candidate.href, context);
    }
    return nextResolve(specifier, context);
  },
});

const app = await import('../src/lib/mobile-app.ts');
const { DEFAULT_MOBILE_SETTINGS } = await import('../src/lib/mobile-settings.ts');
const settle = () => new Promise(resolve => setImmediate(resolve));

test('an unreadable settings file blocks saving and keeps the lock closed on background', async () => {
  assert.equal(await app.loadMobileSettings(), false);
  assert.equal(app.loadError.value, 'unreadable');
  assert.deepEqual(app.settings.value, DEFAULT_MOBILE_SETTINGS, 'defaults are shown, not saved');
  assert.equal(stub.modes.at(-1), 'system');
  assert.equal(await app.updateMobileSettings({ appLock: false, theme: 'dark' }), false);
  assert.deepEqual(stub.saves, [], 'nothing is written over a file that could not be read');
  app.backgrounded();
  assert.equal(app.appLock.status.value, 'locked', 'fail closed: no silent downgrade of the lock');
  assert.equal(await app.appLock.unlock(), true);
});

test('stored preferences apply on load; patches save in order onto the latest value', async () => {
  stub.stored = { ...DEFAULT_MOBILE_SETTINGS, language: 'es', theme: 'dark', textSize: 'large' };
  assert.equal(await app.loadMobileSettings(), true);
  assert.equal(app.loadError.value, null);
  assert.equal(stub.modes.at(-1), 'dark');
  assert.equal(stub.locales.at(-1), 'es');
  const [first, second] = await Promise.all([
    app.updateMobileSettings({ theme: 'light' }),
    app.updateMobileSettings({ voice: { ttsSpeed: 1.3 } }),
  ]);
  assert.deepEqual([first, second], [true, true]);
  assert.equal(stub.saves.length, 2);
  assert.equal(stub.saves[1].theme, 'light', 'the second save starts from the first');
  assert.equal(stub.saves[1].voice.ttsSpeed, 1.3);
  assert.equal(stub.saves[1].textSize, 'large');
  assert.equal(stub.modes.at(-1), 'light');

  stub.saveError = new Error('disk full');
  assert.equal(await app.updateMobileSettings({ theme: 'dark' }), false);
  assert.equal(app.saveError.value, 'disk full');
  assert.equal(app.settings.value.theme, 'light', 'a failed save keeps the previous value');
  stub.saveError = null;
});

test('background closes an enabled lock, silences audio and discards a recording', async () => {
  await app.updateMobileSettings({ appLock: true });
  await app.dictation.start(() => assert.fail('a cancelled recording delivers nothing'));
  app.player.speaking.value = 'reply';
  app.backgrounded();
  assert.equal(app.appLock.status.value, 'locked');
  assert.equal(app.player.speaking.value, null);
  assert.equal(app.dictation.state.value, 'idle');
  assert.deepEqual(stub.recorder, ['start', 'cancel']);
  stub.auth = async () => { throw new Error('cancelled'); };
  assert.equal(await app.appLock.unlock(), false);
  assert.equal(app.appLock.status.value, 'locked');
  stub.auth = async () => {};
  assert.equal(await app.appLock.unlock(), true);
});

test('turn end: the generic notice is opt-in and only fires off screen or locked', async () => {
  const ctx = app.chatContext;
  await app.updateMobileSettings({ notifications: false });
  ctx.turnChanged(true, false);
  (globalThis.document as { hidden: boolean }).hidden = true;
  ctx.turnChanged(true, false);
  assert.equal(stub.notices, 0);
  await app.updateMobileSettings({ notifications: true });
  ctx.turnChanged(true, false);
  ctx.turnChanged(false, true);
  assert.equal(stub.notices, 1);
  (globalThis.document as { hidden: boolean }).hidden = false;
  ctx.turnChanged(true, false);
  assert.equal(stub.notices, 1, 'on screen the chat shows the result itself');
});

test('auto-read is opt-in, needs a voice and never plays while hidden or locked', async () => {
  const ctx = app.chatContext;
  assert.equal(ctx.turnChanged(true, false), false, 'off by default');
  await app.updateMobileSettings({ voice: { autoRead: true } });
  assert.equal(ctx.turnChanged(true, false), true);
  ctx.autoRead('Hecho.');
  assert.equal(app.player.speaking.value, null, 'no voice selected: nothing plays');
  stub.catalog = [];
  await app.updateMobileSettings({ voice: { ttsModel: 'kokoro', ttsVoice: 'ef_dora' } });
  (globalThis.document as { hidden: boolean }).hidden = true;
  ctx.autoRead('Hecho.');
  assert.equal(app.player.speaking.value, null);
  (globalThis.document as { hidden: boolean }).hidden = false;
  app.appLock.lock();
  ctx.autoRead('Hecho.');
  assert.equal(app.player.speaking.value, null);
  await app.appLock.unlock();
  await app.updateMobileSettings({ voice: { autoRead: false, ttsModel: '', ttsVoice: '' } });
});

test('opening Settings silences the still-mounted chat, discards capture and blocks new auto-reads', async () => {
  await app.updateMobileSettings({ voice: { autoRead: true } });
  await app.dictation.start(() => assert.fail('hidden chat received text'));
  app.player.speaking.value = 'auto:1';
  try {
    app.setChatVisible(false);
    assert.equal(app.dictation.state.value, 'idle');
    assert.equal(stub.recorder.at(-1), 'cancel');
    assert.equal(app.player.speaking.value, null);
    assert.equal(app.chatContext.turnChanged(true, false), false);
    app.setChatVisible(true);
    assert.equal(app.chatContext.turnChanged(true, false), true);
  } finally {
    app.dictation.cancel();
    await app.updateMobileSettings({ voice: { autoRead: false } });
  }
});

test('download events: one subscription, the end refreshes the catalog and keeps the error', async () => {
  await Promise.all([app.watchVoiceDownloads(), app.watchVoiceDownloads()]);
  assert.equal(stub.subscriptions, 1);
  const event = (patch: Partial<VoiceDownloadProgress>): VoiceDownloadProgress =>
    ({ modelId: 'kokoro', voiceId: null, fileName: 'f', downloadedBytes: 1, totalBytes: 2, status: 'downloading', error: null, ...patch });
  stub.progress!(event({ voiceId: 'ef_dora' }));
  assert.equal(app.downloads.value.kokoro.voiceId, 'ef_dora');
  const before = stub.lists;
  stub.progress!(event({ voiceId: 'ef_dora', status: 'completed' }));
  await settle();
  assert.equal(stub.lists, before, 'a finished file is not the end');
  stub.progress!(event({ status: 'error', error: 'HTTP 404' }));
  await settle();
  assert.deepEqual(app.downloads.value, {});
  assert.equal(app.downloadError.value, 'HTTP 404');
  assert.equal(stub.lists, before + 1);
  stub.progress!(event({ status: 'cancelled' }));
  await settle();
  assert.equal(stub.lists, before + 2, 'every terminal event refreshes');
  assert.equal(app.downloadError.value, 'HTTP 404', 'a refresh never clears the reported error');
});

test('catalog refresh drops a deleted selection and saves once', async () => {
  await app.updateMobileSettings({ voice: { sttModel: 'moonshine-tiny-es' } });
  const saves = stub.saves.length;
  stub.catalog = [];
  await app.refreshVoiceModels();
  assert.equal(app.settings.value.voice.sttModel, '');
  assert.equal(stub.saves.length, saves + 1);
  await app.refreshVoiceModels();
  assert.equal(stub.saves.length, saves + 1, 'nothing to reconcile: no extra write');
});
