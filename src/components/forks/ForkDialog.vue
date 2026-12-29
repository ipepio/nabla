<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { ArrowRightIcon, GitBranchIcon, LoaderCircleIcon, SparklesIcon } from '@lucide/vue';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import type { SessionSummary } from '@/contracts/types';
import { useI18n } from '@/lib/i18n';
import { formatCompactTokens } from '../chat/session-metrics';
import { heading, MAX_CONTEXT } from './draft';
import { useForkEditor } from './use-fork-editor';

const props = defineProps<{ source: SessionSummary }>();
const emit = defineEmits<{ close: []; created: [row: SessionSummary] }>();
const { locale, t } = useI18n();
const {
  title, mode, sections, generated, destination, destinations, summarizer, summarizers,
  summary, input, original, prepared, reduction, truncated, redacted, phase, error, stale,
  revision, canCreate, canGenerate, save, generate, load, cancel,
} = useForkEditor(props.source, row => emit('created', row));
const reviewing = computed(() => mode.value === 'input');
const groups = computed(() => reviewing.value ? summarizers.value : destinations.value);
const selected = computed({
  get: () => reviewing.value ? summarizer.value : destination.value,
  set: (value: string) => { (reviewing.value ? summarizer : destination).value = value; },
});
const body = ref<HTMLElement>();
const expanded = ref<string[]>([]);
watch([mode, revision], () => {
  expanded.value = sections.value.filter(s => s.enabled && s.text).map(s => s.key);
  if (body.value) body.value.scrollTop = 0;
}, { flush: 'post' });
function toggle(key: string) {
  expanded.value = expanded.value.includes(key) ? expanded.value.filter(k => k !== key) : [...expanded.value, key];
}
function close() {
  if (phase.value !== 'saving') { cancel(); emit('close'); }
}
</script>

