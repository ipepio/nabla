// Exercise the bundled Pi tool, not a reconstruction of its result. Only the
// unused TypeBox schema constructors are stubbed; no agent or provider runs.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
registerHooks({
  resolve(id, ctx, next) {
    if (id === 'typebox') return { url: 'data:text/javascript,export const Type=new Proxy({}%2C{get:()=>x=>x})', shortCircuit: true };
    return next(id, ctx);
  },
});
const { default: install } = await import('../resources/nabla-ask.ts');
const tools = new Map();
install({ registerTool(tool) { tools.set(tool.name, tool); } });

async function run(response: string | undefined) {
  const options = ['Alpha', 'Beta'];
  let requests = 0;
  const result = await tools.get('ask_select').execute('ask-1', {title:'Which?',options}, null, null, {
    hasUI:true,
    ui:{select:async (title,rows)=>{
      requests++;
      assert.equal(title,'[nabla:ask_select] Which?');
      assert.deepEqual(rows,options);
      return response;
    }},
  });
  assert.equal(requests,1);
  return result;
}

test('a write-in returns verbatim as the result of the original selection tool',async()=>{
  const answer='Instead, use both.\nStart with Beta.';
  const result=await run(answer);
  assert.deepEqual(result.details,{answer,cancelled:false});
  assert.equal(result.content[0].text,`The human wrote: ${answer}`);
});

test('listed answers and genuine cancellations keep their original meaning',async()=>{
  assert.equal((await run('Alpha')).content[0].text,'The human chose: Alpha');
  assert.deepEqual((await run(undefined)).details,{answer:null,cancelled:true});
});
