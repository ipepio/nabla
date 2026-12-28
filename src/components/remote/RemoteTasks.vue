<script setup lang="ts">
// Remote task runs are not ordinary chat sessions. No model picker, writable composer or editor.
import { computed, ref, watch } from 'vue';
import { ArrowLeftIcon, CircleAlertIcon, Loader2Icon, PauseIcon, PlayIcon, RefreshCwIcon } from '@lucide/vue';
import { Alert, AlertDescription } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { t } from '@/lib/i18n';
import AssistantText from '../chat/AssistantText.vue';
import QuestionPrompt from '../chat/QuestionPrompt.vue';
import MobileQuestion from '../mobile/MobileQuestion.vue';
import MobileRuns from '../mobile/MobileRuns.vue';
import MobileSheet from '../mobile/MobileSheet.vue';
import MobileReply from '../mobile/MobileReply.vue';
import { splitRuns } from '@/lib/mobile-presentation';
import { mobileHaptic } from '@/contracts/commands';
import { formatEpochSeconds, isRunActive, runStatusToneClass } from '../tasks/task-form';
import { useTaskI18n } from '../tasks/task-copy';
import { useRemoteTasks, type TaskPanelProps } from './use-remote-tasks';

const props = defineProps<TaskPanelProps>();
const { locale, t: label } = useTaskI18n();
const { board, detail, runId, before, confirmation, busy, loading, failed, actionFailed, canAct,
  navigate, start, pause, cancel, reply, refresh, load } = useRemoteTasks(props);
const runs=computed(()=>splitRuns(board.value?.runs??[]));
const pendingCount=computed(()=>runs.value.waiting.length);
const partial=computed(()=>Boolean(board.value?.before || before.value));
const groups=computed(()=>{
  const definitions=board.value?.definitions??[];
  return [
    {title:'mobile.tasks.scheduled',items:definitions.filter(d=>d.nextAt || d.dueAt)},
    {title:'mobile.tasks.saved',items:definitions.filter(d=>!d.nextAt && !d.dueAt)},
  ] as const;
});
const stopping=ref(false);
watch([runId,canAct,()=>detail.value?.run.status],()=>{stopping.value=false;});
function back(){navigate(null,before.value);}
function manualRefresh(){
  if(!props.online || busy.value)return;
  actionFailed.value=false;
  refresh();
}
defineExpose({ refresh:manualRefresh, loading, runId, back, pendingCount, partial });
const answer = ref('');
const question = computed(() => detail.value?.questions[0]);
const active = computed(() => new Set(board.value?.runs.filter(r => isRunActive(r.status)).map(r => r.taskId)));
watch([runId, () => question.value?.id], () => { answer.value = ''; });
</script>

