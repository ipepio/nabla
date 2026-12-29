// Exercise the actual editor lifecycle with a deferred, inert IPC boundary.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
import { createRenderer, nextTick } from 'vue';

const mocks = new Map([
  ['@/contracts/commands', `
    export const previewFork = (...args) => globalThis.fixture.preview(...args);
    export const createFork = async (draft) => globalThis.fixture.create(draft);
    export const summarizeFork = (input,id) => globalThis.fixture.summarize(input,id);
    export const cancelFork = async id => globalThis.fixture.cancelled.push(id);`],
  ['@/lib/i18n', `export const t=(key,vars)=>vars?.name || key, locale={value:'es'};`],
  ['@/lib/preferences', `export const compactionModel={value:'pi/summary'};`],
  ['@/lib/provider-models', `export const loadProviderModels=async()=>[],providerModels={value:[
      {name:'Pi',provider:'pi',models:[{id:'summary',name:'Summary',enabled:true}]},
      {name:'ACP',provider:'acp:demo',models:[{id:'new/model',name:'Destination',enabled:true}]}
    ]};`],
]);
registerHooks({
  resolve(name, ctx, next) {
    if (mocks.has(name)) return { url: 'mock:' + name, shortCircuit: true };
    if (name.startsWith('@/')) name = new URL('../src/' + name.slice(2) + '.ts', import.meta.url).href;
    else if (name.startsWith('.') && !name.endsWith('.ts')) name += '.ts';
    return next(name, ctx);
  },
  load(url, ctx, next) {
    if (url.startsWith('mock:')) return { source: mocks.get(url.slice(5)), format: 'module', shortCircuit: true };
    return next(url, ctx);
  },
});
const { useForkEditor } = await import('../src/components/forks/use-fork-editor.ts');

async function mount(t) {
  const pending = Promise.withResolvers<string>();
  const fixture = globalThis.fixture = {
    calls: [], cancelled: [], created: [],
    async preview() {
      return {
        revision: 'original', model: { provider: 'acp:demo', model: 'new/model' },
        snapshot: { messages: [{ role: 'user', text: 'Write the tests' }], sourceChars: 80, truncated: false }
      };
    },
    summarize(input, id) { this.calls.push({ input, id }); return pending.promise; },
    create(draft) { this.created.push(draft); return { id: 3 }; },
  };
  let editor;
  const renderer = createRenderer({ createComment: () => ({}), insert() { }, remove() { }, parentNode: () => null, nextSibling: () => null });
  const app = renderer.createApp({
    setup() {
      editor = useForkEditor({ id: 2, workspaceId: 1, title: 'password="private-value"' }, () => { });
      return () => null;
    }
  });
  app.mount({});
  t.after(() => app.unmount());
  await new Promise(resolve => setImmediate(resolve));
  return { editor, fixture, pending };
}

test('preview never spends tokens, and only the reviewed text goes to Pi and edited sections to ACP', async t => {
  const { editor: e, fixture: f, pending } = await mount(t);
  assert.equal(f.calls.length, 0);
  assert.doesNotMatch(e.title.value, /private-value/);
  assert.equal(e.destination.value, 'acp:demo/new/model');
  e.mode.value = 'input';
  e.input.value = 'Only this excerpt';
  const generating = e.generate();
  assert.equal(f.calls.length, 1);
  assert.equal(f.calls[0].input.text, 'Only this excerpt');
  assert.equal(f.calls[0].input.provider, 'pi');
  assert.equal(f.created.length, 0);
  pending.resolve('## Goal\nReplace this\n### Blocked\nOld issue');
  await generating;
  assert.equal(e.mode.value, 'generated');
  e.sections.value[0].text = 'Reviewed goal';
  await e.save();
  assert.equal(f.created.length, 1);
  assert.equal(f.created[0].modelId, 'new/model');
  assert.equal(f.created[0].summary, '## Objetivo\nReviewed goal');
  assert.equal(f.created[0].revision, 'original');
});

test('cancel discards a late result without changing the editable local draft or creating a session', async t => {
  const { editor: e, fixture: f, pending } = await mount(t);
  e.sections.value[0].text = 'Keep local edits';
  e.mode.value = 'input';
  const generating = e.generate();
  e.cancel();
  pending.resolve('## Goal\nLate');
  await generating;
  e.mode.value = 'local';
  await nextTick();
  assert.deepEqual(f.cancelled, [f.calls[0].id]);
  assert.equal(e.generated.value.length, 0);
  assert.match(e.summary.value, /Keep local edits/);
  assert.equal(f.created.length, 0);
});

test('sensitive edits require another review; changed source blocks saving until reload', async t => {
  const { editor: e, fixture: f } = await mount(t);
  e.sections.value[0].text = 'password="secret-example"';
  await e.save();
  assert.equal(f.created.length, 0);
  assert.equal(e.error.value, 'invalidDraft');
  assert.doesNotMatch(e.summary.value, /secret-example/);
  f.create = () => { throw 'changed' };
  await e.save();
  assert.equal(e.error.value, 'changed');
  assert.ok(!e.canCreate.value);
  await e.load();
  assert.ok(e.canCreate.value);
});
