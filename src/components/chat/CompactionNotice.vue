<script setup lang="ts">
import type { CompactionStatus } from "@/contracts/agent-events";
import { useI18n } from "@/lib/i18n";

const { t } = useI18n();
defineProps<{ status: CompactionStatus; compacting: boolean; details: boolean }>();
</script>

<template>
  <p
    v-if="status.phase === 'running' ? compacting : details || status.fallback || status.phase !== 'complete'"
    role="status"
    class="break-words text-xs text-muted-foreground"
    :class="{ 'text-warning': status.fallback || status.phase === 'failed' }"
  >
    {{ t(`chat.compaction.${status.phase}`) }} · {{ t(`chat.compaction.${status.reason}`) }}
    <span v-if="status.model"> · {{ status.model }}</span>
    <span v-if="status.phase !== 'running'"> · {{ (status.durationMs / 1000).toFixed(1) }} s</span>
    <span v-if="status.chars !== null"> · {{ t('chat.compaction.chars', { count: status.chars }) }}</span>
    <span v-if="status.fallback"> · {{ t('chat.compaction.fallback') }}</span>
  </p>
</template>
