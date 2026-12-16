import { ref, watch } from "vue";

type Subscribe = (notify: () => void) => () => void;
interface Surface {
  visible(): boolean;
  covered(): boolean;
  onVisibility: Subscribe;
  onOverlay: Subscribe;
}

const overlay = '[role="dialog"], [role="alertdialog"], [data-slot="dialog-overlay"], [data-slot="alert-dialog-overlay"]';
const browser: Surface = {
  visible: () => document.visibilityState !== "hidden",
  covered: () => document.querySelector(overlay) !== null,
  onVisibility(notify) {
    document.addEventListener("visibilitychange", notify);
    return () => document.removeEventListener("visibilitychange", notify);
  },
  onOverlay(notify) {
    if (typeof MutationObserver === "undefined" || !document.body) return () => {};
    // Reka portals are direct body children. Streaming chat mutations are not.
    const observer = new MutationObserver(notify);
    observer.observe(document.body, { childList: true });
    return () => observer.disconnect();
  },
};

/** A covered pane watches only for dialog dismissal. A parked pane has no DOM
 * observers at all. Recheck overlays before exposing a native view on wake. */
export function browserActivity(drawn: () => boolean, surface = browser) {
  const active = ref(false);
  let dispose: (() => void) | null = null;
  function start() {
    if (dispose) return;
    const visible = ref(surface.visible());
    const off = surface.onVisibility(() => { visible.value = surface.visible(); });
    const stop = watch(() => visible.value && drawn(), (canDraw, _, cleanup) => {
      if (!canDraw) {
        active.value = false;
        return;
      }
      let listening = true;
      const check = () => { if (listening) active.value = !surface.covered(); };
      const disconnect = surface.onOverlay(check);
      cleanup(() => { listening = false; disconnect(); });
      check();
    }, { flush: "sync", immediate: true });
    dispose = () => {
      stop();
      off();
      active.value = false;
      dispose = null;
    };
  }
  return { active, start, stop: () => dispose?.() };
}

/** Serialize visibility within each view, not across tabs. Native views can be
 * born visible, so only a confirmed hide can suppress a subsequent hide. */
export function visibilityRequests(send: (id: string, visible: boolean) => Promise<void>) {
  const requests = new Map<string, { visible: boolean; done: Promise<void> }>();
  function set(id: string, visible: boolean): Promise<void> {
    const previous = requests.get(id);
    if (previous?.visible === visible) return previous.done;
    const deliver = () => send(id, visible);
    const done = previous ? previous.done.then(deliver, deliver) : deliver();
    requests.set(id, { visible, done });
    void done.catch(() => {
      if (requests.get(id)?.done === done) requests.delete(id);
    });
    return done;
  }
  return { set, forget: (id: string) => requests.delete(id), clear: () => requests.clear() };
}
