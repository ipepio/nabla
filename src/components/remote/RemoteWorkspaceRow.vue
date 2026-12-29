<script setup lang="ts">
import { computed, inject, shallowRef, ref, watch } from 'vue';
import { ChevronRightIcon, FolderIcon, MessageSquareIcon, PlusIcon, PinOffIcon, RefreshCwIcon } from '@lucide/vue';
import { Button } from '@/components/ui/button';
import { t } from '@/lib/i18n';
import { remoteCall } from '@/contracts/commands';
import type { RemoteMethods } from '@/contracts/types';
import { REMOTE_DRAWER, spaceKey, type Shortcut } from './desktop-drawer';

const props = defineProps<{ pin: Shortcut }>();
const drawer = inject(REMOTE_DRAWER)!;
const { active, current, expanded, changed, starting, startError } = drawer;
const key = spaceKey(props.pin);
const open = computed(() => expanded.value.has(key));
const online = computed(() => drawer.online(props.pin));
const sessions = shallowRef<RemoteMethods['sessions.list'][1]>([]);
const loading = ref(false);
const error = ref(false);
const retry = ref(0);

// A hidden, collapsed or disconnected row owns neither a timer nor a response.
// A single request at a time; the next safety poll starts only after it settles.
watch([open, online, drawer.registry.foreground, retry, () => changed.value[key]], (_, __, cleanup) => {
  let stale = false;
  let timer: ReturnType<typeof setTimeout>;
  cleanup(() => { stale = true; clearTimeout(timer); });
  loading.value = false;
  error.value = false;
  if (!open.value || !online.value || document.hidden) return;
  const { peerId, id } = props.pin;
  async function load() {
    loading.value = true;
    try {
      const rows = await remoteCall(peerId, 'sessions.list', { workspaceId: id });
      if (stale) return;
      sessions.value = rows;
      error.value = false;
      const selected = active.value;
      if (selected && current.value === props.pin) {
        const row = rows.find(r => r.id === selected.target.sessionId);
        if (row && row.title !== selected.title) active.value = { ...selected, title: row.title };
      }
    } catch { if (!stale) error.value = true; }
    finally {
      if (!stale) {
        loading.value = false;
        timer = setTimeout(load, 15_000);
      }
    }
  }
  void load();
}, { immediate: true });
</script>

<template>
  <div class="rounded-lg border border-sidebar-border bg-card/60" :data-remote-workspace="key">
    <div class="flex items-center px-1.5 py-1 text-xs">
      <button class="flex min-w-0 flex-1 items-center gap-1.5 rounded-md px-1 py-2 text-start hover:bg-accent"
        :aria-expanded="open" @click="open ? expanded.delete(key) : expanded.add(key)">
        <ChevronRightIcon class="size-3 shrink-0" :class="{ 'rotate-90': open }" />
        <FolderIcon class="size-3.5 shrink-0 text-muted-foreground" />
        <span class="truncate font-medium" :title="pin.name">{{ pin.name }}</span>
      </button>
      <Button v-if="drawer.control(pin)" variant="ghost" size="icon-xs" :disabled="!!starting"
        :aria-label="t('remote.drawer.new', { name: pin.name })" :title="t('remote.new')" @click="drawer.start(pin)"><PlusIcon /></Button>
      <Button variant="ghost" size="icon-xs" :aria-label="t('remote.drawer.remove', { name: pin.name })"
        :title="t('remote.drawer.hide')" @click="drawer.remove(pin)"><PinOffIcon /></Button>
    </div>
    <p v-if="startError === key" role="alert" class="p-2 text-xs text-destructive">{{ t('remote.failed') }}</p>
    <div v-if="open" class="px-1.5 pb-1.5 text-xs">
      <div v-if="error" role="alert" class="flex items-center gap-1 p-1 text-destructive">
        {{ t('remote.failed') }}
        <Button size="icon-xs" variant="ghost" :aria-label="t('remote.reload')" @click="retry++"><RefreshCwIcon /></Button>
      </div>
      <p v-else-if="!sessions.length && online" class="px-2 py-2 text-muted-foreground" role="status">
        {{ t(loading ? 'remote.loading' : 'remote.noSessions') }}
      </p>
      <button v-for="row in sessions" :key="row.id" :disabled="!online || error"
        class="flex w-full items-center gap-2 rounded-md py-2 pr-2 pl-5 text-left hover:bg-accent disabled:opacity-50 aria-[current=page]:bg-accent aria-[current=page]:font-semibold"
        :aria-current="current === pin && active?.target.sessionId === row.id ? 'page' : undefined" @click="drawer.open(pin, row)">
        <MessageSquareIcon class="size-3.5 shrink-0 text-muted-foreground" />
        <span class="min-w-0 flex-1 truncate" :title="row.title || `#${row.id}`">{{ row.title || `#${row.id}` }}</span>
        <span v-if="online && row.live" class="size-2 rounded-full bg-primary" :aria-label="t('session.running')" />
      </button>
    </div>
  </div>
</template>
