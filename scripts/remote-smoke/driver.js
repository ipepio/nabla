// Loaded only by the smoke server in isolated WebKit windows. Exercise Vue controls and the public IPC seam.
import { getSettings, listWorkspaces, liveSessionIds, onRemoteEvent, remoteCall, remoteStatus, saveTask, listTasks, runTask, endTask } from '/src/contracts/commands.ts';

const sleep = n => new Promise(resolve => setTimeout(resolve, n));
const button = name => [...document.querySelectorAll('button')].find(el =>
  !el.disabled && (el.getAttribute('aria-label') === name || el.textContent.trim() === name));
const field = name => document.querySelector(`[aria-label="${name}"]`);
function type(el, value) {
  el.value = value;
  el.dispatchEvent(new Event('input',{bubbles:true}));
}
function assert(value, reason) { if (!value) throw Error(reason); }
async function wait(name, f) {
  const end = Date.now()+30000;
  while (Date.now() < end) {
    const found = await f();
    if (found) return found;
    await sleep(100);
  }
  throw Error('timeout: '+name+'; hidden='+document.hidden+'; alerts='+document.querySelectorAll('[role=alert]').length);
}
async function click(name) { (await wait(name,()=>button(name))).click(); }
async function refused(call) {
  try { await call(); } catch { return true; }
  return false;
}

