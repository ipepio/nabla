import type { RemoteMethods, SessionModelInfo } from '../../contracts/types';

// RuntimeStatus describes the *process*. Even get_available_thinking_levels
// leaves it running. The authoritative queue snapshot reports turn occupancy.
export function phoneBusy(state:{status:string;busy:boolean;questions:readonly unknown[];tools:readonly string[]}|null){
  return !!state && (state.status==='spawning' || state.busy || state.questions.length>0 || state.tools.length>0);
}
export function modelKey(m:Pick<SessionModelInfo,'provider'|'id'>){return JSON.stringify([m.provider,m.id]);}
export function sameModel(a:SessionModelInfo, b:SessionModelInfo) {
  return a.provider===b.provider && a.id===b.id;
}
export function modelChoices(models:SessionModelInfo[], current:SessionModelInfo|undefined){
  const seen=new Set<string>();
  return models.filter(m=>{
    const key=modelKey(m);
    if(!m.provider || !m.id || (current && sameModel(m,current)) || seen.has(key))return false;
    seen.add(key);
    return true;
  });
}
export function modelAvailability(control:boolean,busy:boolean,supported:boolean|undefined,choices:SessionModelInfo[]){
  if(!control)return 'read';
  if(busy)return 'busy';
  // v1 hosts predate the flag but already support the model methods.
  if(supported===false)return 'unsupported';
  return choices.length?'ready':'empty';
}
export function folderAvailability(control:boolean,info:Pick<RemoteMethods['host.info'][1],'workspacePicker'|'workspaceAccess'>){
  if(!control)return 'read';
  if(info.workspacePicker!==true)return 'unsupported';
  return info.workspaceAccess===true?'ready':'grant';
}
