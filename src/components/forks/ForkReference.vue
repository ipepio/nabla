<script setup lang="ts">
import { onMounted, ref } from 'vue';
import { GitBranchIcon } from '@lucide/vue';
import { forkOrigin } from '@/contracts/commands';
import type { ForkOrigin, SessionDto } from '@/contracts/types';
import { activeSession, selectSession } from '@/lib/session-store';
import { t } from '@/lib/i18n';

const props = defineProps<{ session: SessionDto }>();
const info = ref<ForkOrigin | null>(null);
const failed = ref(false);

async function load() {
  failed.value = false;
  try {
    info.value = await forkOrigin(props.session.workspaceId, Number(props.session.sessionId));
  } catch {
    info.value = null;
    failed.value = true;
  }
}
// The source can be removed or renamed while this chat stays on screen.
const checking = ref(false);
async function openSource() {
  if (checking.value) return;
  checking.value = true;
  await load();
  checking.value = false;
  if (!failed.value && info.value?.source && activeSession.value?.sessionId === props.session.sessionId) {
    void selectSession(info.value.source);
  }
}
onMounted(load);
</script>

<template>
  <div class="rounded-xl border bg-muted/30 p-3 text-xs">
    <div class="flex items-center gap-2">
      <GitBranchIcon class="size-4 shrink-0 text-muted-foreground" />
      <span class="shrink-0 font-medium">{{ t('fork.origin') }}</span>
      <button v-if="info?.source" class="truncate text-left underline underline-offset-2"
        :title="t('fork.openSource')" :disabled="checking" @click="openSource">
        {{ info.source.title || t('session.untitled') }}
      </button>
      <span v-else-if="info" class="text-muted-foreground">{{ t('fork.deleted') }}</span>
      <button v-else-if="failed" class="underline" @click="load">{{ t('tools.files.retry') }}</button>
      <span v-else>{{ t('common.loading') }}</span>
    </div>
    <details v-if="info" class="mt-2">
      <summary class="cursor-pointer text-muted-foreground">{{ t('fork.review') }}</summary>
      <p class="mt-3 text-sm break-words whitespace-pre-wrap">{{ info.summary }}</p>
    </details>
  </div>
</template>