export async function run(root, exchange) {
  const {piBinary} = await getSettings();
  const [workspace] = await listWorkspaces();
  const role = ['host','client'].find(r => workspace?.path === `${root}/${r}`);
  if (!role || piBinary !== `${root}/pi`) throw Error('refusing non-fixture profile');
  const report = step => exchange('progress', `${role}: ${step}`);
  const shared = name => wait(name,()=>exchange(name));
  await report('isolated Tauri profile loaded');
  if (role === 'host') {
    const definition = await saveTask(workspace.id, null, null, {
      name:'Smoke report', instructions:'PRIVATE_TASK_FIXTURE', provider:'nan',model:'deepseek-v4-flash',
      effort:null, mode:'assisted', access:null, schedule:null, automatic:false, timeoutMinutes:2,
      waitTimeoutMinutes:2, requiredFile:null, automation:null,
    });
    await click('Settings');
    await click('Linked devices');
    const toggle=await wait('host switch',()=>field('Allow connections to this Nabla'));
    assert(toggle.getAttribute('aria-checked')==='false','host on by default');
    toggle.click();
    await click('Pair a device');
    const invite=await wait('pair code',()=>field('Paste pairing code')?.value);
    await wait('QR',()=>document.querySelector('img[alt="Pair a device"]')?.naturalWidth);
    await exchange('offer',invite);
    await report('generated QR and invite');
    const pending=await wait('approval',async()=>(await remoteStatus()).pending);
    assert(pending.peerId===await shared('clientId'),'unexpected client');
    await wait('read only',()=>document.querySelector('input[type=radio][value=read]:checked'));
    const initial = await runTask(workspace.id, definition.id, definition.revision, 'local-preview', null);
    await wait('host waiting', async () => (await listTasks(workspace.id)).runs[0]?.status === 'waitingForUser');
    await click('Authorize');
    await shared('readChecked');
    await endTask(workspace.id, initial.id, true);
    await click('Control');
    await report('granted control');
    const finished=await wait('finished task',async()=> (await listTasks(workspace.id)).runs.find(r=>r.status==='completed'));
    await exchange('closedTaskId',finished.sessionId);
    await shared('resumed');
    await click('Revoke');
    await wait('revoked',async()=>!(await remoteStatus()).config.inboundPeers.length);
    await exchange('revoked',true);
    return;
  }
  const restart=await exchange('restart');
  await click('Remote workstations');
  if (!restart) {
    const input=await wait('code input',()=>field('Paste pairing code'));
    const code=await shared('offer');
    type(input,code);
    type(field('Device name'),'Smoke client');
    await click('Link another Nabla');
    await exchange('clientId',await wait('identity',async()=>(await remoteStatus()).nodeId));
  }
  const id=await wait('connected',async()=>(await remoteStatus()).connected[0]);
  assert((await remoteStatus()).nodeId===await shared('clientId'),'identity changed');
  const ws=(await remoteCall(id,'workspaces.list',null))[0].id;
  if(!restart){
    assert(await refused(()=>remoteCall(id,'sessions.start',{workspaceId:ws})),'read could start a turn');
    assert((await remoteCall(id,'sessions.list',{workspaceId:ws})).length===0,'unexpected session');
    const board=await remoteCall(id,'tasks.list',{workspaceId:ws,before:null});
    const task=board.definitions[0];
    assert(task.name==='Smoke report' && !JSON.stringify(board).includes('PRIVATE_TASK_FIXTURE'),'Task projection');
    const runId = board.runs[0].id;
    const view = await remoteCall(id,'tasks.historyPage',{workspaceId:ws,runId,before:null});
    assert(view.run.status==='waitingForUser' && view.questions.length===0 && view.expiresAt===null,'read exposed pending Task question');
    assert(await refused(()=>remoteCall(id,'tasks.answer',{workspaceId:ws,runId,requestId:'task-check',answer:{confirmed:true}})),'read could approve');
    assert(await refused(()=>remoteCall(id,'tasks.cancel',{workspaceId:ws,runId})),'read could cancel');
    assert(await refused(()=>remoteCall(id,'tasks.run',{workspaceId:ws,taskId:task.id,revision:task.revision,requestId:'blocked'})),'read could run a Task');
    await report('read succeeded, chat and Task mutations denied');
    await exchange('readChecked',true);
  }
  await wait('scope control',async()=>{
    const s=await remoteStatus();
    return s.connected.includes(id)&&s.config.outboundPeers[0]?.scope==='control';
  });
  const select=await wait('peer option',()=>document.querySelector(`select option[value="${id}"]`)?.parentElement);
  select.value=id;
  select.dispatchEvent(new Event('change',{bubbles:true}));
  if (!restart) {
    await click('Workspace tasks');
    await click('Run now');
    await click('Confirm run');
    await wait('Task question',()=>field('Continue report?')?.querySelector('[role=option][aria-disabled=false]'));
    field('Continue report?').querySelector('[role=option]').click();
    await wait('Task result',()=>document.body.textContent.includes('remote task completed'));
    assert(!document.body.textContent.includes('PRIVATE_TASK_FIXTURE'),'expanded Task prompt exposed');
    const closed={workspaceId:ws,sessionId:await shared('closedTaskId')};
    for (const method of ['sessions.open','sessions.stop','sessions.state']) {
      assert(await refused(()=>remoteCall(id,method,closed)),`Task accepted ${method}`);
    }
    assert(await refused(()=>remoteCall(id,'sessions.sendPrompt',{...closed,text:'never send',images:[]})),'Task accepted a chat prompt');
    await click('Back to tasks');
    await click('Run now');
    await click('Confirm run');
    await wait('second Task question',()=>field('Continue report?'));
    await click('Cancel run');
    await wait('cancelled Task',()=>document.body.textContent.includes('Cancelled'));
    await click('Back to tasks');
    await click('Pause');
    await wait('paused Task',async()=> (await remoteCall(id,'tasks.list',{workspaceId:ws,before:null})).definitions[0].paused);
    const after=await remoteCall(id,'tasks.list',{workspaceId:ws,before:null});
    assert(after.runs.length===3 && after.runs[1].status==='completed' && after.runs[0].status==='cancelled' && after.runs[2].status==='cancelled','wrong run history');
    assert((await remoteCall(id,'sessions.list',{workspaceId:ws})).length===0,'Task appeared in chat list');
    await report('Task run, question, result, closed-session isolation, cancellation and pause');
    await click('Sessions');
    await click('New conversation');
    const input=await wait('remote composer',()=>field('Message the agent on this workstation…'));
    const sessionId=(await remoteCall(id,'sessions.list',{workspaceId:ws}))[0].id;
    const target={workspaceId:ws,sessionId};
    await exchange('target',target);
    const deltas=[];
    const off=await onRemoteEvent(({peerId,update})=>{
      if(peerId===id && update.sessionId===String(sessionId) && update.event.type==='text_delta') deltas.push(update.event.delta);
    });
    await wait('session ready',async()=>(await remoteCall(id,'sessions.state',target)).status==='ready');
    type(input,'test turn');
    await click('Send');
    await wait('streamed response',()=>document.body.textContent.includes('streaming from host')&&deltas.join('')==='streaming from host');
    off();
    await report('turn started on host and rendered live on client');
    await wait('approval card',()=>field('Continue smoke test?'));
    await remoteCall(id,'sessions.sendPrompt',{...target,text:'remove this',images:[]});
    await click('Remove from queue');
    await wait('queue cancellation',async()=>!(await remoteCall(id,'sessions.state',target)).queued.length);
    await wait('enabled approval',()=>field('Continue smoke test?')?.querySelector('[role=option][aria-disabled=false]'));
    field('Continue smoke test?').querySelector('[role=option]').click();
    await report('queue cancelled and approval submitted');
    return;
  }
  const target=await shared('target');
  await click('test turn');
  await wait('recovered history',()=>document.body.textContent.includes('completed while disconnected'));
  const page=await remoteCall(id,'sessions.historyPage',{target,before:null});
  assert(page.messages.length===2 && page.messages[1].text==='completed while disconnected','lost or duplicated messages');
  assert(!(await liveSessionIds()).length,'client spawned agent');
  await report('reconnected without re-pairing, exactly one turn in history, no local agent');
  await exchange('resumed',true);
  await shared('revoked');
  await wait('disconnect',async()=>!(await remoteStatus()).connected.includes(id));
  await sleep(2200);
  assert(await refused(()=>remoteCall(id,'sessions.state',target)),'revoked access');
  assert(!field('Message the agent on this workstation…'),'offline controls still enabled');
  await report('revoked, reconnect refused, controls unavailable');
  await exchange('done',true);
}
