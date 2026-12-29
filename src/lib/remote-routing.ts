// A session row ID is local to one workstation. Never pass it to the local session store.
import type { RemoteEvent, RemoteStatus, RemoteTarget } from '../contracts/types';

export function remoteKey(peer: string, target: RemoteTarget) {
  return JSON.stringify([peer, target.workspaceId, target.sessionId]);
}
export function deviceState(s: Pick<RemoteStatus,'connected'|'reconnecting'> | null, id: string): 'connected' | 'reconnecting' | 'offline' {
  if (s?.connected.includes(id)) return 'connected';
  return s?.reconnecting.includes(id) ? 'reconnecting' : 'offline';
}
export function acceptsUpdate(id:string, target:RemoteTarget, e:RemoteEvent) {
  return id === e.peerId && e.update.sessionId === String(target.sessionId);
}
