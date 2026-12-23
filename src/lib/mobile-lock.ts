// Local app lock (M6). The native side decides how the phone authenticates; this module
// only keeps the gate: locked at launch and after background when enabled, one prompt
// at a time, and a failed or cancelled prompt never opens the gate.
import { ref } from 'vue';

export type LockStatus = 'unlocked' | 'locked' | 'authenticating';

export function createAppLock(authenticate: () => Promise<void>) {
  const status = ref<LockStatus>('unlocked');
  const failed = ref(false);
  let pending: Promise<boolean> | null = null;

  /** One system prompt at a time; concurrent callers share its outcome. */
  function verify(): Promise<boolean> {
    if (pending) return pending;
    failed.value = false;
    pending = authenticate()
      .then(() => true, () => { failed.value = true; return false; })
      .finally(() => { pending = null; });
    return pending;
  }

  /** Close the gate. A prompt in flight keeps its own outcome: its result decides. */
  function lock() {
    if (status.value === 'unlocked') status.value = 'locked';
  }

  async function unlock(): Promise<boolean> {
    if (status.value === 'unlocked') return true;
    status.value = 'authenticating';
    const ok = await verify();
    status.value = ok ? 'unlocked' : 'locked';
    return ok;
  }

  /** Turning the lock on or off asks first, so neither change happens behind the owner. */
  function confirm(): Promise<boolean> {
    return verify();
  }

  return { status, failed, lock, unlock, confirm };
}

export type AppLock = ReturnType<typeof createAppLock>;

/** A turn finished: the session went from working to idle. */
export function turnEnded(previous: boolean | undefined, current: boolean): boolean {
  return previous === true && !current;
}

/**
 * The generic local notice is opt-in and only useful when the phone is not showing
 * Nabla; in the foreground the chat already shows the result.
 */
export function shouldNotifyTurnEnd(previous: boolean | undefined, current: boolean,
  options: { enabled: boolean; hidden: boolean; locked: boolean }): boolean {
  return turnEnded(previous, current) && options.enabled && (options.hidden || options.locked);
}
