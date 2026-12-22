// Exercise the real navigation controller with a mock notification transport.
// No session launch, approval command, or graphical desktop is available here.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { registerHooks } from 'node:module';
import { pathToFileURL } from 'node:url';
import path from 'node:path';

const focus = pathToFileURL(path.resolve(import.meta.dirname, '../src/lib/session/question-focus.ts')).href;
const modules = {
  '@/contracts/commands': `
    export const commandErrorMessage=String;
    export const listPendingRequests=async()=>globalThis.inboxRows;
    export const reviewSession=async ticket=>globalThis.resolveTicket(ticket);
    export const takeRequestReview=async()=>globalThis.inboxClicks.shift() ?? null;
    export const onRequestReview=async cb=>{globalThis.reviewClick=cb;return ()=>globalThis.reviewClick=null};
    export const onRequestsChanged=async cb=>{globalThis.listChanged=cb;return ()=>globalThis.listChanged=null};`,
  '@/lib/session-store': `
    export const activeSessionId={value:'10'};
    export async function ensureSessionEvents() {}
    export async function selectSession(row,attach){ globalThis.inboxLog.push(['attach',row.id,attach]);activeSessionId.value=String(row.id) }`,
  '@/lib/session/events': `export const applyEvent=(id,q)=>globalThis.inboxLog.push(['question',id,q.id])`,
  '@/lib/i18n': `export const locale={value:'es'}`,
};
registerHooks({
  resolve(id, ctx, next) {
    if (id === '@/lib/session/question-focus') return next(focus, ctx);
    if (Object.hasOwn(modules, id)) return { url: 'inbox:'+id, shortCircuit: true };
    return next(id, ctx);
  },
  load(url, ctx, next) {
    if (url.startsWith('inbox:')) return { format: 'module', source: modules[url.slice(6)], shortCircuit: true };
    return next(url, ctx);
  },
});
const { createRequestInbox } = await import('../src/components/requests/use-request-inbox.ts');
const { questionFocus } = await import(focus);
const settle = () => new Promise(resolve => setImmediate(resolve));
function target(id, ws) {
  return { workspace: { id: ws }, session: { id, workspaceId: ws },
    question: { type: 'extension_ui_request', method: 'confirm', id: 'confirm-' + id } };
}
function make() {
  globalThis.inboxRows = [{ticket:'first'}, {ticket:'second'}];
  globalThis.inboxClicks = [];
  globalThis.inboxLog = [];
  globalThis.resolveTicket = key => key === 'second' ? target(87, 5) : null;
  return createRequestInbox(workspace => globalThis.inboxLog.push(['workspace', workspace.id]));
}

test('a click queued while the webview sleeps attaches to the exact workspace and confirmation', async () => {
  const inbox = make();
  globalThis.inboxClicks.push('second');
  await inbox.start();
  assert.deepEqual(globalThis.inboxLog, [['question','87','confirm-87'], ['workspace',5], ['attach',87,{taskInstructions:null}]]);
  assert.deepEqual(questionFocus.value, {sessionId:'87', requestId:'confirm-87'});
  assert.equal(inbox.open.value, false);
  assert.equal(inbox.items.value.length, 2);
  globalThis.inboxRows = [];
  globalThis.listChanged();
  await settle();
  assert.deepEqual(inbox.items.value, []);
  inbox.stop();
  assert.equal(globalThis.reviewClick, null);
  assert.equal(globalThis.listChanged, null);
});

test('tray entry opens the global center; an expired notification never falls through to another chat', async () => {
  const inbox = make();
  await inbox.start();
  globalThis.inboxClicks.push('');
  globalThis.reviewClick();
  await settle();
  assert.equal(inbox.open.value, true);
  inbox.show(false);
  await inbox.review('expired');
  assert.equal(inbox.open.value, true);
  assert.match(inbox.error.value, /no está pendiente/);
  assert.deepEqual(globalThis.inboxLog, []);
  inbox.stop();
});

test('a late response cannot overwrite a more recent request selection', async () => {
  const inbox = make();
  let release;
  globalThis.resolveTicket = key => key === 'first' ? new Promise(resolve => { release = resolve; }) : target(90, 8);
  const old = inbox.review('first');
  await settle();
  await inbox.review('second');
  release(target(42, 3));
  await old;
  assert.deepEqual(globalThis.inboxLog.filter(row => row[0] === 'workspace'), [['workspace',8]]);
  inbox.stop();
});
