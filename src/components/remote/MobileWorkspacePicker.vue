<script setup lang="ts">
// No text path, filesystem access or grant editing. Start at the current host's
// own roots every time. Selection adds an index row, not a session or directory.
import { onBeforeUnmount, ref, shallowRef, watch } from 'vue';
import { ArrowLeftIcon, ChevronRightIcon, FolderIcon, FolderPlusIcon, Loader2Icon } from '@lucide/vue';
import { Button } from '@/components/ui/button';
import { mobileHaptic, remoteCall } from '@/contracts/commands';
import type { RemoteFolderPage } from '@/contracts/types';
import { t } from '@/lib/i18n';
import MobileSheet from '../mobile/MobileSheet.vue';
import { folderAvailability } from './mobile-actions';

const props=defineProps<{peerId:string;online:boolean;control:boolean;disabled:boolean;foreground:number}>();
const emit=defineEmits<{opened:[peerId:string,workspace:{id:number;name:string}]}>();
type Location={root:{id:string;name:string}|null;parts:string[]};
const top=():Location=>({root:null,parts:[]});
const here=shallowRef<Location>(top());
const page=shallowRef<RemoteFolderPage|null>(null);
const open=ref(false);
const busy=ref(false);
const problem=ref<'read'|'grant'|'unsupported'|'failed'|'unknown'|null>(null);
let revision=0;
function close(){
  revision++;open.value=false;busy.value=false;page.value=null;here.value=top();
}
watch([()=>props.peerId,()=>props.online,()=>props.control,()=>props.foreground],close);
onBeforeUnmount(close);
async function browse(next:Location,offset=0){
  if(busy.value || !props.online || props.disabled)return;
  const ticket=++revision;
  open.value=true;busy.value=true;problem.value=null;
  try {
    if(!props.control){problem.value='read';return;}
    if(!next.root){
      // Do not probe a legacy host with an unknown RPC. Also lets an owner
      // authorize a folder while the phone remains on the same connection.
      const info=await remoteCall(props.peerId,'host.info',null);
      if(ticket!==revision)return;
      const state=folderAvailability(props.control && info.scope==='control',info);
      if(state!=='ready'){problem.value=state;return;}
    }
    const result=await remoteCall(props.peerId,'workspaces.folders',{
      rootId:next.root?.id??null,parts:next.parts,offset,
    });
    if(ticket!==revision)return;
    if(!next.root && !result.folders.length){problem.value='grant';return;}
    here.value=next;
    page.value=offset && page.value ? {...result,folders:[...page.value.folders,...result.folders]} : result;
  }catch{if(ticket===revision)problem.value='failed';}
  finally{if(ticket===revision)busy.value=false;}
}
function descend(row:RemoteFolderPage['folders'][number]){
  const {root,parts}=here.value;
  if(root)void browse({root,parts:[...parts,row.name]});
  else if(row.id)void browse({root:{id:row.id,name:row.name},parts:[]});
}
function up(){
  const {root,parts}=here.value;
  void browse(parts.length?{root,parts:parts.slice(0,-1)}:top());
}
async function add(){
  const {root,parts}=here.value;
  if(!root || !page.value || busy.value || problem.value || !props.control || !props.online)return;
  const id=props.peerId,ticket=++revision;
  busy.value=true;
  try {
    const workspace=await remoteCall(id,'workspaces.openFolder',{rootId:root.id,parts});
    if(ticket!==revision)return;
    close();void mobileHaptic();emit('opened',id,workspace);
  }catch{
    // Never replay even on timeout. A refresh/list will show an accepted row.
    if(ticket===revision)problem.value='unknown';
  }finally{if(ticket===revision)busy.value=false;}
}
</script>
<template>
  <Button class="size-11 shrink-0 rounded-xl" variant="outline" :disabled="disabled || !online" :aria-label="t('mobile.folders.title')" @click="browse(top())"><FolderPlusIcon /></Button>
  <MobileSheet v-if="open" :title="t('mobile.folders.title')" @close="close">
    <template v-if="problem">
      <p role="status" class="leading-relaxed">{{ t(`mobile.folders.${problem}`) }}</p>
      <Button v-if="control && problem!=='unsupported'" variant="outline" class="h-11 w-full" @click="browse(top())">{{ t('mobile.folders.refresh') }}</Button>
    </template>
    <template v-else>
      <div v-if="here.root" class="sticky top-0 z-10 space-y-2 bg-card pb-3">
        <button type="button" class="flex min-h-11 w-full items-center gap-2 text-start" :disabled="busy" @click="up">
          <ArrowLeftIcon class="size-5 shrink-0 text-primary" :aria-label="t('mobile.back')" />
          <span class="min-w-0 flex-1 text-start font-medium">
            <span v-if="here.parts.length" class="m-caption block truncate" dir="auto">{{ [here.root.name,...here.parts.slice(0,-1)].join(' / ') }}</span>
            <span class="block max-h-24 overflow-y-auto break-all" dir="auto">{{ here.parts.at(-1) || here.root.name }}</span>
          </span>
        </button>
        <Button class="h-12 w-full" :disabled="busy || !control" @click="add"><FolderPlusIcon />{{ t('mobile.folders.open') }}</Button>
      </div>
      <p v-else class="m-caption">{{ t('mobile.folders.roots') }}</p>
      <p v-if="busy" role="status" class="flex items-center justify-center gap-2 py-4"><Loader2Icon class="size-4 animate-spin" />{{ t('remote.loading') }}</p>
      <template v-else-if="page">
        <div v-if="page.folders.length" class="m-card divide-y">
          <button v-for="entry in page.folders" :key="entry.id || entry.name" class="m-row" @click="descend(entry)">
            <FolderIcon class="size-5 shrink-0 text-primary" /><span class="min-w-0 flex-1 break-all">{{ entry.name }}</span><ChevronRightIcon class="size-4 text-muted-foreground" />
          </button>
        </div>
        <p v-else-if="!page.truncated" class="m-caption py-3">{{ t('mobile.folders.leaf') }}</p>
        <Button v-if="page.nextOffset!==null" variant="outline" class="h-11 w-full" @click="browse(here,page.nextOffset)">{{ t('mobile.folders.more') }}</Button>
        <p v-if="page.truncated" class="m-caption">{{ t('mobile.folders.limit') }}</p>
      </template>
    </template>
  </MobileSheet>
</template>
