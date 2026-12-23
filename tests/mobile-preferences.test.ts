// Pure mobile rules: device preferences, the app lock gate, the turn-end notice and the
// foreground gate (`odd/tasks/mobile-settings-voice.md` S1, S5; M2, M6).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  DEFAULT_MOBILE_SETTINGS, TTS_SPEEDS, TTS_SPEED_MAX, TTS_SPEED_MIN, clampSpeed,
  patchMobileSettings, resolveMobileLocale, textScale,
} from '../src/lib/mobile-settings.ts';
import { createAppLock, shouldNotifyTurnEnd, turnEnded } from '../src/lib/mobile-lock.ts';
import { installForegroundGate } from '../src/lib/mobile-foreground.ts';

const deferred = () => {
  let resolve!: () => void, reject!: (e: unknown) => void;
  const promise = new Promise<void>((ok, fail) => { resolve = ok; reject = fail; });
  return { promise, resolve, reject };
};

test('defaults match the Rust side: system language and theme, normal text, everything opt-in', () => {
  assert.deepEqual(DEFAULT_MOBILE_SETTINGS, {
    language: 'system', theme: 'system', textSize: 'normal', notifications: false, appLock: false,
    voice: { sttModel: '', ttsModel: '', ttsVoice: '', ttsSpeed: 1, autoRead: false },
  });
});

test('a patch never clears unrelated fields and merges voice field by field', () => {
  const base = patchMobileSettings(DEFAULT_MOBILE_SETTINGS, { theme: 'dark', voice: { sttModel: 'moonshine-tiny-es' } });
  const next = patchMobileSettings(base, { voice: { ttsSpeed: 1.15 } });
  assert.equal(next.theme, 'dark');
  assert.equal(next.voice.sttModel, 'moonshine-tiny-es');
  assert.equal(next.voice.ttsSpeed, 1.15);
  assert.equal(DEFAULT_MOBILE_SETTINGS.voice.sttModel, '', 'defaults are not mutated');
});

test('language: system follows the phone, explicit choices win, unknown falls back to English', () => {
  assert.equal(resolveMobileLocale('system', 'es-ES'), 'es');
  assert.equal(resolveMobileLocale('system', 'fr-FR'), 'en');
  assert.equal(resolveMobileLocale('system', undefined), 'en');
  assert.equal(resolveMobileLocale('en', 'es-ES'), 'en');
  assert.equal(resolveMobileLocale('es', 'en-US'), 'es');
});

test('text size scales and reading speeds stay inside the validated 0.5–2 range', () => {
  assert.ok(textScale('small') < textScale('normal') && textScale('normal') < textScale('large'));
  assert.equal(textScale('normal'), 1);
  for (const speed of TTS_SPEEDS) assert.ok(speed >= TTS_SPEED_MIN && speed <= TTS_SPEED_MAX, String(speed));
  assert.equal(clampSpeed(9), 2);
  assert.equal(clampSpeed(0.1), 0.5);
  assert.equal(clampSpeed(Number.NaN), 1);
});

test('app lock: only a successful prompt opens it; failure and cancel keep it closed', async () => {
  let answer: 'ok' | 'fail' = 'fail';
  let prompts = 0;
  const lock = createAppLock(async () => { prompts++; if (answer === 'fail') throw new Error('cancelled'); });
  assert.equal(lock.status.value, 'unlocked');
  lock.lock();
  assert.equal(lock.status.value, 'locked');
  assert.equal(await lock.unlock(), false);
  assert.equal(lock.status.value, 'locked');
  assert.equal(lock.failed.value, true);
  answer = 'ok';
  assert.equal(await lock.unlock(), true);
  assert.equal(lock.status.value, 'unlocked');
  assert.equal(lock.failed.value, false);
  assert.equal(await lock.unlock(), true, 'already open: no extra prompt');
  assert.equal(prompts, 2);
});

test('app lock: concurrent requests share one system prompt', async () => {
  const pending = deferred();
  let prompts = 0;
  const lock = createAppLock(() => { prompts++; return pending.promise; });
  lock.lock();
  const first = lock.unlock();
  const second = lock.unlock();
  const confirm = lock.confirm();
  assert.equal(lock.status.value, 'authenticating');
  pending.resolve();
  assert.deepEqual(await Promise.all([first, second, confirm]), [true, true, true]);
  assert.equal(prompts, 1);
});

test('app lock: enabling or disabling asks first and a refusal reports failure', async () => {
  const lock = createAppLock(async () => { throw new Error('denied'); });
  assert.equal(await lock.confirm(), false);
  assert.equal(lock.failed.value, true);
  assert.equal(lock.status.value, 'unlocked', 'confirming never closes the gate by itself');
});

test('turn-end notice: opt-in, only on busy→idle, only when Nabla is not on screen', () => {
  assert.equal(turnEnded(true, false), true);
  assert.equal(turnEnded(undefined, false), false);
  assert.equal(turnEnded(false, false), false);
  assert.equal(turnEnded(false, true), false);
  const off = { enabled: false, hidden: true, locked: false };
  assert.equal(shouldNotifyTurnEnd(true, false, off), false);
  assert.equal(shouldNotifyTurnEnd(true, false, { enabled: true, hidden: false, locked: false }), false);
  assert.equal(shouldNotifyTurnEnd(true, false, { enabled: true, hidden: true, locked: false }), true);
  assert.equal(shouldNotifyTurnEnd(true, false, { enabled: true, hidden: false, locked: true }), true);
  assert.equal(shouldNotifyTurnEnd(false, true, { enabled: true, hidden: true, locked: false }), false);
});

function fakeDocument() {
  const doc = new EventTarget() as EventTarget & { hidden: boolean };
  doc.hidden = false;
  return doc;
}

test('foreground gate: background locks; the return is held from later listeners until unlock', () => {
  const doc = fakeDocument();
  const win = new EventTarget();
  let locked = false;
  let hiddenCalls = 0;
  const gate = installForegroundGate(doc, win, { locked: () => locked, hidden: () => { hiddenCalls++; locked = true; } });
  const seen: string[] = [];
  // Registered after the gate, like `useRemotePeers` (which calls remoteResume).
  doc.addEventListener('visibilitychange', () => seen.push(doc.hidden ? 'hidden' : 'visible'));
  win.addEventListener('online', () => seen.push('online'));

  doc.hidden = true; doc.dispatchEvent(new Event('visibilitychange'));
  assert.equal(hiddenCalls, 1);
  assert.deepEqual(seen, ['hidden'], 'going away still reaches the remote layer (it pauses polling)');

  doc.hidden = false; doc.dispatchEvent(new Event('visibilitychange'));
  win.dispatchEvent(new Event('online'));
  assert.deepEqual(seen, ['hidden'], 'no resume and no reconnect while locked');

  gate.release();
  assert.deepEqual(seen, ['hidden'], 'release is a no-op while still locked');
  locked = false;
  gate.release();
  assert.deepEqual(seen, ['hidden', 'visible'], 'unlock replays the held foreground event once');
  gate.release();
  assert.deepEqual(seen, ['hidden', 'visible']);

  doc.hidden = false; doc.dispatchEvent(new Event('visibilitychange'));
  assert.deepEqual(seen, ['hidden', 'visible', 'visible'], 'unlocked: events pass straight through');
  gate.dispose();
});
