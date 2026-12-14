import test from 'node:test';
import assert from 'node:assert/strict';
import { reactive, watch } from 'vue';
import { indexedTool } from '../src/lib/tool-index.ts';

test('each chip is indexed once, including misses and duplicate events', () => {
  let reads = 0;
  const tools: { toolCallId: string; i: number }[] = [];
  for (let i = 0; i < 1000; i++) {
    assert.equal(indexedTool(tools, String(i)), undefined);
    tools.push({ get toolCallId() { reads++; return String(i); }, i });
    assert.equal(indexedTool(tools, String(i))?.i, i);
    assert.equal(indexedTool(tools, '0')?.i, 0);
  }
  assert.equal(reads, 1000);
  tools.push({ toolCallId: '0', i: 1000 });
  assert.equal(indexedTool(tools, '0')?.i, 0);
  tools.length = 0;
  assert.equal(indexedTool(tools, '0'), undefined);
});

test('IDs are scoped to a list and indexed updates stay reactive', () => {
  const tools = reactive([{ toolCallId: 'one', state: 'running' }]);
  let observed = '';
  const stop = watch(() => tools[0].state, value => { observed = value; }, { flush: 'sync' });
  indexedTool(tools, 'one')!.state = 'finished';
  assert.equal(observed, 'finished');
  assert.equal(indexedTool([{ toolCallId: 'one', state: 'other' }], 'one')?.state, 'other');
  stop();
});
