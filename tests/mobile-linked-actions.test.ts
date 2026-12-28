import { test } from 'node:test';
import assert from 'node:assert/strict';
import { modelChoices, modelAvailability, folderAvailability, sameModel, phoneBusy, modelKey } from '../src/components/remote/mobile-actions.ts';

const current={id:'a',provider:'one',name:'A'};
const other={id:'a',provider:'two',name:'A'};

test('model picker uses provider and id, not a label, and explains missing alternatives',()=>{
  assert.equal(sameModel(current,other),false);
  assert.equal(sameModel(current,{...current,name:'new label'}),true);
  assert.deepEqual(modelChoices([current,other,other],current),[other]);
  assert.equal(modelAvailability(true,false,undefined,[]),'empty');
  assert.equal(modelAvailability(true,false,false,[other]),'unsupported');
  assert.equal(modelAvailability(false,false,true,[other]),'read');
  assert.equal(modelAvailability(true,true,true,[other]),'busy');
  assert.equal(modelAvailability(true,false,undefined,[other]),'ready','legacy v1 hosts already expose models.list');
});

test('process running after a metadata request does not mean an active turn',()=>{
  const idle={status:'running',busy:false,questions:[],tools:[]} as const;
  assert.equal(phoneBusy(idle),false);
  assert.equal(phoneBusy({...idle,busy:true}),true);
  assert.equal(phoneBusy({...idle,questions:[{}]}),true);
  assert.equal(phoneBusy({...idle,tools:['read']}),true);
  assert.equal(phoneBusy({...idle,status:'spawning'}),true);
  assert.notEqual(modelKey(current),modelKey(other));
  assert.notEqual(modelKey({provider:'one:a',id:'b'}),modelKey({provider:'one',id:'a:b'}));
});

test('the workspace picker fails closed for previous hosts, read and ungranted control',()=>{
  assert.equal(folderAvailability(true,{}),'unsupported');
  assert.equal(folderAvailability(false,{workspacePicker:true,workspaceAccess:true}),'read');
  assert.equal(folderAvailability(true,{workspacePicker:true}),'grant');
  assert.equal(folderAvailability(true,{workspacePicker:true,workspaceAccess:false}),'grant');
  assert.equal(folderAvailability(true,{workspacePicker:true,workspaceAccess:true}),'ready');
});
