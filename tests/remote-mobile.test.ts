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
  const commands = [...entry.matchAll(/generate_handler!\[([^\]]+)\]/g)].flatMap(match =>
    match[1].split(',').map(s => s.trim()).filter(Boolean));
  assert.ok(commands.includes('remote_client'));
  assert.deepEqual([...new Set(commands)].sort(), [
    'remote_client','mobile_settings','save_mobile_settings','mobile_authenticate','mobile_notify',
    'mobile_haptic','mobile_level','mobile_position',
    'speech::voice_list_models','speech::voice_download_model','speech::voice_cancel_download',
    'speech::voice_delete_model','speech::voice_record_start','speech::voice_record_cancel',
    'speech::voice_record_stop_and_transcribe','speech::voice_synthesize_segment',
  ].sort());
  assert.doesNotMatch(entry,/admin_sudo|open_shell|remote_grant|remote_decide|save_settings/);
  const plist=file('mobile/src-tauri/Info.ios.plist');
  for(const key of ['NSCameraUsageDescription','NSLocalNetworkUsageDescription','NSBonjourServices','NSFaceIDUsageDescription','NSMicrophoneUsageDescription']) assert.ok(plist.includes(key));
  const workflow=file('.github/workflows/ios.yml');
  assert.match(workflow,/ios init[^]*prepare-ios\.mjs[^]*ios build/);
  assert.match(workflow,/macos-latest/);assert.match(workflow,/ios build .*--no-sign/);
  assert.doesNotMatch(workflow,/secrets\.|APPLE_CERTIFICATE/);
});
