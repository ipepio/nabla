// Foreground gate (M6). Installed before the app mounts so its listeners run first:
// going to the background closes the lock, and while the lock is closed the return to
// the foreground (and `online`) is held back from the remote layer, so no reconnect or
// resync happens before the owner unlocks. `release()` replays the held event.
export interface ForegroundGate { release(): void; dispose(): void }

export function installForegroundGate(
  doc: EventTarget & { hidden: boolean },
  win: EventTarget,
  hooks: { locked: () => boolean; hidden: () => void },
): ForegroundGate {
  let held = false;
  const hold = (event: Event) => {
    if (!hooks.locked()) return;
    held = true;
    event.stopImmediatePropagation();
  };
  const visibility = (event: Event) => {
    if (doc.hidden) { hooks.hidden(); return; }
    hold(event);
  };
  doc.addEventListener('visibilitychange', visibility);
  win.addEventListener('online', hold);
  return {
    release() {
      if (!held || hooks.locked()) return;
      held = false;
      doc.dispatchEvent(new Event('visibilitychange'));
    },
    dispose() {
      doc.removeEventListener('visibilitychange', visibility);
      win.removeEventListener('online', hold);
    },
  };
}
