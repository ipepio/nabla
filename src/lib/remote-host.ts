// The workstation keeps its single FIFO and question stack; remote clients never own execution.
import { answerUiRequest, onRemoteJob, remoteReply, remoteResume, remoteTake } from '../contracts/commands';
import type { RemoteJob, RemoteQuestion } from '../contracts/types';
import { ensureSessionEvents, enqueuePrompt, recordSessionStatus, removeQueuedPrompt, resolveQuestion, sendUserTurn, sessionBuffer, sessionGeneration } from './session-store';
import { ensureBuffer } from './session/state';
import { sessionRefresh } from './session-refresh';
import { queueMessages } from './preferences';
import { answerOnce, decideDelivery, queueIndex } from './remote-queue';

const sending = new Set<string>();
function remoteQuestion(q:RemoteQuestion){
  return q.method!=='local_admin' && !q.id.startsWith('local-admin:');
}
function sameQuestion(a:RemoteQuestion,b:RemoteQuestion) {
  return remoteQuestion(a) && a.allowCustom===b.allowCustom && a.id===b.id && a.method===b.method && a.message===b.message && a.title===b.title &&
    a.placeholder===b.placeholder && JSON.stringify(a.options)===JSON.stringify(b.options);
}

export async function executeJob({target:{sessionId,workspaceId},task}: RemoteJob) {
  const key = String(sessionId);
  const buffer = sessionBuffer(key);
  if (buffer?.workspaceId != null && buffer.workspaceId !== workspaceId) return null;
  switch(task.kind) {
    case 'created': {
      const created = ensureBuffer(key, workspaceId);
      if (created.status === null) created.status='spawning';
      sessionGeneration.value++;
      sessionRefresh.note(workspaceId);
      return true;
    }
    case 'state': return {
      busy: Boolean(buffer?.busy || buffer?.compacting || sending.has(key)),
      text: buffer?.streamingText.slice(-131072) ?? '', thinking: buffer?.streamingReasoning.slice(-65536) ?? '',
      level:buffer?.thinkingLevel ?? null,
      questions:buffer?.questions.filter(remoteQuestion).slice(0,16) ?? [],
      tools:buffer?.tools.filter(t=>t.state==='running').slice(-16).map(t=>t.toolName.slice(0,128)) ?? [],
      queued:buffer?.queue.slice(0,16).map(q=>({id:q.id,text:(q.display??q.text).slice(0,160)})) ?? [],
    };
    case 'cancel': {
      const index = queueIndex(buffer?.queue??[],task.itemId);
      if(index<0) return null;
      removeQueuedPrompt(key,index);
      return true;
    }
    case 'stopped':
      if(buffer?.busy) recordSessionStatus(key,'ready',null);
      return true;
    case 'answer':
      if(!buffer?.questions.some(q=>sameQuestion(q,task.question))) return null;
      await answerOnce(key,task.question.id,async()=>{
        await answerUiRequest(workspaceId,sessionId,task.question.id,task.answer);
        resolveQuestion(key,task.question.id,task.answer);
      });
      return true;
    case 'send': {
      if(sending.has(key)) return null;
      const decision = decideDelivery(buffer,queueMessages.value);
      if(decision==='refuse') return null;
      if(decision==='queue') enqueuePrompt(key,task.text,workspaceId,task.images);
      else {
        sending.add(key);
        try { await sendUserTurn(key,workspaceId,task.text,task.images); }
        finally { sending.delete(key); }
      }
      return true;
    }
  }
}

async function handle(id:string) {
  const job = await remoteTake(id);
  if(job) await remoteReply(id,await executeJob(job).catch(()=>null));
}

export async function startRemoteHost() {
  await ensureSessionEvents();
  const release = await onRemoteJob(id=>{ void handle(id).catch(()=>{}); });
  if(import.meta.hot) import.meta.hot.dispose(release);
  // Restore an opted-in host only after its local queue responder is listening.
  await remoteResume();
}
