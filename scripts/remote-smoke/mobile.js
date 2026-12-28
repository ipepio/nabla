// Exercise the actual mobile Vue branch in a second mount on the isolated
// Tauri client. All remote calls still go through Rust, QUIC and the host.
import { createApp } from 'vue';
import RemotePanel from '/src/components/remote/RemotePanel.vue';
import { remoteCall } from '/src/contracts/commands.ts';
import { chatContext } from '/src/lib/mobile-app.ts';
import { MOBILE_CHAT } from '/src/lib/mobile-context.ts';

export async function checkMobile({id,exchange,shared,wait,assert,refused,report}){
  const root=document.createElement('div');
  root.className='nabla-mobile';
  root.style.cssText='position:fixed;inset:0;z-index:10000;width:390px;height:844px;display:flex;--m-height:844px;--m-top:0px';
  document.body.append(root);
  const app=createApp(RemotePanel,{mobile:true});
  app.provide(MOBILE_CHAT,chatContext);
  app.mount(root);
  const tap=async label=>{
    const el=await wait('mobile '+label,()=>[...root.querySelectorAll('button')].find(b=>!b.disabled &&
      (b.getAttribute('aria-label')===label || b.textContent.trim()===label)));
    el.click();
  };
  try {
    const peer=await wait('phone peer',()=>root.querySelector('[data-hold]'));
    peer.click();
    await tap('Open workspace');
    await wait('grant instructions',()=>root.textContent.includes('choose a folder and confirm'));
    const folders=(rootId=null,parts=[])=>remoteCall(id,'workspaces.folders',{rootId,parts,offset:0});
    assert(await refused(()=>folders()),'control alone could browse');
    await exchange('wantFolders',true);
    await shared('allowedFolders');
    await tap('Refresh allowed folders');
    await tap('Shared projects');
    const listing=await folders();
    const rootId=listing.folders[0].id;
    assert(!JSON.stringify(listing).includes('/'),'absolute path exposed');
    const children=await folders(rootId);
    assert(children.folders.length===1 && children.folders[0].name==='Reports','files or hidden names leaked');
    const open=parts=>remoteCall(id,'workspaces.openFolder',{rootId,parts});
    assert(await refused(()=>open(['..'])),'outside root accepted');
    assert(await refused(()=>folders('wrong')),'unknown grant accepted');
    await tap('Reports');await tap('February');await tap('Open this folder in Nabla');
    await wait('new workspace selected',()=>root.querySelector('select')?.selectedOptions[0]?.text==='February');
    const added=await open(['Reports','February']);
    assert(String(added.id)===root.querySelector('select').value && !added.path,'wrong or unredacted workspace');
    await exchange('openedFolder',true);
    await shared('foldersRevoked');
    assert(await refused(()=>open(['Reports'])),'revoked root still usable');
    assert(await refused(()=>folders(rootId)),'revoked root still visible');
    await report('mobile #14: grant, browse, open, deduplicate, revoke and block traversal');
    await tap('New conversation');
    await report('mobile #13: creating session in selected workspace');
    await wait('phone composer',()=>root.querySelector('textarea'));
    const rows=await remoteCall(id,'sessions.list',{workspaceId:added.id});
    assert(rows.length===1,'session was not created in phone workspace');
    const target={workspaceId:added.id,sessionId:rows[0].id};
    // Reading supported effort levels leaves an idle core process 'running'.
    // Reproduce #13 with that real host state, not just a mocked ready session.
    await wait('live idle agent',async()=>{
      const state=await remoteCall(id,'sessions.state',target);
      return !state.busy && ['ready','running'].includes(state.status);
    });
    await tap('Refresh');
    await wait('model read',()=>root.querySelector('[aria-label="Model and reasoning"]')?.textContent.includes('Smoke'));
    const available=await remoteCall(id,'models.list',null);
    assert(available.some(m=>m.id==='qa-only'&&m.provider==='fixture'),'fixture missing from provider catalogue');
    await report('mobile #13: session ready, catalogue available');
    await tap('Model and reasoning');
    // A just-created session may still show the spawning snapshot until the
    // next host event/poll. The open sheet must populate without another tap.
    const picker=await wait('mobile models',()=>root.querySelector('dialog select[aria-label="Model"]'));
    const option=[...picker.options].find(o=>o.text.includes('Offline fixture'));
    assert(option && !picker.textContent.includes('Disabled'),'mobile catalogue missing or contains disabled model');
    picker.value=option.value;
    picker.dispatchEvent(new Event('change',{bubbles:true}));
    await report('mobile #13: requested model');
    await wait('model confirmed',()=>root.textContent.includes('Model confirmed by the computer.') || root.querySelector('dialog [role=alert]'));
    assert(!root.querySelector('dialog [role=alert]'),'model change rejected by host');
    const actual=(await remoteCall(id,'sessions.model',target)).model;
    assert(actual.provider==='fixture' && actual.id==='qa-only','host did not switch');
    assert(await refused(()=>remoteCall(id,'sessions.setModel',{target,provider:'fixture',modelId:'disabled'})),'disabled model accepted');
    await remoteCall(id,'sessions.stop',target);
    const saved=(await remoteCall(id,'sessions.model',target)).model;
    assert(saved.provider==='fixture' && saved.id==='qa-only','switched model not stored');
    await report('mobile #13: select, confirm with live host, reject disabled model, verify stopped session');
  } finally {app.unmount();root.remove();}
}
