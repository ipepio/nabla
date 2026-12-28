import { computed, onBeforeUnmount, ref, shallowRef, watch, type Ref } from 'vue';
import { mobilePosition, onRemoteEvent, remoteCall } from '@/contracts/commands';
import { recentSessions, splitRuns } from '@/lib/mobile-presentation';
import type { MobilePosition, RemoteBoard, RemoteMethods, RemoteStatus } from '@/contracts/types';

type Rows = RemoteMethods['sessions.list'][1];
type Recent = MobilePosition & {rows: Rows; name: string};

// Only the two IDs survive a launch. Fetch titles from a currently linked, connected
// host; never paint the previous host's rows while another request is outstanding.
export function useMobileLocation(status: Ref<RemoteStatus|null>, failed:Ref<boolean>, selected:Ref<string>, foreground:Ref<number>) {
  const last = shallowRef<MobilePosition|null>(null);
  const recent = shallowRef<Recent|null>(null);
  const version=ref(0);
  const owner=computed(()=>{
    const id=last.value?.peerId;
    return id && !failed.value && status.value?.config.outboundPeers.some(p=>p.peerId===id)
      && status.value.connected.includes(id) ? id : '';
  });
  const rows=computed(()=>recentSessions(recent.value,owner.value,last.value?.workspaceId??null));
  let saved:Promise<unknown>=Promise.resolve();
  let touched=false;
  function remember(value: MobilePosition|null){
    touched=true;
    if(value?.peerId===last.value?.peerId && value?.workspaceId===last.value?.workspaceId)return;
    last.value=value;
    saved=saved.then(()=>mobilePosition(value)).catch(()=>{});
  }
  void mobilePosition().then(hint=>{if(!touched && hint)last.value=hint;}).catch(()=>{});
  watch([last,status],([hint,s])=>{
    if(hint && s && !s.error && !s.config.outboundPeers.some(p=>p.peerId===hint.peerId))remember(null);
  });
  watch([owner,selected,foreground,version,last],async ([peer,id,,,hint],_,cleanup)=>{
    recent.value=null;
    if(!hint || !peer || id || document.hidden)return;
    let stale=false;
    cleanup(()=>{stale=true;});
    try {
      const spaces=await remoteCall(peer,'workspaces.list',null);
      if(stale)return;
      const workspace=spaces.find(w=>w.id===hint.workspaceId);
      if(!workspace){remember(null);return;}
      const sessions=await remoteCall(peer,'sessions.list',{workspaceId:workspace.id});
      if(!stale)recent.value={...hint,name:workspace.name,rows:sessions.slice(0,3)};
    } catch { /* A hint is optional, never a reason to block manual selection. */ }
  },{immediate:true});
  return {last,remember,recent,rows,refresh:()=>version.value++};
}

// Host v1 supplies paginated summaries. Only display the count known for the
// latest page; detail reads and control always remain in useRemoteTasks.
export function useMobileAttention(scope:()=>MobilePosition|null, foreground:Ref<number>) {
  const count=ref(0);
  const more=ref(false);
  const revision=ref(0);
  let off:(()=>void)|undefined;
  let disposed=false;
  let scheduled:ReturnType<typeof setTimeout>|undefined;
  function update(board:RemoteBoard){
    count.value=splitRuns(board.runs).waiting.length;
    more.value=!!board.before;
  }
  const location=computed(scope);
  watch([location,foreground,revision],async ([where],previous,cleanup)=>{
    if(where?.peerId!==previous[0]?.peerId || where?.workspaceId!==previous[0]?.workspaceId){
      count.value=0;
      more.value=false;
    }
    if(!where || document.hidden)return;
    let stale=false;
    cleanup(()=>{stale=true;});
    try{
      const board=await remoteCall(where.peerId,'tasks.list',{workspaceId:where.workspaceId,before:null});
      if(!stale)update(board);
    }catch{if(!stale)count.value=0;}
  });
  void onRemoteEvent(({peerId,update})=>{
    const where=location.value;
    if(!where || peerId!==where.peerId || document.hidden || scheduled!==undefined)return;
    const e=update.event;
    if(e.type==='resync_required' || (e.type==='tasks_changed' && e.workspaceId===where.workspaceId)){
      scheduled=setTimeout(()=>{scheduled=undefined;revision.value++;},350);
    }
  }).then(release=>{if(disposed)release();else off=release;}).catch(()=>{});
  onBeforeUnmount(()=>{disposed=true;clearTimeout(scheduled);off?.();});
  return {count,more,refresh:()=>revision.value++};
}
