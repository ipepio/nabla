import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createRenderer, nextTick } from 'vue';
import { registerHooks } from 'node:module';
import { existsSync } from 'node:fs';

registerHooks({
  resolve(name, context, next) {
    if (name.endsWith('/contracts/commands')) return { url: 'mock:commands', shortCircuit: true };
    if (name.startsWith('@/')) name = new URL('../src/' + name.slice(2), import.meta.url).href;
    if ((name.startsWith('.') || name.startsWith('file:')) && existsSync(new URL(name + '.ts', context.parentURL))) name += '.ts';
    return next(name, context);
  },
  load(url, context, next) {
    if (url !== 'mock:commands') return next(url, context);
    return { format: 'module', shortCircuit: true, source: `
      export const remoteStatus = async () => globalThis.fixture.status;
      export const remoteResume = async () => {};
      export const remoteCall = (...args) => globalThis.fixture.call(...args);
    ` };
  },
});
const { useRemoteDrawer } = await import('../src/components/remote/desktop-drawer.ts');
const peer = (peerId, scope='read') => ({peerId, scope, name:'Laptop', pairedAt:10});
const space = {id: 5, name: 'Reports'};
const row = {id: 9, title: 'Private session', live: true};
async function mount(t, data = new Map()) {
  const events = {addEventListener(){},removeEventListener(){}};
  globalThis.document = {...events,hidden:false};
  globalThis.window = {...events,localStorage:{getItem:k=>data.get(k),setItem:(k,v)=>data.set(k,v)}};
  const f = globalThis.fixture = {
    status: {config:{outboundPeers:[peer('A'), peer('B','control')]}, connected:['A','B'],reconnecting:[],error:null},
    calls: [],
    async call(...args){ this.calls.push(args); return {workspaceId:5,sessionId:22}; },
  };
  const renderer = createRenderer({createComment:()=>({}),insert(){},remove(){},parentNode:()=>null,nextSibling:()=>null});
  let drawer;
  const app = renderer.createApp({setup(){ drawer=useRemoteDrawer(); return ()=>null; }});
  app.mount({});
  t.after(()=>app.unmount());
  drawer.remoteOpen.value=true;
  await nextTick();
  await drawer.registry.refresh();
  return {drawer,f,data};
}

test('pins persist as workspace shortcuts, not sessions, scopes or drafts; peer IDs disambiguate equal workspace IDs',async t=>{
  const {drawer:d,data}=await mount(t);
  d.toggle('A',space); d.toggle('B',space);
  d.localsOpen.value=false;
  const [a,b]=d.pins.value;
  d.open(a,row); d.drafts.value[d.active.value.key]='private draft';
  d.open(b,row);
  assert.equal(d.active.value.peerId,'B');
  assert.equal(d.drafts.value[d.active.value.key],undefined);
  await nextTick();
  assert.doesNotMatch([...data.values()].join(''),/Private session|private draft|control|sessionId/);
  const {drawer:restored}=await mount(t,data);
  assert.equal(restored.pins.value.length,2);
  assert.equal(restored.localsOpen.value,false);
  assert.equal(restored.active.value,null);
  d.toggle('A',space);
  assert.equal(d.active.value.peerId,'B');
  assert.equal(d.pins.value.length,1);
  assert.equal(Object.keys(d.drafts.value).length,0);
});

test('a late creation cannot navigate after the originating dialog changed, even without a new chat click',async t=>{
  const {drawer:d,f}=await mount(t);
  d.toggle('B',space);
  const pending=Promise.withResolvers();
  f.call=()=>pending.promise;
  const starting=d.start(d.pins.value[0],()=>d.remoteOpen.value);
  d.remoteOpen.value=false;
  pending.resolve({workspaceId:5,sessionId:33});
  await starting;
  assert.equal(d.active.value,null);
});

test('a successful workspace refresh updates names and forgets only missing workspaces on that host',async t=>{
  const {drawer:d}=await mount(t);
  d.toggle('A',space);d.toggle('B',space);
  d.open(d.pins.value[0],row);
  d.reconcile('A',[{id:5,name:'Updated'}]);
  assert.equal(d.current.value.name,'Updated');
  d.reconcile('B',[]);
  assert.equal(d.active.value.peerId,'A');
  assert.equal(d.pins.value.length,1);
  d.reconcile('A',[]);
  assert.equal(d.active.value,null);
});

test('read and offline cannot start, slow remote creation cannot steal local focus, unlink evicts drafts and selection',async t=>{
  const {drawer:d,f}=await mount(t);
  d.toggle('A',space); d.toggle('B',space);
  const [a,b]=d.pins.value;
  await d.start(a);
  assert.equal(f.calls.length,0);
  d.open(b,row);
  const pending=Promise.withResolvers();
  f.call=(...args)=>{f.calls.push(args);return pending.promise};
  const starting=d.start(b);
  d.leave();
  pending.resolve({workspaceId:5,sessionId:33});await starting;
  assert.equal(d.active.value,null);
  assert.deepEqual(f.calls,[['B','sessions.start',{workspaceId:5}]]);
  d.open(b,row);d.drafts.value[d.active.value.key]='private';
  f.status={...f.status,connected:[]};await d.registry.refresh();await nextTick();
  await d.start(b);
  assert.equal(f.calls.length,1);
  assert.equal(d.pins.value.length,2);
  f.status={...f.status,config:{outboundPeers:[peer('A')]}};
  await d.registry.refresh();await nextTick();
  assert.equal(d.active.value,null);
  assert.equal(d.pins.value.length,1);
  assert.equal(Object.keys(d.drafts.value).length,0);
});
