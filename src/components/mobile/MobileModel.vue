<script setup lang="ts">
// iOS takes a snapshot of a native picker's options when it opens. Fetch the
// catalogue before mounting the select, not on focus. A failed list is local
// to the picker and must not break chat or replay a previous switch.
import { computed, onBeforeUnmount, ref, shallowRef, watch } from 'vue';
import { CheckIcon, ChevronDownIcon, Loader2Icon, SlidersHorizontalIcon } from '@lucide/vue';
import { Button } from '@/components/ui/button';
import type { RemoteMethods, SessionModelInfo } from '@/contracts/types';
import { t } from '@/lib/i18n';
import { modelAvailability, modelChoices, modelKey } from '../remote/mobile-actions';
import { effortLabel } from './mobile-effort';
import MobileSheet from './MobileSheet.vue';

const props=defineProps<{
  info: RemoteMethods['sessions.model'][1] | null;
  level?: string | null;
  busy: boolean;
  disabled: boolean;
  supported?: boolean;
  catalogue: () => Promise<SessionModelInfo[]>;
  change: (choice:SessionModelInfo) => Promise<boolean>;
}>();
const emit=defineEmits<{effort:[event:Event]}>();
const open=ref(false);
// Freeze the offered IDs for this native picker. A concurrent desktop change
// must not remap an option to a different provider while iOS displays it.
const choices=shallowRef<SessionModelInfo[]>([]);
let offered:SessionModelInfo[]=[];
const phase=ref<'idle'|'loading'|'failed'|'applying'|'rejected'|'applied'>('idle');
const availability=computed(()=>modelAvailability(true,props.busy,props.supported,choices.value));
const blocked=computed(()=>props.disabled || props.busy || phase.value==='applying');
let generation=0;
function close(){generation++;open.value=false;}
async function show(){
  const ticket=++generation;
  open.value=true;
  choices.value=[];
  phase.value='idle';
  if(props.supported===false || props.busy || props.disabled)return;
  phase.value='loading';
  try {
    const rows=await props.catalogue();
    if(generation!==ticket)return;
    offered=rows;
    choices.value=modelChoices(offered,props.info?.model);
    phase.value='idle';
  } catch { if(generation===ticket)phase.value='failed'; }
}
async function choose(event:Event){
  const select=event.target as HTMLSelectElement;
  const choice=choices.value.find(m=>modelKey(m)===select.value);
  select.value='-1';
  if(!choice || blocked.value || availability.value!=='ready')return;
  const ticket=++generation;
  phase.value='applying';
  const applied=await props.change(choice);
  if(ticket!==generation)return;
  if(applied)choices.value=modelChoices(offered,choice);
  phase.value=applied?'applied':'rejected';
}
// A newly created session may still be starting when the sheet opens. Do
// not require a second tap once the host has delivered a usable snapshot.
watch(()=>props.busy || props.disabled,waiting=>{
  if(open.value && !waiting && phase.value==='idle')void show();
});
onBeforeUnmount(close);
</script>
<template>
  <button type="button" class="flex h-11 min-w-0 items-center gap-1.5 rounded-xl px-2 text-xs font-medium text-muted-foreground active:bg-accent" :aria-label="t('mobile.chat.pickModel')" @click="show">
    <span class="truncate">{{ info?.model.name || t('remote.model') }}<template v-if="level"> · {{ effortLabel(level) }}</template></span>
    <ChevronDownIcon class="size-3.5 shrink-0" />
  </button>
  <MobileSheet v-if="open" :title="t('mobile.chat.pickModel')" @close="close">
    <div class="m-card space-y-1 px-4 py-3">
      <p class="m-caption flex items-center gap-2"><SlidersHorizontalIcon class="size-4" />{{ t('mobile.model.current') }}</p>
      <p v-if="info" class="break-words font-medium">{{ info.model.provider }} · {{ info.model.name }}</p>
      <p v-if="info && info.model.name!==info.model.id" class="text-xs break-all text-muted-foreground">{{ info.model.id }}</p>
    </div>
    <p v-if="phase==='loading'||phase==='applying'" role="status" class="flex items-center gap-2"><Loader2Icon class="size-4 animate-spin" />{{ t(phase==='loading'?'remote.loading':'mobile.model.applying') }}</p>
    <p v-else-if="availability==='busy'" role="status">{{ t('mobile.model.busy') }}</p>
    <p v-else-if="disabled" role="alert">{{ t('mobile.model.refresh') }}</p>
    <p v-else-if="availability==='unsupported'" role="status">{{ t('mobile.model.unsupported') }}</p>
    <template v-else>
      <p v-if="phase==='applied'" role="status" class="flex items-center gap-2 text-primary"><CheckIcon class="size-4" />{{ t('mobile.model.applied') }}</p>
      <p v-if="phase==='rejected' || phase==='failed'" role="alert" class="text-destructive">{{ t(phase==='failed'?'mobile.model.failed':'mobile.model.rejected') }}</p>
      <p v-else-if="availability==='empty' && phase!=='applied'" role="status">{{ t('mobile.model.empty') }}</p>
      <Button v-if="availability==='empty'||phase==='rejected'" type="button" variant="outline" class="h-11 w-full" @click="show">{{ t('mobile.model.reload') }}</Button>
      <label v-else class="block space-y-2">
        <span class="m-caption">{{ t('remote.model') }}</span>
        <select :value="-1" :aria-label="t('remote.model')" class="h-12 w-full rounded-xl border bg-background px-3" @change="choose">
          <option disabled :value="-1">{{ t('mobile.model.pick') }}</option>
          <option v-for="m in choices" :key="modelKey(m)" :value="modelKey(m)">{{ m.provider }} · {{ m.name }}{{ m.id!==m.name ? ` (${m.id})` : '' }}</option>
        </select>
      </label>
    </template>
    <label v-if="info?.levels.length" class="block space-y-2">
      <span class="m-caption">{{ t('remote.effort') }}</span>
      <select :value="level??''" :disabled="blocked" class="h-12 w-full rounded-xl border bg-background px-3" @change="emit('effort',$event);close()">
        <option value="" disabled>{{ t('remote.effort') }}</option>
        <option v-for="l in info.levels" :key="l" :value="l">{{ effortLabel(l) }}</option>
      </select>
    </label>
  </MobileSheet>
</template>
