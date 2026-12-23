// Run after `tauri ios init`: initialization creates its own Tauri app icon and
// XcodeGen project. Rust static archives cannot propagate all their SDK links.
import { execFileSync } from 'node:child_process';
import { cpSync, existsSync, readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { join } from 'node:path';

const mobile = fileURLToPath(new URL('../mobile/', import.meta.url));
const apple = join(mobile, 'src-tauri/gen/apple');
const project = join(apple, 'project.yml');
if (!existsSync(project)) throw Error('Run npm run tauri -- ios init --ci in mobile/ first');
const run = (cwd, bin, args) => execFileSync(bin, args, {cwd, stdio: 'inherit'});
run(mobile, 'npm', ['run', 'tauri', '--', 'icon', '../src-tauri/icons/icon.png', '--ios-color', 'black', '--output', 'src-tauri/icons']);
const generated = join(mobile, 'src-tauri/icons/ios');
const catalog = join(apple, 'Assets.xcassets/AppIcon.appiconset');
// Keep the generated Apple manifest; the CLI's icon directory may omit it.
const {images} = JSON.parse(readFileSync(join(catalog, 'Contents.json'), 'utf8'));
for (const {filename} of images) {
  if (!filename || !/^AppIcon-[\w@.\-]+\.png$/.test(filename)) throw Error('Unexpected iOS icon slot');
  cpSync(join(generated, filename), join(catalog, filename));
}
const anchor = '      - sdk: WebKit.framework';
let yaml = readFileSync(project, 'utf8');
if (!yaml.includes(anchor)) throw Error('Unexpected Tauri iOS project template');
for (const sdk of ['SystemConfiguration.framework','libresolv.tbd','CoreML.framework','Accelerate.framework','AVFoundation.framework','LocalAuthentication.framework','UserNotifications.framework']) {
  const entry = `      - sdk: ${sdk}`;
  if (!yaml.includes(entry)) yaml = yaml.replace(anchor, `${anchor}\n${entry}`);
}
writeFileSync(project, yaml);
run(apple, 'xcodegen', ['generate']);
