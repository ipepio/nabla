<script setup lang="ts">
// Whole-row switch: the desktop SettingsSwitch look, with a 44px+ touch target.
defineProps<{ label: string; hint?: string; checked: boolean; disabled?: boolean }>();
const emit = defineEmits<{ 'update:checked': [next: boolean] }>();
</script>
<template>
  <button type="button" role="switch" :aria-checked="checked" :disabled="disabled"
    class="flex min-h-14 w-full items-center gap-3 px-4 py-3 text-start transition-colors active:bg-accent disabled:opacity-50"
    @click="emit('update:checked', !checked)">
    <span class="min-w-0 flex-1">
      <span class="block font-medium">{{ label }}</span>
      <span v-if="hint" class="mt-0.5 block text-xs leading-relaxed text-muted-foreground">{{ hint }}</span>
    </span>
    <span aria-hidden="true" class="relative inline-flex h-5 w-9 shrink-0 items-center rounded-full border transition-colors"
      :class="checked ? 'border-primary/40 bg-primary/15' : 'border-border bg-accent'">
      <span class="size-3.5 rounded-full transition-transform" :class="checked ? 'translate-x-4.5 bg-primary' : 'translate-x-0.5 bg-muted-foreground'" />
    </span>
  </button>
</template>
