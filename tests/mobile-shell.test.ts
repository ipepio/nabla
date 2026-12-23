// Structural guards for the iPhone shell (M2, M4, M6, M7): desktop paths stay as they
// were, the phone never touches a workstation's settings, the lock gates resume, and the
// pure modules stay free of the Tauri bridge so they remain testable.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';

const file = (name: string) => readFileSync(new URL('../' + name, import.meta.url), 'utf8');
const mobileComponents = readdirSync(new URL('../src/components/mobile/', import.meta.url)).map(n => `src/components/mobile/${n}`);
const mobileLibs = readdirSync(new URL('../src/lib/', import.meta.url)).filter(n => n.startsWith('mobile-')).map(n => `src/lib/${n}`);

test('shared remote views keep the desktop branch and gate every mobile addition', () => {
  for (const name of ['RemotePanel', 'RemoteChat', 'RemoteTasks', 'PeerLinks']) {
    const source = file(`src/components/remote/${name}.vue`);
    assert.match(source, /<(div|section) v-if="mobile"/, `${name}: mobile branch`);
    assert.match(source, /<(div|section) v-else class="/, `${name}: desktop branch`);
  }
  const chat = file('src/components/remote/RemoteChat.vue');
  assert.match(chat, /const phone=props\.mobile\?inject\(MOBILE_CHAT,undefined\):undefined;/);
  assert.match(chat, /if\(phone\)\{\s*watch\(busy/, 'turn watchers only exist on the phone');
  // Dictation only edits the draft: the transcript path never calls sendPrompt.
  const dictate = chat.slice(chat.indexOf('function dictate()'), chat.indexOf('async function act('));
  assert.match(dictate, /appendTranscript\(draft\.value/);
  assert.doesNotMatch(dictate, /sendPrompt|submit\(/);
  assert.match(file('src/components/AppSidebar.vue'), /<RemotePanel v-if="remoteOpen" \/>/, 'desktop mounts the panel without mobile');
});

test('the phone never reads or writes workstation settings, grants or admin', () => {
  for (const name of [...mobileComponents, ...mobileLibs, 'src/MobileApp.vue', 'src/mobile-main.ts']) {
    const source = file(name);
    assert.doesNotMatch(source, /\b(getSettings|saveSettings|remoteGrant|remoteDecide|remoteConfigure|voiceImportCustomModel|voiceHostInfo)\b/, name);
    assert.doesNotMatch(source, /remoteCall\(/, `${name}: no new remote RPC`);
  }
});

test('pure mobile modules only use the contracts for types', () => {
  for (const name of ['mobile-settings', 'mobile-lock', 'mobile-voice', 'mobile-speech', 'mobile-foreground', 'mobile-context']) {
    const source = file(`src/lib/${name}.ts`);
    for (const line of source.split('\n').filter(l => l.includes('contracts/'))) {
      assert.match(line, /^import type /, `${name}: ${line}`);
    }
  }
});

test('boot: settings first, gate before mount, resume only once open; screens stay mounted', () => {
  const main = file('src/mobile-main.ts');
  assert.ok(main.indexOf('loadMobileSettings()') < main.indexOf('installForegroundGate('));
  assert.ok(main.indexOf('installForegroundGate(') < main.indexOf(".mount('#app')"));
  assert.match(main, /if \(!ok \|\| settings\.value\.appLock\) appLock\.lock\(\);/);
  assert.match(main, /if \(appLock\.status\.value === 'unlocked'\) void remoteResume\(\)/);
  const shell = file('src/MobileApp.vue');
  assert.match(shell, /<RemotePanel v-if="opened" v-show="view==='remote'"/, 'drafts and the open chat survive settings and lock');
  assert.match(shell, /:inert="locked" :aria-hidden="locked"/);
  assert.match(shell, /const opened = ref\(!locked\.value\);/);
  assert.match(shell, /props\.gate\.release\(\);/);
  // M7: settings reuse the panel's polled status instead of polling again.
  assert.match(shell, /:status="panel\?\.status \?\? null"/);
  for (const name of mobileComponents) assert.doesNotMatch(file(name), /useRemotePeers|remoteStatus\(/, name);
});

test('every mobile string exists in English and Spanish', () => {
  const en = JSON.parse(file('src/locales/en.json'));
  const es = JSON.parse(file('src/locales/es.json'));
  const keys = Object.keys(en).filter(k => k.startsWith('mobile.'));
  assert.ok(keys.length > 40);
  for (const key of keys) {
    assert.equal(typeof es[key], 'string', key);
    assert.notEqual(es[key], '', key);
  }
});