<template>
  <section v-if="mobile" class="flex min-h-0 flex-1 flex-col text-sm">
    <Alert v-if="failed || actionFailed" variant="destructive" class="mx-4 mb-2 w-auto shrink-0"><CircleAlertIcon /><AlertDescription>{{ t('remote.failed') }}</AlertDescription></Alert>

    <div v-if="runId" class="m-push m-inset min-h-0 flex-1 space-y-4 overflow-y-auto overscroll-contain px-4 pt-5">
      <template v-if="detail">
        <div class="space-y-1.5">
          <h3 class="text-xl font-semibold tracking-tight break-words">{{ detail.run.name }}</h3>
          <div class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
            <span class="rounded-full border px-2 py-1 text-xs" :class="runStatusToneClass(detail.run.status)">{{ label(`status.${detail.run.status}`) }}</span>
            <span>{{ formatEpochSeconds(detail.run.startedAt, locale) }} · {{ label(`mode.${detail.run.mode}`) }}</span>
          </div>
        </div>
        <template v-if="detail.run.status==='waitingForUser'">
          <p v-if="detail.expiresAt" class="text-xs text-warning">{{ t('remote.answerBy', {time:formatEpochSeconds(detail.expiresAt,locale)}) }}</p>
          <MobileQuestion v-if="control && question" :key="question.id" :question="question" :busy="!canAct" @answer="reply" />
          <p v-else class="text-muted-foreground">{{ t('remote.answerLocally') }}</p>
        </template>
        <Button v-if="detail.page.before" variant="outline" class="h-11 w-full" :disabled="!online || loading || busy" @click="load(true)">
          {{ label('history.loadOlder') }}
        </Button>
        <div v-for="(message,i) in detail.page.messages" :key="i" class="rounded-xl border bg-card p-3 break-words">
          <MobileReply :text="message.text" />
        </div>
        <Button v-if="control && isRunActive(detail.run.status)" variant="ghost" class="h-11 w-full text-destructive" :disabled="!canAct" @click="stopping=true">{{ t('mobile.tasks.end') }}</Button>
        <MobileSheet v-if="stopping && canAct" :title="t('mobile.tasks.end')" @close="stopping=false">
          <p>{{ t('mobile.tasks.stopConfirm') }}</p>
          <Button class="h-12 w-full" variant="destructive" @click="stopping=false;mobileHaptic();cancel()">{{ t('mobile.tasks.end') }}</Button>
          <Button variant="ghost" class="h-11 w-full" @click="stopping=false">{{ t('mobile.back') }}</Button>
        </MobileSheet>
        <p v-if="!detail.page.messages.length && !isRunActive(detail.run.status)" class="py-8 text-center text-muted-foreground">{{ label('history.empty') }}</p>
      </template>
      <p v-else-if="loading" role="status" class="flex items-center justify-center gap-2 py-10 text-muted-foreground"><Loader2Icon class="size-4 animate-spin" />{{ label('history.loading') }}</p>
    </div>

    <div v-else-if="board" class="m-inset min-h-0 flex-1 space-y-6 overflow-y-auto overscroll-contain px-4 pt-5">
      <p v-if="board.suspended" class="text-xs text-warning">{{ label('board.suspended') }}</p>
      <MobileRuns section="waiting" :runs="runs.waiting" :disabled="busy || !online" @open="navigate($event)" />
      <MobileRuns section="active" :runs="runs.active" :disabled="busy || !online" @open="navigate($event)" />
      <p v-if="!board.definitions.length" class="m-card p-4 text-muted-foreground">{{ label('board.empty.tasks') }}</p>
      <section v-for="group in groups" v-show="group.items.length" :key="group.title" class="space-y-2.5">
        <h3 class="m-heading">{{ t(group.title) }}</h3>
        <article v-for="task in group.items" :key="task.id" class="m-card space-y-3 p-4">
          <div class="space-y-1">
            <h3 class="font-medium break-words">{{ task.name }}</h3>
            <div class="flex flex-wrap gap-x-3 gap-y-1 text-xs text-muted-foreground">
              <span>{{ label(`mode.${task.mode}`) }}</span>
              <span v-if="task.paused">{{ label('board.paused') }}</span>
              <span v-else-if="task.dueAt" class="text-warning">{{ label('board.due.at',{time:formatEpochSeconds(task.dueAt,locale)}) }}</span>
              <span v-else-if="task.nextAt">{{ label('board.next',{time:formatEpochSeconds(task.nextAt,locale)}) }}</span>
            </div>
          </div>
          <template v-if="control && !task.paused">
            <div v-if="confirmation?.id===task.id" class="space-y-2 text-xs">
              <p>{{ t('remote.runWarning', {name:task.name,access:task.access ? label(`access.${task.access}`) : t('remote.noTools'),count:task.mcpCount}) }}</p>
              <div class="grid grid-cols-2 gap-2">
                <Button variant="outline" class="h-11" @click="confirmation=null">{{ t('common.cancel') }}</Button>
                <Button class="h-auto min-h-11 whitespace-normal" :disabled="!canAct || active.has(task.id)" @click="mobileHaptic();start()">{{ t('remote.confirmRun') }}</Button>
              </div>
            </div>
            <div v-else class="grid grid-cols-2 gap-2">
              <Button variant="outline" class="h-11" :disabled="!canAct || active.has(task.id)" @click="confirmation=task"><PlayIcon />{{ label('board.action.run') }}</Button>
              <Button variant="ghost" class="h-11" :disabled="!canAct" @click="pause(task)"><PauseIcon />{{ label('board.action.pause') }}</Button>
            </div>
          </template>
        </article>
      </section>
      <section class="space-y-3">
        <MobileRuns section="history" :runs="runs.history" :disabled="busy || !online" @open="navigate($event)" />
        <p v-if="!board.runs.length" class="text-muted-foreground">{{ label('board.empty.history') }}</p>
        <p v-if="board.before" class="text-xs text-muted-foreground">{{ t('mobile.tasks.more') }}</p>
        <p class="text-xs leading-relaxed text-muted-foreground">{{ t('remote.tasksLocal') }}</p>
        <div v-if="before || board.before" class="flex flex-wrap gap-2 pt-1">
          <Button v-if="before" variant="ghost" class="h-11 flex-1" :disabled="busy || !online" @click="navigate(null)">{{ t('remote.latestRuns') }}</Button>
          <Button v-if="board.before" variant="outline" class="h-11 flex-1" :disabled="busy || !online" @click="navigate(null,board.before)">{{ t('remote.previousRuns') }}</Button>
        </div>
      </section>
    </div>
    <p v-else-if="loading" role="status" class="flex items-center justify-center gap-2 py-10 text-muted-foreground"><Loader2Icon class="size-4 animate-spin" />{{ label('board.loading') }}</p>
  </section>
  <section v-else class="flex min-h-0 flex-1 flex-col gap-3">
    <header class="flex items-center justify-between gap-2">
      <Button v-if="runId" variant="ghost" size="sm" :disabled="busy || !online" @click="navigate(null)">
        <ArrowLeftIcon />{{ label('history.back') }}
      </Button>
      <span v-else class="text-xs text-muted-foreground">{{ t('remote.tasksLocal') }}</span>
      <Button size="icon" variant="ghost" :disabled="loading || busy || !online" :aria-label="label('board.refresh')" @click="refresh">
        <RefreshCwIcon :class="loading ? 'animate-spin' : ''" />
      </Button>
    </header>
    <p v-if="failed || actionFailed" role="alert" class="text-destructive">{{ t('remote.failed') }}</p>
    <div v-if="runId" class="min-h-0 flex-1 space-y-3 overflow-y-auto">
      <template v-if="detail">
        <div class="flex flex-wrap items-center gap-2">
          <h3 class="font-semibold break-words">{{ detail.run.name }}</h3>
          <span class="rounded-full border px-2 py-1 text-xs" :class="runStatusToneClass(detail.run.status)">
            {{ label(`status.${detail.run.status}`) }}
          </span>
          <Button v-if="control && isRunActive(detail.run.status)" size="sm" variant="outline"
            :disabled="!canAct" @click="cancel">{{ label('history.cancel') }}</Button>
        </div>
        <p class="text-xs text-muted-foreground">{{ formatEpochSeconds(detail.run.startedAt, locale) }} · {{ label(`mode.${detail.run.mode}`) }}</p>
        <template v-if="detail.run.status==='waitingForUser'">
          <p v-if="detail.expiresAt" class="text-xs text-warning">{{ t('remote.answerBy', {time:formatEpochSeconds(detail.expiresAt,locale)}) }}</p>
          <QuestionPrompt v-if="control && question" :key="question.id" v-model="answer" :question="question"
            :position="1" :total="1" :busy="!canAct" :max-width="720" @answer="reply" @cancel="reply({cancelled:true})" />
          <p v-else class="text-muted-foreground">{{ t('remote.answerLocally') }}</p>
        </template>
        <Button v-if="detail.page.before" variant="outline" :disabled="!online || loading || busy" @click="load(true)">
          {{ label('history.loadOlder') }}
        </Button>
        <div v-for="(message,i) in detail.page.messages" :key="i" class="rounded-xl border bg-background p-3 break-words">
          <AssistantText :text="message.text" remote />
        </div>
        <p v-if="!detail.page.messages.length && !isRunActive(detail.run.status)" class="text-muted-foreground">{{ label('history.empty') }}</p>
      </template>
      <p v-else-if="loading" role="status">{{ label('history.loading') }}</p>
    </div>
    <div v-else-if="board" class="min-h-0 flex-1 space-y-3 overflow-y-auto">
      <p v-if="board.suspended" class="text-xs text-warning">{{ label('board.suspended') }}</p>
      <p v-if="!board.definitions.length" class="text-muted-foreground">{{ label('board.empty.tasks') }}</p>
      <article v-for="task in board.definitions" :key="task.id" class="space-y-2 rounded-xl border bg-background p-3">
        <h3 class="font-medium break-words">{{ task.name }}</h3>
        <div class="flex flex-wrap gap-2 text-xs text-muted-foreground">
          <span>{{ label(`mode.${task.mode}`) }}</span>
          <span v-if="task.paused">{{ label('board.paused') }}</span>
          <span v-else-if="task.dueAt" class="text-warning">{{ label('board.due.at',{time:formatEpochSeconds(task.dueAt,locale)}) }}</span>
          <span v-else-if="task.nextAt">{{ label('board.next',{time:formatEpochSeconds(task.nextAt,locale)}) }}</span>
        </div>
        <template v-if="control && !task.paused">
          <div v-if="confirmation?.id===task.id" class="space-y-2 text-xs">
            <p>{{ t('remote.runWarning', {name:task.name,access:task.access ? label(`access.${task.access}`) : t('remote.noTools'),count:task.mcpCount}) }}</p>
            <div class="flex flex-wrap gap-2">
              <Button size="sm" variant="outline" @click="confirmation=null">{{ t('common.cancel') }}</Button>
              <Button size="sm" :disabled="!canAct || active.has(task.id)" @click="start">{{ t('remote.confirmRun') }}</Button>
            </div>
          </div>
          <div v-else class="flex gap-2">
            <Button size="sm" variant="outline" :disabled="!canAct || active.has(task.id)" @click="confirmation=task">{{ label('board.action.run') }}</Button>
            <Button size="sm" variant="ghost" :disabled="!canAct" @click="pause(task)">{{ label('board.action.pause') }}</Button>
          </div>
        </template>
      </article>
      <h3 class="pt-1 font-semibold">{{ t('remote.taskHistory') }}</h3>
      <p v-if="!board.runs.length" class="text-muted-foreground">{{ label('board.empty.history') }}</p>
      <button v-for="run in board.runs" :key="run.id" type="button" class="flex min-h-12 w-full items-center gap-2 border-b py-2 text-start hover:bg-accent"
        :disabled="busy || !online || !run.hasSession" @click="navigate(run.id)">
        <span class="min-w-0 flex-1"><span class="block truncate">{{ run.name }}</span>
          <span class="text-xs text-muted-foreground">{{ formatEpochSeconds(run.startedAt,locale) }}</span>
        </span>
        <span class="rounded-full border px-2 py-1 text-xs" :class="runStatusToneClass(run.status)">{{ label(`status.${run.status}`) }}</span>
      </button>
      <Button v-if="before" size="sm" variant="ghost" :disabled="busy || !online" @click="navigate(null)">{{t('remote.latestRuns')}}</Button>
      <Button v-if="board.before" size="sm" variant="outline" :disabled="busy || !online" @click="navigate(null,board.before)">{{t('remote.previousRuns')}}</Button>
    </div>
    <p v-else-if="loading" role="status">{{ label('board.loading') }}</p>
  </section>
</template>
