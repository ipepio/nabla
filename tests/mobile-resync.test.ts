// The mobile poll repairs failures by reading the host, never by replaying actions.
import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
import { test } from 'node:test';
import { nextTick, reactive, ref, watch } from 'vue';

let mount: () => Promise<void>, unmount: () => void;
let receive: (event: unknown) => void;
let fail = false;
let hold: ReturnType<typeof Promise.withResolvers<void>> | null = null;
const calls: string[] = [];
Object.assign(globalThis, {document:{hidden:false}, __phoneChat: {
  ref, watch, onMounted: f => { mount=f; }, onBeforeUnmount: f => { unmount=f; },
  onRemoteEvent: async f => {receive=f;return ()=>{};},
  remoteCall: async (_peer:string, method:string) => {
    calls.push(method);
    if(method==='sessions.historyPage') {await hold?.promise;return {messages:[],before:null};}
    if(method==='sessions.state') {
      if(fail)throw new Error('one missed read');
      return {questions:[],busy:false,tools:[],text:'',thinking:''};
    }
    if(method==='sessions.model')return {model:{name:'fake'},levels:[]};
    if(method==='sessions.subagents')return [];
    throw new Error('unexpected operation: '+method);
  },
}});
registerHooks({
  resolve(id, ctx, next){
    if(id==='vue'||id==='@/contracts/commands')return {url:'phone:chat',shortCircuit:true};
    if(id==='@/lib/remote-routing')return next('../../lib/remote-routing.ts',ctx);
    return next(id,ctx);
  },
  load(url,ctx,next){
    if(url==='phone:chat')return {format:'module',shortCircuit:true,source:
      'export const {ref,watch,onMounted,onBeforeUnmount,onRemoteEvent,remoteCall}=globalThis.__phoneChat;'};
    return next(url,ctx);
  },
});
const {useRemoteChat}=await import('../src/components/remote/use-remote-chat.ts');
const settle=()=>new Promise(resolve=>setImmediate(resolve));

for (const mobile of [true,false]) test(`${mobile ? 'mobile' : 'desktop'}: stale controls stay inert across reconnect and a scope change until the current read completes`,async()=>{
  hold=null;
  const props=reactive({mobile,online:true,control:true,foreground:1,peerId:'p',target:{workspaceId:1,sessionId:2}});
  const chat=useRemoteChat(props);
  await mount();
  try {
    await settle();
    assert.ok(chat.fresh.value);
    props.online=false;await nextTick();
    assert.ok(!chat.fresh.value);
    hold=Promise.withResolvers();
    props.online=true;await nextTick();
    assert.ok(!chat.fresh.value);
    props.control=false;await nextTick();
    const old=hold;hold=Promise.withResolvers();
    props.control=true;await nextTick();
    old.resolve();await settle();
    assert.ok(!chat.fresh.value,'a previous grant cannot re-enable control');
    hold.resolve();await settle();
    assert.ok(chat.fresh.value);
    const event={peerId:'p',update:{sessionId:'2',seq:1,event:{type:'questions'}}};
    fail=true;receive(event);await settle();
    assert.ok(chat.error.value);
    calls.length=0;fail=false;receive({...event,update:{...event.update,seq:2}});await settle();
    assert.equal(chat.error.value,false);
    assert.deepEqual(calls,['sessions.historyPage','sessions.state','sessions.model','sessions.subagents']);
  } finally {unmount();}
});
