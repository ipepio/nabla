<script setup lang="ts" generic="T extends string | number">
// Segmented choice on the shared Tabs component, sized for touch.
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs';
defineProps<{ label: string; value: T; options: readonly { value: T; label: string }[]; disabled?: boolean }>();
const emit = defineEmits<{ change: [value: T] }>();
</script>
<template>
  <div class="space-y-1.5 px-4 py-3">
    <p class="text-xs font-medium text-muted-foreground">{{ label }}</p>
    <Tabs :model-value="value" @update:model-value="next => next !== value && emit('change', next as T)">
      <TabsList class="h-[3.25rem]! w-full" :aria-label="label">
        <TabsTrigger v-for="option in options" :key="String(option.value)" :value="option.value" :disabled="disabled">{{ option.label }}</TabsTrigger>
      </TabsList>
    </Tabs>
    <slot />
  </div>
</template>
