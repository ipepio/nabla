// Exercise the real compiled phone question. No DOM, native prompts or host calls.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { test } from 'node:test';
import { compileScript, parse } from 'vue/compiler-sfc';
import { h } from 'vue';
import { renderToString } from 'vue/server-renderer';
import type { RemoteQuestion, UiAnswer } from '../src/contracts/types.ts';

const buttons = new Map<string, () => void>();
Object.assign(globalThis, { __button: (props, { slots }) => {
  const label = slots.default()[0].children;
  if (!props.disabled) buttons.set(label, props.onClick);
  return h('button', { disabled: props.disabled }, label);
} });
registerHooks({
  resolve(id, ctx, next) {
    if (id.startsWith('@/') || id === '@lucide/vue') return { url: 'phone:' + id, shortCircuit: true };
    return next(id, ctx);
  },
  load(url, ctx, next) {
    if (url.startsWith('phone:')) return { format: 'module', shortCircuit: true,
      source: 'export const Button=globalThis.__button, t=k=>k, MessageCircleQuestionIcon=()=>null, mobileHaptic=()=>{};' };
    if (url.endsWith('MobileQuestion.vue')) {
      const {descriptor}=parse(readFileSync(new URL(url),'utf8'),{filename:url});
      const {content}=compileScript(descriptor,{id:'phone',inlineTemplate:true});
      return {format:'module-typescript',source:content,shortCircuit:true};
    }
    return next(url,ctx);
  },
});
const {default: Card} = await import('../src/components/mobile/MobileQuestion.vue');
async function render(question: Partial<RemoteQuestion>, busy=false) {
  buttons.clear();
  const answers: UiAnswer[]=[];
  const html=await renderToString(h(Card,{
    question:{id:'q',title:'Review',message:null,options:[],placeholder:null,...question},busy,
    onAnswer:(v:UiAnswer)=>answers.push(v),
  }));
  return {answers,html};
}

test('no default consent or implicit form submission; reject, accept and dismiss are distinct',async()=>{
  const {answers,html}=await render({method:'confirm'});
  assert.deepEqual(answers,[]);
  assert.doesNotMatch(html,/autofocus|<form|Yes|Choose option/);
  for(const name of ['reject','accept','dismiss'])buttons.get(`mobile.chat.${name}`)!();
  assert.deepEqual(answers,[{confirmed:false},{confirmed:true},{cancelled:true}]);
  await render({method:'confirm'},true);
  assert.equal(buttons.size,0);
});

test('the mobile write-in control is opt-in and never an ACP permission option',async()=>{
  const select={method:'select',options:['One','Two']};
  assert.doesNotMatch((await render(select)).html,/chat.question.other/);
  const {html,answers}=await render({...select,allowCustom:true});
  assert.match(html,/chat.question.other/);
  buttons.get('chat.question.other')!();
  assert.deepEqual(answers,[], 'opening the field neither answers nor cancels');
  assert.doesNotMatch((await render({...select,id:'acp-perm-2',allowCustom:true})).html,/chat.question.other/);
});

test('a select response is the exact option, not a localised confirmation',async()=>{
  const {answers}=await render({method:'select',options:['Yes','No']});
  buttons.get('Yes')!();
  assert.deepEqual(answers,[{value:'Yes'}]);
});
