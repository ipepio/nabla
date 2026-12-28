<script setup lang="ts">
import { BellDotIcon, ChevronRightIcon, ClockIcon, HistoryIcon } from '@lucide/vue';
import type { RemoteRun } from '@/contracts/types';
import { t } from '@/lib/i18n';
import { useTaskI18n } from '../tasks/task-copy';
import { formatEpochSeconds, runStatusToneClass } from '../tasks/task-form';
const { locale,t:label }=useTaskI18n();
defineProps<{ runs: RemoteRun[]; section: 'waiting'|'active'|'history'; disabled: boolean }>();
const emit=defineEmits<{open:[id:string]}>();
const sections={
  waiting:{title:'mobile.tasks.waiting',icon:BellDotIcon},
  active:{title:'mobile.tasks.live',icon:ClockIcon},
  history:{title:'remote.taskHistory',icon:HistoryIcon},
} as const;
</script>
<template>
  <section v-if="runs.length" class="space-y-2.5">
    <h3 class="m-heading flex items-center gap-2"><component :is="sections[section].icon" class="size-4" :class="section==='waiting'?'text-warning':'text-muted-foreground'" />{{ t(sections[section].title) }}</h3>
    <div class="m-card divide-y" :class="{'border-warning/40! bg-warning/5!':section==='waiting'}">
      <button v-for="run in runs" :key="run.id" class="m-row disabled:opacity-70" :disabled="disabled || !run.hasSession" @click="emit('open',run.id)">
        <span class="min-w-0 flex-1 space-y-1">
          <span class="block font-medium break-words">{{ run.name }}</span>
          <span class="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground">
            <span class="rounded-full border px-2 py-0.5" :class="runStatusToneClass(run.status)">{{ label(`status.${run.status}`) }}</span>
            {{ formatEpochSeconds(run.startedAt,locale) }}
          </span>
        </span>
        <ChevronRightIcon v-if="run.hasSession" class="size-4 shrink-0 text-muted-foreground" />
      </button>
    </div>
  </section>
</template>
