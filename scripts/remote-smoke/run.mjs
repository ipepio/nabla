// Opt-in Linux smoke: dbus-run-session -- node scripts/remote-smoke/run.mjs
// Needs GTK Broadway, a debug Nabla binary, and the normal desktop dependencies.
// This tests discovery, so unlike unit tests it can contact Iroh discovery and relays.
import { createServer } from 'vite';
import { spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { once } from 'node:events';
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { tmpdir } from 'node:os';
import { setTimeout as sleep } from 'node:timers/promises';
import manifest from '../../package.json' with {type:'json'};
const {version} = manifest;

const binary = resolve('src-tauri/target/debug/nabla');
if (!existsSync(binary)) throw Error('Run cargo build --locked -p nabla --no-default-features --bin nabla first');
const root = mkdtempSync(join(tmpdir(), 'remote-desktop-'));
const syncPath = '/__remote_check_'+randomUUID();
const data = new Map();
const processes = new Set();
const bin = join(root, 'pi');
const env = { PATH:`${root}:/usr/bin:/bin`, LANG:'C.UTF-8', HOME:root,
  XDG_RUNTIME_DIR: root, DBUS_SESSION_BUS_ADDRESS: process.env.DBUS_SESSION_BUS_ADDRESS,
  GDK_BACKEND:'broadway', NO_AT_BRIDGE:'1', WEBKIT_DISABLE_COMPOSITING_MODE:'1', WEBKIT_DISABLE_DMABUF_RENDERER:'1' };
let failed;
function start(exe, args, extra = {}) {
  const proc=spawn(exe,args,{env:{...env,...extra},cwd:root,stdio:['ignore','ignore','pipe']});
  processes.add(proc);
  let diagnostics='';
  proc.stderr.on('data',chunk=>{diagnostics=(diagnostics+chunk).slice(-1800);});
  proc.on('error',e=>{failed=e;});
  proc.on('exit',(code,signal)=>{
    if(processes.delete(proc)) failed = Error(`${exe} exited (${code||signal}): ${diagnostics.replace(/Bearer \S+/g,'[redacted]')}`);
  });
  return proc;
}
async function stop(proc) {
  processes.delete(proc);
  if(proc.exitCode!==null || proc.signalCode!==null)return;
  const closed=once(proc,'exit');
  proc.kill('SIGTERM');
  const timer=setTimeout(()=>proc.kill('SIGKILL'),3000);
  await closed;
  clearTimeout(timer);
}
function launch(role, display) {
  const home=join(root,role);
  const config=join(home,'.config','com.ipepio.nabla');
  mkdirSync(config,{recursive:true});
  writeFileSync(join(home,'.remote-smoke'),'');
  if(role==='host'){
    const agent=join(home,'.local/share/com.ipepio.nabla/pi-agent');
    mkdirSync(agent,{recursive:true});
    mkdirSync(join(home,'Shared projects','Reports','February'),{recursive:true});
    mkdirSync(join(home,'Shared projects','.hidden'),{recursive:true});
    writeFileSync(join(home,'Shared projects','private.txt'),'fixture');
    writeFileSync(join(agent,'models.json'),JSON.stringify({providers:{
      fixture:{baseUrl:'http://127.0.0.1:1/v1',api:'openai-completions',models:[
        {id:'qa-only',name:'Offline fixture'}, {id:'disabled',name:'Disabled',enabled:false},
      ]},
    }}));
  }
  writeFileSync(join(config,'settings.json'),JSON.stringify({theme:'dark',piBinary:bin,language:'en',permissionMode:'read'}));
  return start(binary,[],{HOME:home,XDG_CONFIG_HOME:join(home,'.config'),XDG_DATA_HOME:join(home,'.local/share'),
    XDG_CACHE_HOME:join(home,'.cache'),BROADWAY_DISPLAY:display});
}
async function check(label,test) {
  const until=Date.now()+90000;
  while(!test()) {
    if(failed)throw failed;
    if(Date.now()>until)throw Error(`timeout waiting for ${label}`);
    await sleep(100);
  }
}
const smoke={
  name:'nabla-isolated-smoke',
  configureServer(server){
    server.middlewares.use(syncPath,async(req,res)=>{
      if(req.method!=='POST' || req.headers['content-type']!=='application/json' || req.headers.origin!=='http://localhost:1420'){
        res.writeHead(403).end();return;
      }
      let body='';
      for await (const chunk of req) body+=chunk;
      const [name,value]=JSON.parse(body);
      if(name==='progress')console.log(value);
      else if(name==='error')failed=Error(value);
      else if(value!==undefined)data.set(name,value);
      res.writeHead(200,{'Content-Type':'application/json','Cache-Control':'no-store'}).end(JSON.stringify(data.get(name)??null));
    });
  },
  transformIndexHtml(){
    return [
      {tag:'script',injectTo:'head-prepend',children:`localStorage.setItem('nabla.whatsNew.seenVersion',${JSON.stringify(version)})`},
      {tag:'script',attrs:{type:'module'},injectTo:'body',children:`
        import { run } from '/scripts/remote-smoke/driver.js';
        const exchange=async (...args)=>(await fetch('${syncPath}',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(args)})).json();
        run(${JSON.stringify(root)},exchange).catch(e=>exchange('error',String(e).slice(0,200)));
      `},
    ];
  },
};
let server;
try {
  copyFileSync(join(import.meta.dirname,'pi.mjs'),bin);
  chmodSync(bin,0o700);
  server=await createServer({plugins:[smoke],server:{host:'localhost',port:1420,strictPort:true,hmr:false,cors:false},logLevel:'error'});
  await server.listen();
  const port=20000+process.pid%20000;
  for (const [i,display] of [':81',':82'].entries()) start('broadwayd',['--address=127.0.0.1',`--port=${port+i}`,display]);
  await sleep(400);
  if(failed)throw failed;
  launch('host',':81');
  const client=launch('client',':82');
  await check('approval',()=>existsSync(join(root,'host/approved')));
  await stop(client);
  data.set('restart',true);
  writeFileSync(join(root,'host/client-down'),'');
  await check('completion without client',()=>existsSync(join(root,'host/complete')));
  console.log('host: approved once, completed with client process stopped');
  launch('client',':82');
  await check('revocation',()=>data.get('done'));
  if(failed)throw failed;
  console.log('PASS desktop ↔ desktop');
} finally {
  await Promise.all([...processes].map(stop));
  await server?.close();
  rmSync(root,{recursive:true,force:true});
}
