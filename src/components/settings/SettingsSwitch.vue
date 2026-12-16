<script setup lang="ts">
// Controlled: a request is not a successful save, especially for opt-in settings.
defineProps<{
  label: string;
  checked: boolean;
  disabled?: boolean;
}>();
const emit = defineEmits<{ "update:checked": [next: boolean] }>();
</script>

<template>
  <button
    type="button"
    role="switch"
    :aria-label="label"
    :aria-checked="checked"
    :disabled="disabled"
    class="relative inline-flex h-5 w-9 shrink-0 items-center rounded-full border outline-hidden transition-colors focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-50"
    :class="checked ? 'border-primary/40 bg-primary/15' : 'border-border bg-accent'"
    @click="emit('update:checked', !checked)"
  >
    <span
      aria-hidden="true"
      class="size-3.5 rounded-full transition-transform"
      :class="checked ? 'translate-x-4.5 bg-primary' : 'translate-x-0.5 bg-muted-foreground'"
    />
  </button>
</template>
