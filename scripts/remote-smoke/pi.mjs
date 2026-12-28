#!/usr/bin/env node
// Inert Pi fixture. Never resolve a provider or execute a tool.
import { createInterface } from 'node:readline';
import { appendFileSync, existsSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const args = process.argv.slice(2);
if (!args.includes('--session')) {
  console.log('[]');
  process.exit(0);
}
const file = args[args.indexOf('--session') + 1];
const dir = process.env.HOME;
if (!existsSync(join(dir, '.remote-smoke')) || !file.startsWith(dir + '/')) process.exit(2);
let model = { provider: 'nan', id: 'deepseek-v4-flash', name: 'Smoke', input: ['text'] };
const emit = frame => console.log(JSON.stringify(frame));
function record(role, content) {
  appendFileSync(file, JSON.stringify({ type: 'message', message: { role, content } }) + '\n');
}
const task = file.includes('/task-');
let waiting = false;
let answered = false;
for await (const line of createInterface({input: process.stdin})) {
  const { id, type, message, confirmed, provider, modelId, value, cancelled } = JSON.parse(line);
  if(type==='set_model'){
    if(task || waiting || provider!=='fixture' || modelId!=='qa-only')process.exit(7);
    model={provider,id:modelId,name:'Offline fixture',input:['text']};
    emit({type:'response',id,command:type,success:true,data:model});
    continue;
  }
  if (type === 'extension_ui_response') {
    if (task) {
      if (!waiting || id !== 'task-check' || confirmed !== true) process.exit(5);
      waiting = false;
      const content = 'remote task completed';
      record('assistant',content);
      emit({type:'turn_end',message:{role:'assistant',content,stopReason:'stop'},toolResults:[]});
      emit({type:'agent_end',messages:[]});
      emit({type:'agent_settled'});
      continue;
    }
    if (id === 'write-in') {
      if (!waiting || answered || cancelled || value !== 'Different answer\nsecond line') process.exit(8);
      answered = true;
      emit({type:'extension_ui_request',id:'check-1',method:'confirm',title:'Continue smoke test?',message:'No command runs.'});
      continue;
    }
    if (!answered || !waiting || id !== 'check-1' || confirmed !== true) process.exit(3);
    waiting = false;
    writeFileSync(join(dir, 'approved'), 'yes');
    const timer = setInterval(() => {
      if (!existsSync(join(dir, 'client-down'))) return;
      clearInterval(timer);
      record('assistant', 'completed while disconnected');
      emit({type:'turn_end',message:{stopReason:'stop'},toolResults:[]});
      emit({type:'agent_end',messages:[]});
      writeFileSync(join(dir, 'complete'), 'ok');
    }, 60);
    continue;
  }
  const data = type === 'get_state' ? { model, isStreaming: waiting }
    : type === 'get_available_thinking_levels' ? { levels: ['off','medium'] }
    : type === 'prompt' ? { disposition:'started' } : {};
  emit({type:'response', id, command:type, success:true, data});
  if (type !== 'prompt') continue;
  if (task) {
    if (waiting || !message.includes('PRIVATE_TASK_FIXTURE')) process.exit(6);
    record('user',message);
    waiting = true;
    emit({type:'agent_start'});
    emit({type:'extension_ui_request',id:'task-check',method:'confirm',title:'Continue report?',message:'Fixture confirmation only.'});
    continue;
  }
  if (message !== 'test turn' || waiting) process.exit(4);
  record('user', message);
  waiting = true;
  emit({type:'agent_start'});
  emit({type:'turn_start'});
  for (const [i,delta] of ['streaming ', 'from host'].entries()) {
    setTimeout(() => emit({ type: 'message_update', assistantMessageEvent: {type:'text_delta',contentIndex:0,delta} }), 200 + 400 * i);
  }
  setTimeout(() => emit({ type:'extension_ui_request', id:'write-in',method:'select',title:'[nabla:ask_select] Choose a response',options:['First','Second'] }), 1100);
}
