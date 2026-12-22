<script setup lang="ts">
import { onMounted, onBeforeUnmount, ref } from 'vue';
import RemotePanel from './components/remote/RemotePanel.vue';
import { t } from './lib/i18n';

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
});
</script>
<template>
  <main class="fixed inset-x-0 flex flex-col gap-3 bg-background text-foreground" :style="{height:`${height}px`,top:`${top}px`}">
    <header class="flex items-baseline gap-2">
      <h1 class="text-xl font-semibold tracking-tight">Nabla</h1>
      <span class="text-sm text-muted-foreground">{{ t('remote.title') }}</span>
    </header>
    <RemotePanel mobile />
  </main>
</template>
<style scoped>
main {
  padding: calc(env(safe-area-inset-top) + 12px) calc(env(safe-area-inset-right) + 14px)
           max(10px, env(safe-area-inset-bottom)) calc(env(safe-area-inset-left) + 14px);
}
main :deep(input),main :deep(textarea) {font-size:16px;}
main :deep(button) {min-height:44px;}
</style>
