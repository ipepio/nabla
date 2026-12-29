// Desktop navigation only. A shortcut is not a local workspace or a grant.
// Session titles, drafts, connection state and permissions never enter storage.
import { computed, ref, shallowRef, watch, type InjectionKey } from 'vue';
import { remoteCall } from '@/contracts/commands';
import type { RemoteMethods, RemoteTarget } from '@/contracts/types';
import { useRemotePeers } from '@/lib/remote-peers';
import { deviceState, remoteKey } from '@/lib/remote-routing';

type Space = RemoteMethods['workspaces.list'][1][number];
type Row = RemoteMethods['sessions.list'][1][number];
export interface Shortcut extends Space { peerId: string; pairedAt: number }
interface Selection {
  peerId: string;
  target: RemoteTarget;
  key: string;
  title: string | null;
}
const storageKey = 'nabla.sidebar.remote.v1';
export const spaceKey = (pin: Shortcut) => JSON.stringify([pin.peerId, pin.id]);
export const REMOTE_DRAWER: InjectionKey<ReturnType<typeof useRemoteDrawer>> = Symbol('remote drawer');

function restore() {
  const pins: Shortcut[] = [];
  try {
    const saved = JSON.parse(window.localStorage.getItem(storageKey) || '{}');
    for (const p of Array.isArray(saved.pins) ? saved.pins : []) {
      if (typeof p?.peerId !== 'string' || !p.peerId || typeof p.name !== 'string' ||
          !Number.isSafeInteger(p.id) || p.id < 1 || !Number.isSafeInteger(p.pairedAt) ||
          pins.some(item => spaceKey(item) === spaceKey(p))) continue;
      pins.push({ peerId: p.peerId, pairedAt: p.pairedAt, id: p.id, name: p.name });
    }
    return { pins, localsOpen: saved.localsOpen !== false };
  } catch { return { pins, localsOpen: true }; }
}

export function useRemoteDrawer() {
  const saved = restore();
  const pins = shallowRef(saved.pins);
  const localsOpen = ref(saved.localsOpen);
  const remoteOpen = ref(false);
  // The dialog, the left rail and the active chat share a single status loop.
  const registry = useRemotePeers(() => remoteOpen.value || pins.value.length > 0);
  const { status, failed } = registry;
  const peers = computed(() => status.value?.config.outboundPeers ?? []);
  const active = shallowRef<Selection | null>(null);
  const drafts = ref<Record<string, string>>({});
  const expanded = ref(new Set<string>());
  const starting = ref('');
  const startError = ref('');
  const changed = ref<Record<string, number>>({});
  let navigation = 0;

  function find(peerId: string, id: number) {
    return pins.value.find(p => p.peerId === peerId && p.id === id);
  }
  const current = computed(() => active.value && find(active.value.peerId, active.value.target.workspaceId));
  const peer = (p: Shortcut) => peers.value.find(x => x.peerId === p.peerId && x.pairedAt === p.pairedAt);
  const connection = (id: string) => deviceState(failed.value ? null : status.value, id);
  const online = (p: Shortcut) => !!peer(p) && connection(p.peerId) === 'connected';
  const control = (p: Shortcut) => online(p) && peer(p)?.scope === 'control';

  watch([pins, localsOpen], () => {
    try { window.localStorage.setItem(storageKey, JSON.stringify({ pins: pins.value, localsOpen: localsOpen.value })); }
    catch { /* Restricted webview: keep the current layout in memory. */ }
  });

  function leave() {
    navigation++;
    active.value = null;
    startError.value = '';
  }
  function remove(pin: Shortcut) {
    if (current.value === pin) leave();
    pins.value = pins.value.filter(p => p !== pin);
    expanded.value.delete(spaceKey(pin));
    delete changed.value[spaceKey(pin)];
    for (const key of Object.keys(drafts.value)) {
      const [owner, id] = JSON.parse(key);
      if (owner === pin.peerId && id === pin.id) delete drafts.value[key];
    }
  }
  // An unsuccessful status read is not proof of unlinking. An authoritative
  // removal or a new pairing invalidates old shortcuts and unsent drafts.
  watch(status, next => {
    if (!next || next.error) return;
    for (const pin of pins.value) if (!peer(pin)) remove(pin);
  });

  // Only a successful list from this workstation may retire or rename a pin.
  // Failed reads, disconnections and changes on another workstation do not.
  function reconcile(peerId: string, spaces: Space[]) {
    if (connection(peerId) !== 'connected') return;
    const names = new Map(spaces.map(space => [space.id, space.name]));
    for (const pin of pins.value) {
      if (pin.peerId !== peerId) continue;
      const name = names.get(pin.id);
      if (name === undefined) remove(pin);
      else if (name !== pin.name) pins.value = pins.value.map(p => p === pin ? { ...pin, name } : p);
    }
  }

  function toggle(peerId: string, space: Space) {
    const old = find(peerId, space.id);
    if (old) return remove(old);
    const owner = peers.value.find(p => p.peerId === peerId);
    if (!owner || connection(peerId) !== 'connected') return;
    const pin = { peerId, pairedAt: owner.pairedAt, id: space.id, name: space.name };
    pins.value = [...pins.value, pin];
    expanded.value.add(spaceKey(pin));
  }
  function open(pin: Shortcut, row: Pick<Row,'id'|'title'>) {
    if (!online(pin) || !pins.value.includes(pin)) return;
    navigation++;
    const target = { workspaceId: pin.id, sessionId: row.id };
    const key = remoteKey(pin.peerId, target);
    active.value = { peerId: pin.peerId, target, key, title: row.title };
    expanded.value.add(spaceKey(pin));
    remoteOpen.value = false;
    startError.value = '';
  }
  async function start(pin: Shortcut, stillSelected: () => boolean = () => true) {
    if (starting.value || !control(pin) || !pins.value.includes(pin)) return;
    const key = spaceKey(pin);
    const ticket = ++navigation;
    starting.value = key;
    startError.value = '';
    try {
      const target = await remoteCall(pin.peerId, 'sessions.start', { workspaceId: pin.id });
      if (target.workspaceId !== pin.id) throw new Error('Wrong workspace');
      if (!pins.value.includes(pin)) return;
      changed.value[key] = (changed.value[key] ?? 0) + 1;
      if (ticket === navigation && stillSelected()) open(pin, { id: target.sessionId, title: null });
    } catch { if (ticket === navigation && stillSelected()) startError.value = key; }
    finally { starting.value = ''; }
  }
  return { pins, localsOpen, remoteOpen, registry, active, drafts, current, starting, startError,
    expanded, changed, peer, connection, online, control, toggle, find, reconcile, remove, open, leave, start };
}
