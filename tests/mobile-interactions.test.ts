import { test } from 'node:test';
import assert from 'node:assert/strict';
import { relativeActivity, swipeAction, recentSessions, voiceMatches, splitRuns } from '../src/lib/mobile-presentation.ts';
import type { RemoteRun, VoicePackStatus } from '../src/contracts/types.ts';

test('edge navigation and pull refresh cannot activate on diagonal, nested or short swipes', () => {
  assert.equal(swipeAction(12,85,5,false),'back');
  assert.equal(swipeAction(60,85,0,false),null);
  assert.equal(swipeAction(15,70,65,true),null);
  assert.equal(swipeAction(70,0,90,false),null);
  assert.equal(swipeAction(70,0,90,true),'refresh');
  assert.equal(swipeAction(10,8,11,true),null);
});

test('relative time uses seconds and the selected language; no invalid date or future activity',()=>{
  assert.equal(relativeActivity(700,1000,'es'),'hace 5 minutos');
  assert.equal(relativeActivity(6400,10000,'en'),'1 hour ago');
  assert.equal(relativeActivity(0,1000,'en'),null);
  assert.equal(relativeActivity(1001,1000,'es'),'');
});

test('a remembered workspace is a hint only; never show another workstation’s rows',()=>{
  const rows=[1,2,3,4].map(id=>({id,title:String(id),live:false}));
  const data={peerId:'A',workspaceId:1,rows};
  assert.deepEqual(recentSessions(data,'B',1),[]);
  assert.deepEqual(recentSessions(data,'A',2),[]);
  assert.deepEqual(recentSessions(data,'A',1).map(r=>r.id),[1,2,3]);
});

test('runs needing a response stay distinct from running and past runs',()=>{
  const runs=['completed','waitingForUser','running','queued','cancelled'].map(status=>({status} as RemoteRun));
  const {waiting,active,history}=splitRuns(runs);
  assert.deepEqual(waiting,[runs[1]]);
  assert.deepEqual(active,[runs[2],runs[3]]);
  assert.deepEqual(history,[runs[0],runs[4]]);
});

test('voice filters combine region, installation and accent-insensitive search',()=>{
  const pack={name:'Lucía',language:'es-MX',installed:false} as VoicePackStatus;
  assert.ok(voiceMatches(pack,' lucia ','es',false));
  assert.ok(!voiceMatches(pack,'','en',false));
  assert.ok(!voiceMatches(pack,'','',true));
  assert.ok(voiceMatches({...pack,installed:true},'','',true));
});
