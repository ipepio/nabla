<script setup lang="ts">
import { computed, onMounted, ref, shallowRef } from 'vue';
import { BotIcon, CheckIcon, LoaderCircleIcon } from '@lucide/vue';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { commandErrorMessage, getSessionAgents, saveSessionAgents } from '@/contracts/commands';
import type { SessionAgents } from '@/contracts/types';
import { t } from '@/lib/i18n';
import { THINKING_LEVELS } from '@/lib/preferences';
import { loadProviderModels, providerModels } from '@/lib/provider-models';
import { compactionModelGroups, compactionModelValues } from '@/lib/compaction-model';
import { effortLabel } from '../mobile/mobile-effort';
import { changesFor, editableRows, modeOf, type Mode, type ProfileRow } from './editor';
import type { ParentChat } from './launch';

const props = defineProps<{ target: ParentChat }>();
const emit = defineEmits<{ close: [] }>();
const { workspaceId, sessionId } = props.target;
const view = shallowRef<SessionAgents>();
const rows = ref<ProfileRow[]>([]);
const modes = ['inherit', 'off', 'custom'] as const;
const mode = ref<Mode>('inherit');
const loading = ref(true);
const saving = ref(false);
const error = ref('');
const groups = computed(() => compactionModelGroups(providerModels.value));
const known = computed(() => compactionModelValues(groups.value));
const count = computed(() => rows.value.filter(r => !r.change.disabled).length);
const modelError = ref(false);

async function load() {
  loading.value = true;
  error.value = '';
  try {
    const data = await getSessionAgents(workspaceId, sessionId);
    view.value = data;
    rows.value = editableRows(data);
    mode.value = modeOf(data.overrides);
    if (rows.value.length) void loadProviderModels().catch(() => { modelError.value = true; });
  } catch (cause) { error.value = commandErrorMessage(cause); }
  finally { loading.value = false; }
}
onMounted(load);

async function save() {
  if (!view.value || loading.value || saving.value) return;
  saving.value = true;
  error.value = '';
  try {
    const changes = changesFor(mode.value, rows.value, view.value.overrides);
    await saveSessionAgents(workspaceId, sessionId, changes);
    emit('close');
  } catch (cause) { error.value = commandErrorMessage(cause); }
  finally { saving.value = false; }
}
</script>

<template>
  <Dialog :open="true" @update:open="!$event && !saving && emit('close')">
    <DialogContent class="max-h-[90vh] grid-rows-[auto_minmax(0,1fr)_auto] gap-4 sm:max-w-2xl" :show-close-button="!saving" @pointer-down-outside.prevent>
      <DialogHeader class="min-w-0 pr-5">
        <DialogTitle class="flex items-center gap-2"><BotIcon class="size-4" />{{ t('sessionAgents.title') }}</DialogTitle>
        <DialogDescription class="truncate">{{ target.title || `#${sessionId}` }}</DialogDescription>
      </DialogHeader>
      <div class="min-h-0 min-w-0 space-y-3 overflow-y-auto p-1">
        <p v-if="loading" role="status">{{ t('common.loading') }}</p>
        <template v-else-if="view">
          <div class="grid gap-1 rounded-xl bg-muted p-1 sm:grid-cols-3" role="group" :aria-label="t('sessionAgents.title')">
            <Button v-for="choice in modes" :key="choice" size="sm" :aria-pressed="mode === choice"
              :variant="mode === choice ? 'secondary' : 'ghost'" :class="{ 'bg-background shadow-sm': mode === choice }"
              :disabled="saving || (choice === 'custom' && !rows.length)" @click="mode = choice">
              <CheckIcon v-if="mode === choice" />{{ t(`sessionAgents.${choice}`) }}
            </Button>
          </div>
          <p v-if="view.invalid" role="alert" class="text-xs text-warning">{{ t('sessionAgents.invalid') }}</p>
          <p class="text-sm text-muted-foreground">{{ t(`sessionAgents.${mode}Hint`) }}</p>
          <p v-if="!rows.length" class="rounded-lg border p-3 text-sm">{{ t('sessionAgents.globalOff') }}</p>
          <template v-else-if="mode === 'custom'">
            <p class="text-xs font-medium" role="status">{{ t('sessionAgents.count', { count, total: rows.length }) }}</p>
            <p v-if="modelError" role="alert" class="text-xs text-warning">{{ t('sessionAgents.catalogue') }}</p>
            <div v-for="{ base, change } in rows" :key="base.name" class="space-y-2 rounded-xl border bg-card/60 p-3">
              <label class="flex cursor-pointer items-center gap-2 text-sm font-medium">
                <input type="checkbox" class="size-4 accent-primary" :checked="!change.disabled" :disabled="saving"
                  :aria-label="t('settings.subagents.row.enable', { name: base.name })" @change="change.disabled = !change.disabled" />
                <span class="truncate">{{ base.name }}</span>
                <span v-if="change.disabled" class="ml-auto text-xs text-muted-foreground">{{ t('settings.subagents.row.disabled') }}</span>
              </label>
              <p class="text-xs break-words text-muted-foreground">{{ base.description }}</p>
              <div v-if="!change.disabled" class="grid gap-2 sm:grid-cols-[minmax(0,3fr)_minmax(0,2fr)]">
                <label class="grid min-w-0 gap-1 text-xs">
                  {{ t('settings.subagents.editor.model') }}
                  <select v-model="change.model" :disabled="saving" class="h-9 w-full min-w-0 rounded-lg border bg-background px-2">
                    <option :value="null">{{ t('sessionAgents.default', { value: base.model || view.global.modelDefault || t('settings.subagents.modelDefault.inherit') }) }}</option>
                    <option v-if="change.model && !known.has(change.model)" :value="change.model" disabled>{{ change.model }}</option>
                    <optgroup v-for="group in groups" :key="group.provider" :label="group.name">
                      <option v-for="item in group.options" :key="item.value" :value="item.value">{{ group.name }} · {{ item.label }}</option>
                    </optgroup>
                  </select>
                </label>
                <label class="grid min-w-0 gap-1 text-xs">
                  {{ t('chat.composer.effort') }}
                  <select v-model="change.effort" :disabled="saving" class="h-9 w-full min-w-0 rounded-lg border bg-background px-2">
                    <option :value="null">{{ t('sessionAgents.default', { value: base.effort ? effortLabel(base.effort) : t('settings.subagents.editor.effort.inherit') }) }}</option>
                    <option v-for="level in THINKING_LEVELS" :key="level" :value="level">{{ effortLabel(level) }}</option>
                  </select>
                </label>
              </div>
            </div>
          </template>
        </template>
      </div>
      <div class="space-y-3">
        <p v-if="error" role="alert" class="text-sm text-destructive">{{ error }}</p>
        <p v-if="view" class="text-xs text-muted-foreground">{{ t('sessionAgents.scope') }}</p>
        <DialogFooter>
          <Button variant="outline" :disabled="saving" @click="emit('close')">{{ t('common.cancel') }}</Button>
          <Button v-if="!view && error" @click="load">{{ t('tools.files.retry') }}</Button>
          <Button v-else :disabled="loading || saving || !view" @click="save">
            <LoaderCircleIcon v-if="saving" class="animate-spin" />{{ t('settings.subagents.save') }}
          </Button>
        </DialogFooter>
      </div>
    </DialogContent>
  </Dialog>
</template>
