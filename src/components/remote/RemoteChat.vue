<script setup lang="ts">
import { computed,nextTick,ref,watch } from 'vue';
import { Button } from '@/components/ui/button';
import { PaperclipIcon, RefreshCwIcon, SendIcon, SquareIcon } from '@lucide/vue';
import QuestionPrompt from '../chat/QuestionPrompt.vue';
import AssistantText from '../chat/AssistantText.vue';
import { t } from '@/lib/i18n';
import { remoteCall } from '@/contracts/commands';
import type { RemoteTarget, PromptImage, UiAnswer } from '@/contracts/types';
import { useRemoteChat } from './use-remote-chat';
const props=defineProps<{peerId:string;target:RemoteTarget;online:boolean;control:boolean;foreground:number}>();
const draft=defineModel<string>('draft',{default:''});
const {state,info,models,children,messages,before,text,thinking,tool,error,loading,load,listModels}=useRemoteChat(props);
const {peerId,target}=props;
const submitting=ref(false);
const actionFailed=ref(false);
const answer=ref('');
const image=ref<PromptImage|null>(null);
const thread=ref<HTMLElement|null>(null);
const question=computed(()=>state.value?.questions[0]);
const busy=computed(()=>Boolean(state.value?.busy||state.value?.status==='running'||state.value?.status==='spawning'));
const enabled=computed(()=>props.control && !submitting.value && !!state.value && !error.value);
watch(()=>question.value?.id,()=>{answer.value='';});
watch([text,messages,thinking],async()=>{
  const el=thread.value;
  if(!el || el.scrollHeight-el.scrollTop-el.clientHeight>72)return;
  await nextTick();el.scrollTop=el.scrollHeight;
});
async function act(op:()=>Promise<unknown>){
  if(!enabled.value)return;
  submitting.value=true;
  actionFailed.value=false;
  try {await op();await load();}
  catch {actionFailed.value=true;}
  finally{submitting.value=false;}
}
function submit(){
  const prompt=draft.value;
  const file=image.value;
  if(!prompt.trim() && !file)return;
  void act(async()=>{
    await remoteCall(peerId,'sessions.sendPrompt',{...target,text:prompt,images:file?[file]:[]});
    if(draft.value===prompt)draft.value='';
    if(image.value===file)image.value=null;
  });
}
function reply(value:UiAnswer){
  const q=question.value;
  if(q)void act(()=>remoteCall(peerId,'sessions.answerUiRequest',{target,requestId:q.id,answer:value}));
}
function pick(e:Event){
  const input=e.target as HTMLInputElement;
  const file=input.files?.[0];input.value='';
  if(!file)return;
  if(file.size>2*1024*1024 || !/^image\/(png|jpeg|gif|webp)$/.test(file.type)){actionFailed.value=true;return;}
  const reader=new FileReader();
  reader.onload=()=>{image.value={mimeType:file.type,data:String(reader.result).split(',')[1]};};
  reader.readAsDataURL(file);
}
function choose(e:Event){
  const select=e.target as HTMLSelectElement;
  const m=models.value[Number(select.value)];
  select.value='-1';
  if(m)void act(()=>remoteCall(peerId,'sessions.setModel',{target,provider:m.provider,modelId:m.id}));
}
function effort(e:Event){
  const select=e.target as HTMLSelectElement;
  const level=select.value;
  select.value=state.value?.level??'';
  if(level)void act(()=>remoteCall(peerId,'sessions.setThinkingLevel',{target,level}));
}
</script>
<template>
  <div class="flex min-h-0 flex-1 flex-col gap-2">
    <div class="flex items-center gap-2 text-xs">
      <span class="shrink-0 font-mono text-muted-foreground">#{{target.sessionId}}</span>
      <select v-if="control" class="h-9 min-w-0 flex-1 rounded-md border bg-background px-2" :aria-label="t('remote.model')" :disabled="busy||!enabled" :value="-1" @focus="listModels" @change="choose">
        <option disabled :value="-1">{{info?.model.name||t('remote.model')}}</option>
        <option v-for="(m,i) in models" :key="i" :value="i">{{m.provider}} · {{m.name}}</option>
      </select>
      <span v-else class="truncate">{{info?.model.name}} · {{state?.level}}</span>
      <select v-if="control && info?.levels.length" :disabled="busy||!enabled" :value="state?.level??''" :aria-label="t('remote.effort')" class="h-9 max-w-28 rounded-md border bg-background" @change="effort">
        <option value="" disabled>{{t('remote.effort')}}</option><option v-for="l in info.levels" :key="l">{{l}}</option>
      </select>
      <Button size="icon" variant="ghost" :disabled="loading||!online" :aria-label="t('remote.reload')" @click="load()"><RefreshCwIcon :class="loading?'animate-spin':''" /></Button>
    </div>
    <p v-if="error||actionFailed" role="alert" class="text-destructive">{{t('remote.failed')}}</p>
    <div ref="thread" class="min-h-0 flex-1 space-y-4 overflow-y-auto rounded-xl border bg-background p-3 break-words">
      <Button v-if="before" variant="ghost" :disabled="loading||!online" @click="load(true)">{{t('remote.older')}}</Button>
      <div v-for="(m,i) in messages" :key="i">
        <p v-if="m.role==='user'" class="ms-auto w-fit max-w-[90%] rounded-2xl bg-accent px-4 py-2 whitespace-pre-wrap">{{m.text}}</p>
        <AssistantText v-else :text="m.text" :remote="true" />
      </div>
      <p v-if="thinking" class="whitespace-pre-wrap text-muted-foreground italic">{{thinking}}</p>
      <AssistantText v-if="text" :text="text" :remote="true" />
      <p v-if="online && (busy||tool)" role="status" class="text-xs text-muted-foreground">{{tool||t('remote.working')}}</p>
      <p v-for="(child,i) in children" :key="i" class="text-xs">{{child.name}} · {{child.status}}</p>
    </div>
    <div v-if="state?.queued.length" class="max-h-24 overflow-auto">
      <div v-for="item in state.queued" :key="item.id" class="flex items-center gap-2"><span class="flex-1 truncate">{{item.text}}</span>
        <Button v-if="control" variant="ghost" size="sm" :disabled="!enabled" @click="act(()=>remoteCall(peerId,'sessions.cancelQueued',{target,itemId:item.id}))">{{t('remote.cancel')}}</Button>
      </div>
    </div>
    <template v-if="control">
      <Button v-if="busy" variant="outline" :disabled="!enabled" @click="act(()=>remoteCall(peerId,'sessions.stop',target))"><SquareIcon/>{{t('remote.stop')}}</Button>
      <Button v-else-if="state?.status==='stopped'" variant="outline" :disabled="!enabled" @click="act(()=>remoteCall(peerId,'sessions.open',target))">{{t('remote.open')}}</Button>
      <QuestionPrompt v-if="question" :key="question.id" v-model="answer" :question="question" :busy="!enabled" :max-width="720" :position="1" :total="1" @answer="reply" @cancel="reply({cancelled:true})" />
      <form v-else class="flex flex-wrap items-end gap-2 rounded-xl border p-2" @submit.prevent="submit">
        <button v-if="image" class="w-full text-start text-xs" type="button" @click="image=null">{{image.mimeType}} ×</button>
        <label :title="t('remote.image')" class="cursor-pointer rounded-lg p-2 hover:bg-muted focus-within:ring"><PaperclipIcon class="size-5"/><input type="file" class="sr-only" :aria-label="t('remote.image')" accept="image/png,image/jpeg,image/webp,image/gif" @change="pick" /></label>
        <textarea v-model="draft" :placeholder="t('remote.write')" :aria-label="t('remote.write')" class="min-w-0 flex-1 resize-none bg-transparent p-1 text-base outline-none" rows="2" @keydown.ctrl.enter.prevent="submit" />
        <Button type="submit" :disabled="!enabled || (!draft.trim()&&!image)" :aria-label="t(busy?'remote.queue':'remote.send')"><SendIcon/><span class="hidden sm:inline">{{t(busy?'remote.queue':'remote.send')}}</span></Button>
      </form>
    </template>
  </div>
</template>