<template>
  <Dialog :open="true" @update:open="!$event && close()">
    <DialogContent class="max-h-[90vh] grid-rows-[auto_minmax(0,1fr)_auto] gap-4 sm:max-w-2xl"
      :show-close-button="phase !== 'saving'" @pointer-down-outside.prevent>
      <DialogHeader class="min-w-0 pr-5">
        <DialogTitle class="flex items-center gap-2"><GitBranchIcon class="size-4" />{{ t('fork.action') }}</DialogTitle>
        <DialogDescription class="break-words">{{ t('fork.description', { name: source.title || t('session.untitled') }) }}</DialogDescription>
      </DialogHeader>
      <div ref="body" class="min-h-0 space-y-4 overflow-y-auto px-1 pb-1">
        <div v-if="phase === 'loading'" role="status" class="flex items-center gap-2 py-6 text-muted-foreground">
          <LoaderCircleIcon class="size-4 animate-spin" />{{ t('fork.loading') }}
        </div>
        <template v-else-if="revision">
          <div class="grid gap-3" :class="{ 'sm:grid-cols-2': !reviewing }">
            <label v-if="!reviewing" class="grid min-w-0 gap-1.5 text-xs font-medium">
              {{ t('fork.title') }}
              <Input v-model="title" maxlength="120" :disabled="!!phase" />
            </label>
            <label class="grid min-w-0 gap-1.5 text-xs font-medium">
              {{ t(reviewing ? 'fork.summarizer' : 'fork.destination') }}
              <select v-model="selected" :disabled="!!phase" class="h-9 w-full min-w-0 rounded-lg border border-input bg-background px-2 text-sm">
                <option value="" disabled>{{ t(groups.length ? 'fork.pick' : 'fork.noModels') }}</option>
                <optgroup v-for="group in groups" :key="group.provider" :label="group.name">
                  <option v-for="item in group.options" :key="item.value" :value="item.value">{{ group.name }} · {{ item.label }}</option>
                </optgroup>
              </select>
            </label>
          </div>
          <p v-if="truncated || redacted" class="text-xs text-muted-foreground">
            {{ truncated ? t('fork.truncated') : '' }} {{ redacted ? t('fork.redacted') : '' }}
          </p>
          <template v-if="reviewing">
            <label class="grid gap-2 text-sm font-medium">
              {{ t('fork.outgoing') }}
              <span class="text-xs font-normal text-muted-foreground">{{ t('fork.privacy') }}</span>
              <textarea v-model="input" :disabled="!!phase" rows="12" maxlength="60000" class="field font-mono text-xs" />
            </label>
          </template>
          <template v-else>
            <div class="flex flex-wrap items-center gap-2 rounded-lg bg-muted/50 px-3 py-2 text-xs tabular-nums">
              {{ t('fork.estimate') }} · ~{{ formatCompactTokens(original) }}
              <ArrowRightIcon class="size-3.5" />
              <strong>~{{ formatCompactTokens(prepared) }}</strong>
              <span v-if="reduction !== null && prepared" class="text-muted-foreground">(−{{ reduction }} %)</span>
              <span class="ml-auto" :class="{ 'text-destructive': summary.length > MAX_CONTEXT }">{{ summary.length }} / {{ MAX_CONTEXT }}</span>
            </div>
            <div class="flex flex-wrap items-center justify-between gap-2">
              <span class="text-sm font-medium">{{ t(mode === 'local' ? 'fork.local' : 'fork.generated') }}</span>
              <Button v-if="generated.length" variant="outline" size="sm" :disabled="!!phase" @click="mode = mode === 'local' ? 'generated' : 'local'">
                {{ t(mode === 'local' ? 'fork.useGenerated' : 'fork.useLocal') }}
              </Button>
              <Button v-else variant="outline" size="sm" :disabled="!!phase || stale || !summarizers.length" @click="mode = 'input'">
                <SparklesIcon />{{ t('fork.prepare') }}
              </Button>
            </div>
            <p class="text-xs text-muted-foreground">{{ t(mode === 'local' ? 'fork.hint' : 'fork.verify') }}</p>
            <p v-if="summary.length > MAX_CONTEXT" role="alert" class="text-xs text-destructive">{{ t('fork.tooLong') }}</p>
            <div class="divide-y rounded-xl border px-3">
              <div v-for="section in sections" :key="section.key" class="py-2">
                <div class="flex items-center gap-2">
                  <input v-model="section.enabled" type="checkbox" class="size-4 accent-primary" :disabled="!!phase"
                    :aria-label="heading(section.key, locale)" @change="section.enabled && !expanded.includes(section.key) && toggle(section.key)" />
                  <button class="flex flex-1 items-center justify-between gap-2 text-left text-sm" :aria-expanded="expanded.includes(section.key)" @click="toggle(section.key)">
                    {{ heading(section.key, locale) }}
                    <span class="text-xs text-muted-foreground">{{ expanded.includes(section.key) ? '−' : section.text ? '+' : t('fork.add') }}</span>
                  </button>
                </div>
                <textarea v-if="expanded.includes(section.key)" v-model="section.text" :aria-label="heading(section.key, locale)"
                  :disabled="!!phase || !section.enabled" :rows="Math.min(7, 2 + Math.floor(section.text.length / 90))" class="field mt-2 text-sm" />
              </div>
            </div>
          </template>
        </template>
      </div>
      <div class="grid gap-3">
        <div v-if="error" role="alert" class="flex flex-wrap items-center justify-between gap-2 text-xs text-destructive">
          {{ t(`fork.error.${error}`) }}
          <Button v-if="!revision || error === 'changed' || error === 'modelUnavailable'" size="sm" variant="outline" @click="load">
            {{ t(revision ? 'fork.reload' : 'tools.files.retry') }}
          </Button>
        </div>
        <DialogFooter>
          <Button variant="outline" :disabled="phase === 'saving'" @click="close">{{ t('common.cancel') }}</Button>
          <Button v-if="phase === 'generating'" variant="outline" @click="cancel"><LoaderCircleIcon class="animate-spin" />{{ t('fork.stop') }}</Button>
          <template v-else-if="reviewing">
            <Button variant="outline" @click="mode = 'local'">{{ t('fork.useLocal') }}</Button>
            <Button :disabled="!canGenerate" @click="generate">{{ t('fork.generate') }}</Button>
          </template>
          <Button v-else :disabled="!canCreate" @click="save">
            <LoaderCircleIcon v-if="phase === 'saving'" class="animate-spin" />{{ t('fork.create') }}
          </Button>
        </DialogFooter>
      </div>
    </DialogContent>
  </Dialog>
</template>

<style scoped>
.field {
  display: block;
  width: 100%;
  min-width: 0;
  resize: vertical;
  border: 1px solid var(--input);
  border-radius: var(--radius);
  padding: .6rem;
  background: var(--background);
  line-height: 1.5;
  font-weight: normal;
}
.field:disabled { opacity: .55; }
</style>
