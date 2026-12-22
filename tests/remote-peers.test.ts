import { test } from 'node:test';
import assert from 'node:assert/strict';
import { acceptsUpdate, deviceState, remoteKey } from '../src/lib/remote-routing.ts';

test('workstations with matching local IDs never share live state or draft keys', () => {
  const t = {workspaceId:1,sessionId:2};
  assert.notEqual(remoteKey('a',t),remoteKey('b',t));
  assert.equal(acceptsUpdate('b',t,{peerId:'a',update:{sessionId:'2'}}),false);
  assert.equal(acceptsUpdate('b',t,{peerId:'b',update:{sessionId:'3'}}),false);
  assert.equal(acceptsUpdate('b',t,{peerId:'b',update:{sessionId:'2'}}),true);
});
test('stored peers are not evidence of a live connection',()=>{
  const snapshot={connected:['a'],reconnecting:['b']};
  assert.equal(deviceState(snapshot,'a'),'connected');
  assert.equal(deviceState(snapshot,'b'),'reconnecting');
  assert.equal(deviceState(snapshot,'c'),'offline');
  assert.equal(deviceState(null,'a'),'offline');
});
