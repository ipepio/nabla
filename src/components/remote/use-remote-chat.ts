// One controller per (peer, workspace, session). Reconnection reloads the workstation snapshot,
// never replays controls. Dispose invalidates every outstanding read.
import { onBeforeUnmount, onMounted, ref, watch } from 'vue';
import { remoteCall, onRemoteEvent } from '@/contracts/commands';
import type { HistoryCursor, RemoteEvent, RemoteMethods, RemoteState, RemoteTarget, TranscriptMessage } from '@/contracts/types';
import { acceptsUpdate } from '@/lib/remote-routing';

export function useRemoteChat(props:{peerId:string;target:RemoteTarget;online:boolean;foreground:number;mobile?:boolean;control?:boolean},
  onHiddenReady?: () => void) {
  const {peerId,target}=props;
  const messages=ref<TranscriptMessage[]>([]);
  const before=ref<HistoryCursor|null>(null);
  const state=ref<RemoteState|null>(null);
  const error=ref(false);
  const fresh=ref(false);
  const loading=ref(false);
  const info=ref<RemoteMethods['sessions.model'][1]|null>(null);
  const models=ref<RemoteMethods['models.list'][1]>([]);
  const children=ref<RemoteMethods['sessions.subagents'][1]>([]);
  const text=ref('');
  const thinking=ref('');
  const tool=ref('');
  let off:(()=>void)|undefined;
  let disposed=false;
  let revision=0;
  let streaming=0;
  let last=0;
  let checking=false;
  let timer:ReturnType<typeof setTimeout>|undefined;
  let poll:ReturnType<typeof setInterval>|undefined;
  function valid(r:number){return r===revision && !disposed && props.online;}
  async function snapshot(r:number){
    const at=streaming;
    const current=await remoteCall(peerId,'sessions.state',target);
    if(!valid(r))return;
    state.value=current;
    if(at===streaming){
      text.value=current.text;
      thinking.value=current.thinking;
      tool.value=current.tools.join(', ');
    }
  }
  async function check(){
    if(!props.online || document.hidden || disposed || checking || loading.value)return;
    // A successful state poll alone cannot repair missing history/model data. Retry
    // only the authoritative reads, and keep mutations disabled until they all land.
    if(props.mobile && error.value) return load();
    const r=revision;
    checking=true;
    const wasBusy=state.value?.busy;
    try {
      await snapshot(r);
      if(valid(r) && wasBusy!==state.value?.busy) schedule();
    } catch {if(valid(r))error.value=true;}
    finally{checking=false;}
  }
  async function load(older=false,details=true){
    if(!props.online || disposed || (older && (!before.value || loading.value)))return;
    const r=++revision;
    if(!props.mobile) error.value=false;
    loading.value=true;
    try {
      const page=await remoteCall(peerId,'sessions.historyPage',{target,before:older?before.value:null});
      if(!valid(r))return;
      messages.value=older?[...page.messages,...messages.value]:page.messages;
      before.value=page.before;
      if(older)return;
      await snapshot(r);
      if(!valid(r) || (!details && info.value && (!props.mobile || fresh.value)))return;
      const [model,subagents]=await Promise.all([
        remoteCall(peerId,'sessions.model',target),
        remoteCall(peerId,'sessions.subagents',target),
      ]);
      if(valid(r)){
        info.value=model;children.value=subagents;
        if(props.mobile){error.value=false;fresh.value=true;}
      }
    }catch{if(valid(r))error.value=true;}
    finally{if(valid(r))loading.value=false;}
  }
  async function listModels() {
    if(!props.online || models.value.length)return;
    const r=revision;
    try{const rows=await remoteCall(peerId,'models.list',null);if(valid(r))models.value=rows;}
    catch{if(valid(r))error.value=true;}
  }
  let detailsDue=false;
  function schedule(details=true){
    detailsDue ||= details;
    if(timer!==undefined)return;
    timer=setTimeout(()=>{
      timer=undefined;
      if(loading.value){schedule(false);return;}
      const full=detailsDue;
      detailsDue=false;
      void load(false,full);
    },180);
  }
  function receive(e:RemoteEvent){
    if(disposed || e.peerId!==peerId || !props.online)return;
    if(document.hidden){
      // A suspended client may miss this entirely. Never refresh or render a
      // background transcript; only signal the open session's terminal status.
      if(onHiddenReady && acceptsUpdate(peerId,target,e) && e.update.event.type==='status'
         && e.update.event.status==='ready') onHiddenReady();
      return;
    }
    const {seq,event}=e.update;
    const missed=last>0 && seq!==last+1;
    last=seq;
    if(missed || event.type==='resync_required' || event.type==='changed') schedule();
    if(!acceptsUpdate(peerId,target,e))return;
    switch(event.type){
      case 'text_delta': text.value=(text.value+(event.delta??'')).slice(-131072);streaming++;break;
      case 'thinking_delta': thinking.value=(thinking.value+(event.delta??'')).slice(-65536);streaming++;break;
      case 'tool':tool.value=event.toolName??'';break;
      case 'tool_end':tool.value='';break;
      case 'questions': void check();break;
      case 'agent_start': schedule(false);break;
      default:schedule();
    }
  }
  onMounted(async()=>{
    poll=setInterval(()=>void check(),3500);
    try {
      const release=await onRemoteEvent(receive);
      if(disposed){release();return;}
      off=release;
      void load();
    }catch{error.value=true;}
  });
  watch([()=>props.online,()=>props.foreground,()=>props.mobile && props.control],()=>{
    if(props.mobile){
      fresh.value=false;
      models.value=[];
      clearTimeout(timer);timer=undefined;detailsDue=false;
    }
    revision++;last=0;loading.value=false;
    if(props.online) void load();
  });
  onBeforeUnmount(()=>{disposed=true;revision++;off?.();clearTimeout(timer);clearInterval(poll);});
  return {state,info,models,children,messages,before,text,thinking,tool,error,loading,load,listModels,fresh};
}
