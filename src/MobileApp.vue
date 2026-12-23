<script setup lang="ts">
import { computed, onMounted, onBeforeUnmount, provide, ref, watch } from 'vue';
import RemotePanel from './components/remote/RemotePanel.vue';
import MobileLock from './components/mobile/MobileLock.vue';
import MobileSettings from './components/mobile/MobileSettings.vue';
import { remoteResume } from './contracts/commands';
import { MOBILE_CHAT } from './lib/mobile-context';
import type { ForegroundGate } from './lib/mobile-foreground';
import { appLock, chatContext, settings } from './lib/mobile-app';
import { textScale } from './lib/mobile-settings';

const props = defineProps<{ gate: ForegroundGate }>();
provide(MOBILE_CHAT, chatContext);

// Settings sit beside the remote screens, which stay mounted (drafts, scroll, open chat).
const view = ref<'remote' | 'settings'>('remote');
const panel = ref<InstanceType<typeof RemotePanel> | null>(null);
// Leaving settings by choosing a workstation (or pairing, with '') opens it in the panel.
function showWorkstation(peerId: string) {
  panel.value?.show(peerId);
  view.value = 'remote';
}
const locked = computed(() => appLock.status.value !== 'unlocked');
// Nothing remote mounts, polls or reconnects before the first unlock.
const opened = ref(!locked.value);
watch(locked, isLocked => {
  if (isLocked) return;
  if (!opened.value) { opened.value = true; void remoteResume().catch(() => {}); }
  props.gate.release();
});

// Track the visual viewport so the composer rides above the iOS keyboard.
const viewport = window.visualViewport;
const height = ref(viewport?.height ?? innerHeight);
const top = ref(viewport?.offsetTop ?? 0);
function resize() {
  height.value = viewport?.height ?? innerHeight;
  top.value = viewport?.offsetTop ?? 0;
}
onMounted(()=>{
  viewport?.addEventListener('resize',resize);
  viewport?.addEventListener('scroll',resize);
});
onBeforeUnmount(()=>{
  viewport?.removeEventListener('resize',resize);
  viewport?.removeEventListener('scroll',resize);
  props.gate.dispose();
});
</script>
<template>
  <main class="nabla-mobile fixed inset-x-0 flex flex-col overflow-hidden bg-background text-foreground antialiased"
    :class="{'m-compact':height<520}" :style="{height:`${height}px`,top:`${top}px`,'--m-scale':textScale(settings.textSize)}">
    <div class="flex min-h-0 flex-1 flex-col" :inert="locked" :aria-hidden="locked">
      <RemotePanel v-if="opened" v-show="view==='remote'" ref="panel" mobile @settings="view='settings'" />
      <MobileSettings v-if="view==='settings'" :status="panel?.status ?? null" :failed="panel?.failed ?? false" @close="view='remote'" @show="showWorkstation" />
    </div>
    <MobileLock v-if="locked" />
  </main>
</template>
<style scoped>
/* Side insets live here; top and bottom insets belong to the bars that touch them. */
main {
  padding-left: env(safe-area-inset-left);
  padding-right: env(safe-area-inset-right);
}
</style>
