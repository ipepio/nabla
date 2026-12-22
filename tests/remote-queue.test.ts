import { test } from 'node:test';
import assert from 'node:assert/strict';
import { decideDelivery, queueIndex, answerOnce } from '../src/lib/remote-queue.ts';

test('remote prompts respect the host queue, process readiness and cap', () => {
  assert.equal(decideDelivery({busy:true,queue:[]},false),'refuse');
  assert.equal(decideDelivery({status:'spawning',queue:[]},false),'queue');
  assert.equal(decideDelivery({compacting:true,queue:[]},true),'queue');
  assert.equal(decideDelivery({busy:true,queue:Array(16)},true),'refuse');
  assert.equal(decideDelivery(null,true),'send');
  assert.equal(queueIndex([{id:'b'}],'a'),-1);
});
test('two devices cannot race the same answer; failure releases the lease',async()=>{
  let count=0;
  const fn=async()=>{count++;throw Error('refused')};
  await Promise.allSettled([answerOnce('1','a',fn),answerOnce('1','a',fn),answerOnce('2','a',fn)]);
  assert.equal(count,2);
  await assert.rejects(answerOnce('1','a',fn));assert.equal(count,3);
});
