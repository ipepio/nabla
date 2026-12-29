<script setup lang="ts">
import { computed, inject, ref, watch } from 'vue';
import { remoteCall } from '@/contracts/commands';
import { ChevronRightIcon, MonitorSmartphoneIcon } from '@lucide/vue';
import { t } from '@/lib/i18n';
import { REMOTE_DRAWER, spaceKey, type Shortcut } from './desktop-drawer';
import RemoteWorkspaceRow from './RemoteWorkspaceRow.vue';

const drawer = inject(REMOTE_DRAWER)!;
const collapsed = ref(new Set<string>());
const groups = computed(() => {
  const result = new Map<string, Shortcut[]>();
  for (const pin of drawer.pins.value) {
    if (!result.has(pin.peerId)) result.set(pin.peerId, []);
    result.get(pin.peerId)!.push(pin);
  }
  return Array.from(result, ([id, pins]) => ({ id, pins, peer: drawer.peer(pins[0]), state: drawer.connection(id) } as const));
});

// One list per connected host at restore/reconnect, not one per open workspace
// or every 1.5 s status tick. The manager owns its own list while open.
const hosts = computed(() => drawer.remoteOpen.value ? '' : JSON.stringify(
  groups.value.filter(g => g.state === 'connected').map(g => g.id),
));
watch([hosts, drawer.registry.foreground], ([ids], _, cleanup) => {
  if (!ids || document.hidden) return;
  let stale = false;
  cleanup(() => { stale = true; });
  for (const id of JSON.parse(ids) as string[]) {
    void remoteCall(id, 'workspaces.list', null).then(rows => {
      if (!stale) drawer.reconcile(id, rows);
    }).catch(() => { /* Keep saved labels during transient failures. */ });
  }
}, { immediate: true });
</script>

<template>
  <section v-for="group in groups" :key="group.id" class="shrink-0 space-y-1.5 px-0.5 group-data-[collapsible=icon]:hidden">
    <button class="flex w-full items-center gap-1.5 rounded-md px-1 py-2 text-start hover:bg-accent" :aria-expanded="!collapsed.has(group.id)"
      @click="collapsed.has(group.id) ? collapsed.delete(group.id) : collapsed.add(group.id)">
      <ChevronRightIcon class="size-3 shrink-0" :class="{ 'rotate-90': !collapsed.has(group.id) }" />
      <MonitorSmartphoneIcon class="size-4 shrink-0 text-primary" />
      <span class="min-w-0 flex-1">
        <span class="block truncate text-xs font-semibold" :title="group.id">{{ group.peer?.name || group.id.slice(0, 8) }}</span>
        <span class="block truncate text-[10px] text-muted-foreground">{{ t('remote.drawer.remote') }} · {{ t(`remote.${group.state}`) }}</span>
      </span>
      <span class="size-2 shrink-0 rounded-full" :class="group.state === 'connected' ? 'bg-success' : group.state === 'reconnecting' ? 'bg-warning' : 'bg-muted-foreground'" />
    </button>
    <template v-if="!collapsed.has(group.id)">
      <RemoteWorkspaceRow v-for="pin in group.pins" :key="spaceKey(pin)" :pin="pin" />
    </template>
  </section>
</template>
