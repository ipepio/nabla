// Poll the small local connection registry only while a related surface is on screen.
import { onMounted, onBeforeUnmount, shallowRef, ref, watch } from 'vue';
import { remoteResume, remoteStatus } from '../contracts/commands';
import type { RemoteStatus } from '../contracts/types';

export function useRemotePeers(enabled: () => boolean = () => true) {
  const status = shallowRef<RemoteStatus|null>(null);
  const failed = ref(false);
  const foreground = ref(0);
  let revision = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let disposed = false;
  async function refresh() {
    clearTimeout(timer);
    if (disposed || !enabled() || document.hidden) return;
    const ticket=++revision;
    try {
      const next = await remoteStatus();
      if (ticket !== revision) return;
      status.value = next;
      failed.value = !!next.error;
    } catch {
      if (ticket === revision) failed.value = true;
    } finally {
      if (ticket === revision && !disposed) timer=setTimeout(refresh, 1500);
    }
  }
  watch(enabled, active => {
    if (active) void refresh();
    else { clearTimeout(timer); revision++; status.value=null; failed.value=false; }
  });
  function resume() {
    if(!enabled()) return;
    if(document.hidden) { clearTimeout(timer); revision++; failed.value=true; return; }
    foreground.value++;
    void remoteResume().catch(()=>{failed.value=true;}).finally(refresh);
  }
  onMounted(()=>{
    document.addEventListener('visibilitychange',resume);
    window.addEventListener('online',resume);
    void refresh();
  });
  onBeforeUnmount(()=>{
    disposed=true; revision++;
    clearTimeout(timer);
    document.removeEventListener('visibilitychange',resume);
    window.removeEventListener('online',resume);
  });
  return {status,failed,refresh,foreground};
}
