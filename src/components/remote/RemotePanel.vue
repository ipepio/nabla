<script setup lang="ts">
// Keep remote rows out of local selection, history, mcp, native file links and process lifecycle.
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import { ArrowLeftIcon, SettingsIcon, ChevronDownIcon, ChevronLeftIcon, ChevronRightIcon, CircleAlertIcon, Loader2Icon, MessageSquareIcon, PlusIcon, RefreshCwIcon } from '@lucide/vue';
import { Alert, AlertDescription } from '@/components/ui/alert';
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs';
import { useAppearance } from '@/lib/appearance';
import { themedBrand } from '@/lib/brand';
import { Button } from '@/components/ui/button';
import { remoteCall } from '@/contracts/commands';
import type { RemoteMethods, RemoteTarget } from '@/contracts/types';
import { t } from '@/lib/i18n';
import { useRemotePeers } from '@/lib/remote-peers';
import { deviceState, remoteKey } from '@/lib/remote-routing';
import PeerLinks from './PeerLinks.vue';
import RemoteChat from './RemoteChat.vue';
import RemoteTasks from './RemoteTasks.vue';
import { useTaskI18n } from '../tasks/task-copy';

defineProps<{ mobile?: boolean }>();
// Mobile shell only: the header's settings button. Desktop never listens.
const emit=defineEmits<{settings:[]}>();
const {status,failed,refresh,foreground}=useRemotePeers();
const peers=computed(()=>status.value?.config.outboundPeers??[]);
const selected=ref('');
const peer=computed(()=>peers.value.find(p=>p.peerId===selected.value));
const connection=computed(()=>deviceState(failed.value?null:status.value,selected.value));
const online=computed(()=>connection.value==='connected');
const control=computed(()=>online.value && peer.value?.scope==='control');
const workspaces=ref<RemoteMethods['workspaces.list'][1]>([]);
const sessions=ref<RemoteMethods['sessions.list'][1]>([]);
const workspace=ref<number|null>(null);
const target=ref<RemoteTarget|null>(null);
const error=ref(false);
const loading=ref(false);
const creating=ref(false);
const { t: taskText } = useTaskI18n();
const hasTasks = ref(false);
const showTasks = ref(false);
const drafts=ref<Record<string,string>>({});
let generation=0;
watch(peers,(list,previous)=>{
  if(selected.value && !list.some(p=>p.peerId===selected.value)) selected.value='';
  if (previous.some(old=>!list.some(p=>p.peerId===old.peerId))) {
    // Unlinking must forget drafts created for the removed workstation.
    for (const key of Object.keys(drafts.value)) {
      const [owner]=JSON.parse(key);
      if (!list.some(p=>p.peerId===owner)) delete drafts.value[key];
    }
  }
});
watch(selected,()=>{
  hasTasks.value=false;
  showTasks.value=false;
  target.value=null;
  workspaces.value=[];
  sessions.value=[];
  workspace.value=null;
  error.value=false;
});
watch(workspace,()=>{sessions.value=[];target.value=null;});
async function load() {
  const ticket=++generation;
  const id=selected.value;
  loading.value=false;
  if(!id || !online.value) return;
  loading.value=true;
  error.value=false;
  try {
    // A v1 host that predates Tasks has no flag. Never send it an unknown method.
    const [list, info] = await Promise.all([
      remoteCall(id,'workspaces.list',null), remoteCall(id,'host.info',null),
    ]);
    if(generation!==ticket)return;
    hasTasks.value=info.tasks===true;
    if(!hasTasks.value) showTasks.value=false;
    workspaces.value=list;
    const ws=workspace.value;
    if(ws===null || !list.some(w=>w.id===ws)) {
      workspace.value=list[0]?.id??null;
      return;
    }
    const rows=await remoteCall(id,'sessions.list',{workspaceId:ws});
    if(generation===ticket) sessions.value=rows;
  } catch { if(generation===ticket) error.value=true; }
  finally { if(generation===ticket) loading.value=false; }
}
watch([selected,workspace,online,foreground],()=>void load());
onBeforeUnmount(()=>{generation++;});
async function start() {
  const ws=workspace.value;
  if(ws===null || !control.value || creating.value)return;
  const id=selected.value;
  creating.value=true;
  try {
    const created=await remoteCall(id,'sessions.start',{workspaceId:ws});
    if(id===selected.value && ws===workspace.value){target.value=created;void load();}
  }catch{if(id===selected.value)error.value=true;}
  finally{creating.value=false;}
}
// Mobile-only presentation: dot tone per connection state and the open session's title.
const dotTone={connected:'bg-success',reconnecting:'bg-warning nabla-status-pulse',offline:'bg-muted-foreground/50'} as const;
const sessionTitle=computed(()=>{
  const open=target.value;
  return open ? sessions.value.find(s=>s.id===open.sessionId)?.title || `#${open.sessionId}` : '';
});
const workspaceName=computed(()=>workspaces.value.find(w=>w.id===target.value?.workspaceId)?.name);
// Brand assets as the desktop sidebar shows them: themed mark + wordmark, text if missing.
const {isDark}=useAppearance();
const markSource=computed(()=>themedBrand('mark',isDark.value));
const wordmarkSource=computed(()=>themedBrand('wordmark',isDark.value));
const markFailed=ref(false);
const wordmarkFailed=ref(false);
// Mobile settings read the same polled status (no second loop) and can open a workstation.
// Choosing the one already open shows its sessions; drafts stay keyed per session.
function show(peerId:string){
  if(peerId && peerId===selected.value){target.value=null;void load();}
  else selected.value=peerId;
}
defineExpose({status,failed,show});
</script>
<template>
  <div v-if="mobile" class="flex min-h-0 flex-1 flex-col text-sm">
    <header class="shrink-0 border-b bg-background px-2 pb-2 pt-[calc(env(safe-area-inset-top)+4px)]">
      <div class="flex min-h-11 items-center gap-1">
        <Button v-if="peer" variant="ghost" class="h-11 min-w-0 gap-1 px-2 text-primary" @click="target ? (target=null, load()) : (selected='')">
          <ChevronLeftIcon class="size-5" /><span class="truncate">{{ target ? t('remote.back') : t('mobile.workstations') }}</span>
        </Button>
        <div v-else class="flex min-w-0 items-center gap-2 px-2">
          <img v-if="!markFailed" :src="markSource" alt="" aria-hidden="true" class="size-7 shrink-0 rounded-md object-contain" @error="markFailed=true" />
          <img v-if="!wordmarkFailed" :src="wordmarkSource" alt="Nabla" class="h-3.5 w-auto shrink-0 object-contain" @error="wordmarkFailed=true" />
          <span v-else class="font-semibold">Nabla</span>
        </div>
        <span class="flex-1" />
        <Button variant="ghost" size="icon-lg" class="size-11 text-muted-foreground" :aria-label="t('remote.reload')" @click="refresh();load()">
          <RefreshCwIcon :class="loading?'animate-spin':''" />
        </Button>
        <Button variant="ghost" size="icon-lg" class="size-11 text-muted-foreground" :aria-label="t('mobile.settings.open')" @click="emit('settings')">
          <SettingsIcon />
        </Button>
      </div>
      <div v-if="peer" class="min-w-0 px-2">
        <h1 class="truncate text-base font-semibold" :class="target ? 'm-hide-compact' : ''">{{ target ? sessionTitle : peer.name }}</h1>
        <p role="status" class="mt-0.5 flex min-w-0 items-center gap-2 text-xs text-muted-foreground">
          <span class="size-2 shrink-0 rounded-full" :class="dotTone[connection]" />
          <span class="truncate">{{ t(`remote.${connection}`) }} · {{ t(`remote.${peer.scope}`) }}<template v-if="target && workspaceName"> · {{ workspaceName }}</template></span>
        </p>
      </div>
    </header>

    <Alert v-if="error||failed" variant="destructive" class="mx-4 mt-3 w-auto shrink-0">
      <CircleAlertIcon />
      <AlertDescription>
        <p>{{ t('remote.failed') }}</p>
        <Button variant="outline" size="sm" class="mt-2 h-11 px-4" @click="refresh();load()">{{ t('mobile.retry') }}</Button>
      </AlertDescription>
    </Alert>

    <div v-if="!status" class="flex flex-1 flex-col items-center justify-center gap-3 px-8 pb-16 text-center text-muted-foreground">
      <img v-if="!markFailed" :src="markSource" alt="" aria-hidden="true" class="size-12 rounded-lg object-contain" @error="markFailed=true" />
      <p>{{ t('remote.title') }}</p>
      <p v-if="!failed" role="status" class="flex items-center gap-2"><Loader2Icon class="size-4 animate-spin" />{{ t('remote.loading') }}</p>
    </div>

    <div v-else-if="!peer" class="min-h-0 flex-1 overflow-y-auto overscroll-contain px-4 pt-5 pb-[calc(env(safe-area-inset-bottom)+24px)]">
      <PeerLinks :status="status" mobile @changed="refresh" @select="id=>selected=id" />
      <p class="mt-6 text-xs leading-relaxed text-muted-foreground">{{ t('remote.help') }}</p>
    </div>

    <RemoteChat v-else-if="target" :key="remoteKey(selected,target)" v-model:draft="drafts[remoteKey(selected,target)]" mobile :peer-id="selected" :target="target" :online="online" :control="control" :foreground="foreground" />

    <div v-else class="flex min-h-0 flex-1 flex-col">
      <div class="shrink-0 space-y-3 px-4 pt-4">
        <label class="block space-y-1.5">
          <span class="text-xs font-medium text-muted-foreground">{{ t('mobile.workspace') }}</span>
          <span class="relative block">
            <select v-model="workspace" :disabled="!online" class="h-11 w-full min-w-0 appearance-none rounded-md border border-input bg-transparent ps-3 pe-9 shadow-xs outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-50 dark:bg-input/30">
              <option v-for="w in workspaces" :key="w.id" :value="w.id">{{ w.name }}</option>
            </select>
            <ChevronDownIcon class="pointer-events-none absolute end-3 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
          </span>
        </label>
        <Tabs v-if="hasTasks && workspace" :model-value="showTasks ? 'tasks' : 'sessions'" @update:model-value="value => showTasks = value === 'tasks'">
          <TabsList class="h-[3.25rem]! w-full">
            <TabsTrigger value="sessions">{{ t('remote.back') }}</TabsTrigger>
            <TabsTrigger value="tasks" :disabled="creating" :aria-label="t('remote.workspaceTasks')">{{ taskText('board.title') }}</TabsTrigger>
          </TabsList>
        </Tabs>
      </div>
      <RemoteTasks v-if="showTasks && workspace" :key="`${selected}:${workspace}`" mobile :peer-id="selected" :workspace-id="workspace" :online="online" :control="control" :foreground="foreground" />
      <div v-else class="min-h-0 flex-1 overflow-y-auto overscroll-contain px-4 pt-4" :class="control ? 'pb-4' : 'pb-[calc(env(safe-area-inset-bottom)+24px)]'">
        <p v-if="loading && !sessions.length" role="status" class="flex items-center justify-center gap-2 py-10 text-muted-foreground"><Loader2Icon class="size-4 animate-spin" />{{ t('remote.loading') }}</p>
        <div v-else-if="!sessions.length && online" class="flex flex-col items-center gap-3 py-14 text-center text-muted-foreground">
          <MessageSquareIcon class="size-8 opacity-60" />
          <p>{{ t('remote.noSessions') }}</p>
        </div>
        <div v-else-if="sessions.length" class="divide-y overflow-hidden rounded-xl border bg-card">
          <button v-for="row in sessions" :key="row.id" type="button" :disabled="!online" class="flex min-h-12 w-full items-center gap-3 px-4 py-3 text-start transition-colors active:bg-accent disabled:opacity-60" @click="workspace && (target={workspaceId:workspace,sessionId:row.id})">
            <span class="size-2 shrink-0 rounded-full" :class="row.live && online ? 'bg-success' : 'bg-muted-foreground/30'" />
            <span class="min-w-0 flex-1 truncate">{{ row.title || `#${row.id}` }}</span>
            <ChevronRightIcon class="size-4 shrink-0 text-muted-foreground" />
          </button>
        </div>
      </div>
      <div v-if="control && !showTasks" class="shrink-0 border-t bg-background px-4 pt-3 pb-[max(12px,env(safe-area-inset-bottom))]">
        <Button size="lg" class="h-12 w-full text-base" :disabled="creating || !workspace" @click="start">
          <Loader2Icon v-if="creating" class="animate-spin" /><PlusIcon v-else />{{ t('remote.new') }}
        </Button>
      </div>
    </div>
  </div>
  <div v-else class="flex min-h-0 flex-1 flex-col gap-3 text-sm">
    <div class="flex items-center gap-2">
      <Button v-if="target" variant="outline" size="icon" :aria-label="t('remote.back')" @click="target=null;load()"><ArrowLeftIcon/></Button>
      <select v-model="selected" :aria-label="t('remote.title')" class="h-10 min-w-0 flex-1 rounded-lg border bg-background px-2 text-base">
        <option value="">{{t('remote.devices')}}</option>
        <option v-for="p in peers" :key="p.peerId" :value="p.peerId">{{p.name}} · {{p.peerId.slice(0,8)}}</option>
      </select>
      <Button variant="ghost" size="icon" :aria-label="t('remote.reload')" @click="refresh();load()"><RefreshCwIcon/></Button>
    </div>
    <p v-if="error||failed" role="alert" class="text-destructive">{{t('remote.failed')}}</p>
    <p v-if="peer && target" class="truncate text-xs text-muted-foreground">{{workspaces.find(w=>w.id===target?.workspaceId)?.name}} · {{sessions.find(s=>s.id===target?.sessionId)?.title || `#${target.sessionId}`}}</p>
    <p v-if="!status && !failed">{{t('remote.loading')}}</p>
    <div v-if="!peer && status" class="flex-1 space-y-4 overflow-y-auto">
      <p class="text-xs text-muted-foreground">{{t('remote.help')}}</p>
      <PeerLinks :status="status" :mobile="mobile" @changed="refresh" />
    </div>
    <template v-if="peer">
      <p role="status" class="flex items-center gap-2 text-xs text-muted-foreground">
        <span class="size-2 rounded-full" :class="online?'bg-success':'bg-muted-foreground'" />
        {{t(`remote.${connection}`)}} · {{t(`remote.${peer.scope}`)}}
      </p>
      <RemoteChat v-if="target" :key="remoteKey(selected,target)" v-model:draft="drafts[remoteKey(selected,target)]" :peer-id="selected" :target="target" :online="online" :control="control" :foreground="foreground" />
      <div v-else class="flex min-h-0 flex-1 flex-col gap-2">
        <div class="flex flex-wrap gap-2">
          <select v-model="workspace" :disabled="!online" aria-label="Workspace" class="h-10 min-w-0 flex-1 rounded-lg border bg-background px-2 text-base">
            <option v-for="w in workspaces" :key="w.id" :value="w.id">{{w.name}} · {{w.id}}</option>
          </select>
          <Button v-if="control && !showTasks" :disabled="creating || !workspace" @click="start"><PlusIcon/>{{t('remote.new')}}</Button>
        </div>
        <div v-if="hasTasks && workspace" class="flex gap-1 rounded-xl bg-muted p-1">
          <Button class="flex-1" :variant="showTasks?'ghost':'secondary'" :aria-pressed="!showTasks" @click="showTasks=false">{{t('remote.back')}}</Button>
          <Button class="flex-1" :variant="showTasks?'secondary':'ghost'" :aria-pressed="showTasks" :disabled="creating" :aria-label="t('remote.workspaceTasks')" @click="showTasks=true">{{taskText('board.title')}}</Button>
        </div>
        <RemoteTasks v-if="showTasks && workspace" :key="`${selected}:${workspace}`" :peer-id="selected" :workspace-id="workspace" :online="online" :control="control" :foreground="foreground" />
        <p v-else-if="loading" role="status">{{t('remote.loading')}}</p>
        <p v-else-if="!sessions.length && online" class="mt-8 text-center text-muted-foreground">{{t('remote.noSessions')}}</p>
        <div v-else class="min-h-0 flex-1 overflow-y-auto">
          <button v-for="row in sessions" :key="row.id" :disabled="!online" class="flex min-h-12 w-full items-center gap-3 border-b px-2 py-3 text-start hover:bg-accent disabled:opacity-60" @click="workspace && (target={workspaceId:workspace,sessionId:row.id})">
            <span class="size-2 shrink-0 rounded-full" :class="row.live && online?'bg-success':'bg-muted'" />
            <span class="min-w-0 truncate">{{row.title||`#${row.id}`}}</span>
          </button>
        </div>
      </div>
    </template>
  </div>
</template>
