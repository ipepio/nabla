import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const file = (name:string)=>readFileSync(new URL('../'+name,import.meta.url),'utf8');
test('mobile keeps the host control plane, embedded Pi and secret administration out',()=>{
  const config=JSON.parse(file('mobile/src-tauri/tauri.conf.json'));
  assert.notEqual(config.identifier,'com.ipepio.nabla');
  assert.match(config.app.security.csp,/default-src 'self'/);
  assert.equal(config.bundle.resources,undefined);
  const entry=file('mobile/src-tauri/src/lib.rs');
  assert.match(entry,/generate_handler!\[remote_client\]/);
  assert.doesNotMatch(entry,/admin_sudo|open_shell|remote_grant|remote_decide|save_settings/);
  const plist=file('mobile/src-tauri/Info.ios.plist');
  for(const key of ['NSCameraUsageDescription','NSLocalNetworkUsageDescription','NSBonjourServices']) assert.ok(plist.includes(key));
  const workflow=file('.github/workflows/ios.yml');
  assert.match(workflow,/macos-latest/);assert.match(workflow,/ios build .*--no-sign/);
  assert.doesNotMatch(workflow,/secrets\.|APPLE_CERTIFICATE/);
});
