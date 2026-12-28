<script setup lang="ts">
// Pushed-screen header: back to the previous screen, then the title.
import { ChevronLeftIcon } from '@lucide/vue';
import { Button } from '@/components/ui/button';
defineProps<{ back: string; title: string }>();
const emit = defineEmits<{ back: [] }>();
</script>
<template>
  <header class="shrink-0 border-b bg-background px-2 pb-2 pt-[calc(env(safe-area-inset-top)+4px)]">
    <div class="flex min-h-11 items-center gap-1">
      <Button data-m-back variant="ghost" class="h-11 min-w-0 gap-1 px-2 text-primary" @click="emit('back')">
        <ChevronLeftIcon class="size-5" /><span class="truncate">{{ back }}</span>
      </Button>
      <span class="flex-1" />
      <slot />
    </div>
    <h1 class="truncate px-2 text-base font-semibold">{{ title }}</h1>
  </header>
</template>
