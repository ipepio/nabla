<script setup lang="ts">
import { computed,inject,nextTick,onBeforeUnmount,ref,watch } from 'vue';
import { Button } from '@/components/ui/button';
import { ArrowUpIcon, ChevronDownIcon, CircleAlertIcon, ClockIcon, Loader2Icon, MicIcon, PaperclipIcon, PlayIcon, RefreshCwIcon, SendIcon, SquareIcon, Volume2Icon, XIcon } from '@lucide/vue';
import { Alert, AlertDescription } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import QuestionPrompt from '../chat/QuestionPrompt.vue';
import AssistantText from '../chat/AssistantText.vue';
import { t } from '@/lib/i18n';
import { remoteCall } from '@/contracts/commands';
import type { RemoteTarget, PromptImage, UiAnswer } from '@/contracts/types';
import { useRemoteChat } from './use-remote-chat';
import { MOBILE_CHAT } from '@/lib/mobile-context';
import { appendTranscript } from '@/lib/mobile-voice';
const props=defineProps<{peerId:string;target:RemoteTarget;online:boolean;control:boolean;foreground:number;mobile?:boolean}>();
const draft=defineModel<string>('draft',{default:''});
const phone=props.mobile?inject(MOBILE_CHAT,undefined):undefined;
let notified=false;
const {state,info,models,children,messages,before,text,thinking,tool,error,loading,load,listModels}=useRemoteChat(props,phone ? () => {
  if(!notified && busy.value){ notified=true; phone.turnChanged(true,false); }
} : undefined);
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
// iPhone shell only (nothing is provided on desktop): on-device dictation into the
// draft, read-aloud, and the opt-in turn-end notice. Nothing here sends a prompt.
const dictating=computed(()=>phone?.dictation.state.value??'idle');
const speakPrefix=`${peerId}:${target.workspaceId}:${target.sessionId}:`;
const replyKey=(i:number)=>`${speakPrefix}${messages.value.length-i}`;
const speakingReply=(i:number)=>phone?.player.speaking.value===replyKey(i);
let readPending=false;
let previousReply='';
if(phone){
  watch(busy,(now,prev)=>{
    if(now){
      notified=false;
      readPending=false;
      previousReply=messages.value.at(-1)?.text ?? '';
    }
    if(!notified && phone.turnChanged(prev,now)) readPending=true;
    notified=false;
    maybeRead();
  });
  // A reload resolves history before state, but polling can see idle first.
  // Handle either order and never read an old answer or tool payload.
  function maybeRead(){
    if(!readPending || busy.value)return;
    const reply=messages.value.at(-1);
    if(reply?.role!=='assistant' || reply.text===previousReply)return;
    readPending=false;
    phone?.autoRead(reply.text);
  }
  watch(messages,maybeRead);
  onBeforeUnmount(()=>{
    phone.dictation.cancel();
    const playing=phone.player.speaking.value;
    if(playing?.startsWith(speakPrefix) || playing?.startsWith('auto:'))phone.player.stop();
  });
}
// The transcript (manual stop or the 30 s limit) joins this session's draft for review.
function dictate(){
  if(!phone)return;
  if(phone.dictation.state.value==='idle')void phone.dictation.start(heard=>{draft.value=appendTranscript(draft.value??'',heard);});
  else void phone.dictation.stop();
}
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
  if(dictating.value!=='idle' || (!prompt.trim() && !file))return;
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
  <div v-if="mobile" class="flex min-h-0 flex-1 flex-col text-sm">
    <div class="m-hide-compact flex shrink-0 items-center gap-2 px-4 pt-3 pb-2">
      <span v-if="control" class="relative block min-w-0 flex-1">
        <select class="h-11 w-full min-w-0 appearance-none truncate rounded-md border border-input bg-transparent ps-3 pe-9 shadow-xs outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-50 dark:bg-input/30" :aria-label="t('remote.model')" :disabled="busy||!enabled" :value="-1" @focus="listModels" @change="choose">
          <option disabled :value="-1">{{ info?.model.name || t('remote.model') }}</option>
          <option v-for="(m,i) in models" :key="i" :value="i">{{ m.provider }} · {{ m.name }}</option>
        </select>
        <ChevronDownIcon class="pointer-events-none absolute end-3 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
      </span>
      <span v-else class="min-w-0 flex-1 truncate text-muted-foreground">{{ info?.model.name }}<template v-if="state?.level"> · {{ state.level }}</template></span>
      <span v-if="control && info?.levels.length" class="relative block shrink-0">
        <select :disabled="busy||!enabled" :value="state?.level??''" :aria-label="t('remote.effort')" class="h-11 max-w-32 appearance-none rounded-md border border-input bg-transparent ps-3 pe-8 shadow-xs outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-50 dark:bg-input/30" @change="effort">
          <option value="" disabled>{{ t('remote.effort') }}</option><option v-for="l in info.levels" :key="l">{{ l }}</option>
        </select>
        <ChevronDownIcon class="pointer-events-none absolute end-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
      </span>
      <Button variant="ghost" size="icon-lg" class="size-11 text-muted-foreground" :disabled="loading||!online" :aria-label="t('remote.reload')" @click="load()">
        <RefreshCwIcon :class="loading?'animate-spin':''" />
      </Button>
    </div>
    <Alert v-if="error||actionFailed" variant="destructive" class="mx-4 mb-2 w-auto shrink-0"><CircleAlertIcon /><AlertDescription>{{ t('remote.failed') }}</AlertDescription></Alert>
    <Alert v-for="message in [phone?.dictation.error.value, phone?.player.error.value].filter(Boolean)" :key="message!" variant="destructive" class="mx-4 mb-2 w-auto shrink-0">
      <CircleAlertIcon /><AlertDescription class="break-words">{{ message }}</AlertDescription>
    </Alert>

    <div ref="thread" class="min-h-0 flex-1 space-y-4 overflow-y-auto overscroll-contain px-4 pt-2 break-words" :class="control || state?.queued.length ? 'pb-4' : 'pb-[calc(env(safe-area-inset-bottom)+20px)]'">
      <Button v-if="before" variant="outline" class="mx-auto flex h-11" :disabled="loading||!online" @click="load(true)">{{ t('remote.older') }}</Button>
      <div v-for="(m,i) in messages" :key="i">
        <p v-if="m.role==='user'" class="ms-auto w-fit max-w-[85%] rounded-2xl rounded-br-sm border border-border bg-secondary px-4 py-2.5 leading-relaxed whitespace-pre-wrap text-secondary-foreground">{{ m.text }}</p>
        <template v-else>
          <AssistantText :text="m.text" :remote="true" />
          <Button v-if="m.role==='assistant' && phone?.canSpeak.value" variant="ghost" size="sm" class="-ms-2 mt-1 h-11 text-muted-foreground" :aria-pressed="speakingReply(i)" @click="phone.speak(replyKey(i), m.text)">
            <Loader2Icon v-if="speakingReply(i) && phone.player.loading.value" class="animate-spin" /><SquareIcon v-else-if="speakingReply(i)" class="fill-current" /><Volume2Icon v-else />
            {{ speakingReply(i) ? t('mobile.chat.stopListening') : t('mobile.chat.listen') }}
          </Button>
        </template>
      </div>
      <p v-if="thinking" class="border-s-2 ps-3 whitespace-pre-wrap text-muted-foreground italic">{{ thinking }}</p>
      <AssistantText v-if="text" :text="text" :remote="true" />
      <p v-if="online && (busy||tool)" role="status" class="flex items-center gap-2 text-xs text-muted-foreground">
        <Loader2Icon class="size-3.5 shrink-0 animate-spin" /><span class="truncate">{{ tool || t('remote.working') }}</span>
      </p>
      <div v-if="children.length" class="flex flex-wrap gap-1.5">
        <Badge v-for="(child,i) in children" :key="i" variant="outline">{{ child.name }} · {{ child.status }}</Badge>
      </div>
    </div>

    <div v-if="control || state?.queued.length" class="shrink-0 space-y-2 border-t bg-background px-3 pt-2.5 pb-[max(10px,env(safe-area-inset-bottom))]">
      <div v-if="state?.queued.length" class="max-h-32 divide-y overflow-y-auto rounded-xl border bg-card">
        <div v-for="item in state.queued" :key="item.id" class="flex items-center gap-2 ps-3 pe-1">
          <ClockIcon class="size-4 shrink-0 text-muted-foreground" />
          <span class="min-w-0 flex-1 truncate">{{ item.text }}</span>
          <Button v-if="control" variant="ghost" class="h-11 shrink-0 text-xs text-destructive" :disabled="!enabled" @click="act(()=>remoteCall(peerId,'sessions.cancelQueued',{target,itemId:item.id}))">{{ t('remote.cancel') }}</Button>
        </div>
      </div>
      <template v-if="control">
        <Button v-if="busy" variant="outline" class="h-11 w-full" :disabled="!enabled" @click="act(()=>remoteCall(peerId,'sessions.stop',target))"><SquareIcon class="fill-current" />{{ t('remote.stop') }}</Button>
        <Button v-else-if="state?.status==='stopped'" variant="outline" class="h-11 w-full" :disabled="!enabled" @click="act(()=>remoteCall(peerId,'sessions.open',target))"><PlayIcon />{{ t('remote.open') }}</Button>
        <QuestionPrompt v-if="question" :key="question.id" v-model="answer" :question="question" :busy="!enabled" :max-width="720" :position="1" :total="1" @answer="reply" @cancel="reply({cancelled:true})" />
        <form v-else class="rounded-xl border border-border bg-card shadow-sm transition-colors focus-within:border-primary/45" @submit.prevent="phone?.primeForAutoRead(); submit()">
          <div v-if="image" class="px-2 pt-2">
            <Button type="button" variant="secondary" size="sm" class="h-11" :aria-label="`${image.mimeType} ×`" @click="image=null"><PaperclipIcon />{{ image.mimeType }}<XIcon /></Button>
          </div>
          <textarea v-model="draft" rows="1" :placeholder="t('remote.write')" :aria-label="t('remote.write')" class="m-composer-input block max-h-36 min-h-11 w-full resize-none bg-transparent px-3 pt-3 pb-1 leading-6 outline-none field-sizing-content placeholder:text-muted-foreground" @keydown.ctrl.enter.prevent="submit" />
          <div class="flex items-center justify-between gap-1 p-1.5">
            <label :title="t('remote.image')" class="inline-flex size-11 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors focus-within:ring-3 focus-within:ring-ring/50 active:bg-muted">
              <PaperclipIcon class="size-5" /><input type="file" class="sr-only" :aria-label="t('remote.image')" accept="image/png,image/jpeg,image/webp,image/gif" @change="pick" />
            </label>
            <Button v-if="phone?.canDictate.value" type="button" variant="ghost" size="icon-lg" class="size-11" :class="dictating==='recording' ? 'text-destructive' : 'text-muted-foreground'"
              :disabled="dictating==='transcribing'" :aria-pressed="dictating==='recording'" :aria-label="dictating==='recording' ? t('mobile.chat.stopDictation') : t('mobile.chat.dictate')" @click="dictate">
              <Loader2Icon v-if="dictating==='transcribing'" class="size-5 animate-spin" /><SquareIcon v-else-if="dictating==='recording'" class="fill-current" /><MicIcon v-else class="size-5" />
            </Button>
            <Button v-if="dictating==='recording'" type="button" variant="ghost" size="icon-lg" class="size-11 text-muted-foreground" :aria-label="t('mobile.chat.cancelDictation')" @click="phone?.dictation.cancel()"><XIcon /></Button>
            <span class="min-w-0 flex-1 truncate text-xs text-muted-foreground" role="status">{{ dictating==='recording' ? t('mobile.voice.recording',{seconds:phone?.dictation.elapsed.value??0,max:phone?.dictation.limit??0}) : dictating==='transcribing' ? t('mobile.voice.transcribing') : '' }}</span>
            <Button type="submit" size="icon-lg" class="size-11 rounded-lg bg-primary text-primary-foreground hover:bg-primary/90" :disabled="!enabled || dictating!=='idle' || (!draft.trim()&&!image)" :aria-label="t(busy?'remote.queue':'remote.send')">
              <ArrowUpIcon class="size-5" />
            </Button>
          </div>
        </form>
      </template>
    </div>
  </div>
  <div v-else class="flex min-h-0 flex-1 flex-col gap-2">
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
