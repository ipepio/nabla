import { computed, ref } from 'vue';
import type { PermissionMode } from '../contracts/types';

const cycleOrder: PermissionMode[] = ['read', 'write', 'yolo'];

/** One verified mode per profile, not a component-local copy per composer. */
export function createPermissionMode(
  read: () => Promise<PermissionMode>,
  write: (mode: PermissionMode) => Promise<PermissionMode>,
) {
  const mode = ref<PermissionMode | null>(null);
  const saving = ref(false);
  let revision = 0;
  const next = computed(() => mode.value === null ? null :
    cycleOrder[(cycleOrder.indexOf(mode.value) + 1) % cycleOrder.length]);

  async function refresh() {
    if (saving.value) return;
    const request = ++revision;
    try {
      const verified = await read();
      if (request === revision) mode.value = verified;
    } catch {
      if (request === revision) mode.value = null;
    }
  }

  async function cycle() {
    if (saving.value) return;
    if (!next.value) return refresh();
    const current = mode.value;
    ++revision;
    saving.value = true;
    try {
      // A stale button must never advance from the wrong permission level.
      const actual = await read();
      mode.value = actual === current ? await write(next.value) : actual;
    } catch {
      mode.value = null;
    } finally {
      saving.value = false;
    }
  }
  return { mode, next, saving, refresh, cycle };
}
