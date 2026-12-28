<script setup lang="ts">
// Keep the sheet inside the phone's theme and type scale. A native dialog traps
// focus, restores the trigger on close, and handles Escape without a route change.
import { onBeforeUnmount, onMounted, ref } from 'vue';
import { XIcon } from '@lucide/vue';
import { Button } from '@/components/ui/button';
import { t } from '@/lib/i18n';
defineProps<{ title: string }>();
const emit=defineEmits<{ close: [] }>();
const sheet=ref<HTMLDialogElement>();
function hide(){ if(document.hidden) sheet.value?.close(); }
onMounted(()=>{
  sheet.value?.showModal();
  document.addEventListener('visibilitychange',hide);
});
onBeforeUnmount(()=>{
  document.removeEventListener('visibilitychange',hide);
  sheet.value?.close();
});
</script>
<template>
  <dialog ref="sheet" class="m-sheet fixed inset-x-0 top-auto mx-auto mt-auto mb-0 max-h-none w-full max-w-lg overflow-hidden rounded-t-3xl border bg-card p-0 text-foreground shadow-xl backdrop:bg-background/70" :aria-label="title" @close="emit('close')" @click.self="sheet?.close()">
    <div class="flex max-h-[inherit] flex-col">
      <div class="mx-auto mt-2 h-1 w-10 shrink-0 rounded-full bg-muted-foreground/30" />
      <header class="flex shrink-0 items-center gap-2 px-4 py-2">
        <h2 class="min-w-0 flex-1 truncate text-base font-semibold">{{ title }}</h2>
        <Button type="button" class="size-11 rounded-full" variant="ghost" :aria-label="t('common.close')" @click="sheet?.close()"><XIcon /></Button>
      </header>
      <div class="min-h-0 space-y-3 overflow-y-auto overscroll-contain px-4 pb-[max(20px,env(safe-area-inset-bottom))] text-sm"><slot /></div>
    </div>
  </dialog>
</template>
<style scoped>
.m-sheet { bottom: max(0px, calc(100% - var(--m-height) - var(--m-top))); max-height: calc(var(--m-height) - env(safe-area-inset-top) - 16px); }
</style>
