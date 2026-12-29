<script setup lang="ts">
import { inject } from 'vue';
import { MonitorSmartphoneIcon, XIcon } from '@lucide/vue';
import { Button } from '@/components/ui/button';
import { t } from '@/lib/i18n';
import RemoteChat from './RemoteChat.vue';
import { REMOTE_DRAWER } from './desktop-drawer';

const drawer = inject(REMOTE_DRAWER)!;
const { active, current, drafts, registry: { foreground } } = drawer;
</script>

<template>
  <div v-if="active && current" class="flex min-h-0 min-w-0 flex-1 flex-col" data-remote-conversation>
    <header class="flex shrink-0 items-center gap-3 border-b px-5 py-2.5 text-xs">
      <MonitorSmartphoneIcon class="size-5 shrink-0 text-primary" />
      <div class="min-w-0 flex-1">
        <p class="truncate font-semibold" :title="current.peerId">
          {{ drawer.peer(current)?.name }} / {{ current.name }} / {{ active.title || `#${active.target.sessionId}` }}
        </p>
        <p role="status" class="truncate text-muted-foreground">
          {{ t('remote.drawer.remote') }} · {{ t(`remote.${drawer.connection(current.peerId)}`) }}
          <template v-if="drawer.online(current)"> · {{ t(drawer.control(current) ? 'remote.control' : 'remote.read') }}</template>
        </p>
      </div>
      <Button variant="ghost" size="icon-sm" :title="t('remote.drawer.back')" :aria-label="t('remote.drawer.back')" @click="drawer.leave"><XIcon /></Button>
    </header>
    <div class="mx-auto flex min-h-0 w-full max-w-5xl flex-1 flex-col px-5 py-4 text-sm">
      <RemoteChat :key="active.key" v-model:draft="drafts[active.key]" :peer-id="active.peerId" :target="active.target"
        :online="drawer.online(current)" :control="drawer.control(current)" :foreground="foreground" />
    </div>
  </div>
</template>
