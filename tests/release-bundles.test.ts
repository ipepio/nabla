import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
const workflow = (name:string) => readFileSync(`.github/workflows/${name}.yml`,'utf8');

test('tag releases gate publication on all desktop bundles and the same-revision iPhone app',()=>{
  const release = workflow('release');
  const ios = workflow('ios');
  assert.match(ios,/workflow_call:/);
  assert.match(ios,/--no-sign -t aarch64/);
  assert.match(ios,/codesign --verify --deep --strict/);
  assert.match(release,/uses: \.\/\.github\/workflows\/ios.yml/);
  assert.match(release,/tauri:build:macos-dmg/);
  assert.match(release,/needs: \[bundle, ios\]/);
  assert.match(release,/permissions:\s+contents: read/);
  assert.equal(release.match(/contents: write/g)?.length,1);
  const publish=release.slice(release.indexOf('  publish:'));
  for(const suffix of ['.dmg','.exe','.AppImage','.deb','.pkg.tar.zst','.ipa'])assert.ok(publish.includes(suffix),suffix);
  assert.match(publish,/sha256sum .*SHA256SUMS/);
  assert.match(publish,/--verify-tag/);
  assert.ok(publish.indexOf('SHA256SUMS') < publish.indexOf('--draft=false'));
});
