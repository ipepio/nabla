import { test } from 'node:test';
import assert from 'node:assert/strict';
import { changesFor, editableRows, modeOf } from '../src/components/session-agents/editor.ts';
import { editParentAgents, editingParent } from '../src/components/session-agents/launch.ts';

function settings() {
  return {
    global: { enabled: true, modelDefault: 'pi/fallback', profiles: [
      {name:'Reviewer', enabled:true, tools:['read'], model:'pi/review', effort:'medium'},
      {name:'Worker', enabled:true, tools:['edit'], model:null, effort:null},
      {name:'Hidden', enabled:false, tools:['bash'], model:null, effort:null},
    ] },
    overrides: {disabled:false, profiles:[]},
  };
}

test('inherited model, effort, instructions and tools are never copied into per-session settings',()=>{
  const view=settings();
  const before=structuredClone(view);
  const rows=editableRows(view);
  assert.deepEqual(rows.map(r=>r.base.name),['Reviewer','Worker']);
  assert.equal(modeOf(changesFor('custom',rows,view.overrides)),'inherit');
  rows[0].change.effort='high';
  rows[1].change.disabled=true;
  const custom=changesFor('custom',rows,view.overrides);
  assert.deepEqual(custom.profiles,[
    {name:'Reviewer',disabled:false,model:null,effort:'high'},
    {name:'Worker',disabled:true,model:null,effort:null},
  ]);
  assert.deepEqual(view,before);
  assert.equal(modeOf(custom),'custom');
  const off=changesFor('off',rows,custom);
  assert.equal(modeOf(off),'off');
  assert.deepEqual(off.profiles,custom.profiles);
  assert.deepEqual(changesFor('inherit',rows,off),{disabled:false,profiles:[]});
});

test('globally revoked roles stay unavailable and a dormant restriction is only cleared by explicit reset',()=>{
  const view=settings();
  view.overrides.profiles=[{name:'hidden',disabled:true,model:null,effort:null}];
  const rows=editableRows(view);
  assert.equal(rows.length,2);
  assert.deepEqual(changesFor('custom',rows,view.overrides),view.overrides);
  view.global.enabled=false;
  assert.deepEqual(editableRows(view),[]);
  assert.deepEqual(changesFor('off',[],view.overrides).profiles,view.overrides.profiles);
});

test('the launcher captures the exact indexed chat, including a non-active sidebar row',()=>{
  editParentAgents(5,'12','First');
  const first=editingParent.value;
  editParentAgents(8,24,'Second');
  assert.deepEqual(first,{workspaceId:5,sessionId:12,title:'First'});
  assert.deepEqual(editingParent.value,{workspaceId:8,sessionId:24,title:'Second'});
});
