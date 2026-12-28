<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue';
import { mobileLevel } from '@/contracts/commands';
// Mounted only for active recordings. Poll one scalar at a time; no synthetic wave.
const samples=ref<number[]>(Array(18).fill(0));
let timer: ReturnType<typeof setTimeout> | undefined;
let disposed=false;
async function sample(){
  if(disposed || document.hidden) return;
  try {
    const level=await mobileLevel();
    if(disposed || !Number.isFinite(level))return;
    samples.value=[...samples.value.slice(1),Math.min(1,Math.sqrt(Math.max(0,level)/400))];
    timer=setTimeout(sample,85);
  } catch { /* The elapsed time and stop controls remain available. */ }
}
onMounted(sample);
onBeforeUnmount(()=>{disposed=true;clearTimeout(timer);});
</script>
<template>
  <span aria-hidden="true" class="inline-flex h-7 min-w-0 items-center gap-[2px] overflow-hidden text-destructive">
    <span v-for="(peak,i) in samples" :key="i" class="w-[2px] shrink-0 rounded-full bg-current" :style="{height:`${3+peak*24}px`}" />
  </span>
</template>
