<script setup lang="ts">
import { computed, onMounted, onBeforeUnmount, provide, ref, watch } from 'vue';
import RemotePanel from './components/remote/RemotePanel.vue';
import MobileLock from './components/mobile/MobileLock.vue';
import MobileSettings from './components/mobile/MobileSettings.vue';
import { remoteResume } from './contracts/commands';
import { MOBILE_CHAT } from './lib/mobile-context';
import type { ForegroundGate } from './lib/mobile-foreground';
import { appLock, chatContext, settings, setChatVisible } from './lib/mobile-app';
import { textScale } from './lib/mobile-settings';
import { usePhoneGestures } from './lib/mobile-gestures';
import { t } from './lib/i18n';

const props = defineProps<{ gate: ForegroundGate }>();
provide(MOBILE_CHAT, chatContext);

// Settings sit beside the remote screens, which stay mounted (drafts, scroll, open chat).
const view = ref<'remote' | 'settings'>('remote');
watch(view, next => setChatVisible(next === 'remote'), { flush: 'sync' });
const panel = ref<InstanceType<typeof RemotePanel> | null>(null);
// Leaving settings by choosing a workstation (or pairing, with '') opens it in the panel.
function showWorkstation(peerId: string) {
  panel.value?.show(peerId);
  view.value = 'remote';
}
const locked = computed(() => appLock.status.value !== 'unlocked');
// Nothing remote mounts, polls or reconnects before the first unlock.
const opened = ref(!locked.value);
const { pulled, begin, move, end, reset } = usePhoneGestures(
  () => void panel.value?.refreshPhone(), () => !locked.value && view.value==='remote',
);
// WKWebView exposes Dynamic Type via -apple-system-body. Measure it separately
// so spacing and tap targets don't shrink with text and changes apply live.
const bodyType = ref<HTMLElement>();
const systemScale = ref(1);
const scale = computed(()=>textScale(settings.value.textSize)*systemScale.value);
let observer: ResizeObserver | undefined;
function measureType(){
  if(bodyType.value && CSS.supports('font','-apple-system-body')) {
    const size=parseFloat(getComputedStyle(bodyType.value).fontSize);
    if(size>0)systemScale.value=Math.max(.9,Math.min(1.6,size/17));
  }
}
watch(locked, isLocked => {
  if (isLocked) {
    reset();
    document.querySelectorAll<HTMLDialogElement>('.nabla-mobile dialog[open]').forEach(el=>el.close());
    return;
  }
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
  measureType();
  observer=new ResizeObserver(measureType);
  if(bodyType.value)observer.observe(bodyType.value);
  document.addEventListener('visibilitychange',measureType);
  viewport?.addEventListener('resize',resize);
  viewport?.addEventListener('scroll',resize);
});
onBeforeUnmount(()=>{
  observer?.disconnect();
  document.removeEventListener('visibilitychange',measureType);
  viewport?.removeEventListener('resize',resize);
  viewport?.removeEventListener('scroll',resize);
  props.gate.dispose();
});
</script>
<template>
  <main class="nabla-mobile fixed inset-x-0 flex flex-col overflow-hidden bg-background text-foreground antialiased"
    :class="{'m-compact':height<520,'m-large':scale>1.2}" :style="{height:`${height}px`,top:`${top}px`,'--m-height':`${height}px`,'--m-top':`${top}px`,'--m-scale':scale}"
    @touchstart.passive="begin" @touchmove.passive="move" @touchend.passive="end" @touchcancel="reset">
    <span ref="bodyType" aria-hidden="true" class="m-body-type invisible absolute pointer-events-none">M</span>
    <span v-if="pulled" role="status" class="absolute inset-x-0 top-[calc(env(safe-area-inset-top)+8px)] z-20 mx-auto w-fit rounded-full border bg-card px-4 py-2 text-sm text-primary shadow-md">{{ t('mobile.refresh.release') }}</span>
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
