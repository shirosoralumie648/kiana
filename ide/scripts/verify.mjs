// Always exercise the unpacked installer, not the assembly directory.
import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync, mkdirSync, existsSync } from 'node:fs';
import assert from 'node:assert/strict';
import { join } from 'node:path';
import { root, sha256 } from './fork.mjs';

const [target, ext] = {
  'linux-x64': ['linux-x86_64', 'deb'],
  'darwin-arm64': ['macos-aarch64', 'dmg'],
  'darwin-x64': ['macos-x86_64', 'dmg'],
  'win32-x64': ['windows-x86_64', 'exe'],
}[process.platform + '-' + process.arch];
if (process.env.KIANA_IDE_TARGET) assert.equal(process.env.KIANA_IDE_TARGET, target);
const version = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8')).version;
const name = 'kiana-ide-' + version + '-' + target + '.' + ext;
const pkg = join(root, 'dist', name);
assert.equal(readFileSync(pkg + '.sha256', 'utf8'), sha256(readFileSync(pkg)) + '  ' + name + '\n');
const stage = join(root, '.build/installed');
assert(!existsSync(stage), 'Use a clean install directory for verification');
const run = (cmd, ...args) => execFileSync(cmd, args, { stdio: 'inherit' });
let executable;
if (ext === 'deb') {
  run('dpkg-deb', '--extract', pkg, stage);
  executable = join(stage, 'usr/share/kiana-ide/kiana-ide');
} else if (ext === 'exe') {
  run(pkg, '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/NOICONS', '/DIR=' + stage);
  executable = join(stage, 'Kiana IDE.exe');
} else {
  const mount = join(root, '.build/volume');
  mkdirSync(mount, { recursive: true });
  run('hdiutil', 'attach', '-nobrowse', '-readonly', '-mountpoint', mount, pkg);
  try {
    const app = join(stage, 'Kiana IDE.app');
    run('ditto', join(mount, 'Kiana IDE.app'), app);
    run('codesign', '--verify', '--deep', '--strict', app);
    executable = join(app, 'Contents/MacOS/Kiana IDE');
  } finally {
    run('hdiutil', 'detach', mount);
  }
}
assert(existsSync(executable));
writeFileSync(join(root, '.build/installed.json'), JSON.stringify({ executable }));
console.log('Verified ' + name);
