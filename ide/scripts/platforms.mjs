import { execFileSync, spawnSync } from 'node:child_process';
import {
  readFileSync,
  writeFileSync,
  renameSync,
  mkdirSync,
  rmSync,
  copyFileSync,
  symlinkSync,
  existsSync,
} from 'node:fs';
import { join, basename, extname, win32 } from 'node:path';
import { applyFork, root } from './fork.mjs';

const icon = join(root, '../cloud/web/kiana-512.png');
const run = (cmd, ...args) => execFileSync(cmd, args, { stdio: 'inherit' });
const pause = (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);

const hdiutil = (...args) => {
  const { status, stdout, stderr, error } = spawnSync('hdiutil', args, { encoding: 'utf8' });
  if (error) throw error;
  process.stdout.write(stdout);
  process.stderr.write(stderr);
  return { status, output: stdout + stderr };
};

// hdiutil mounts a scratch volume while it copies. Spotlight or the malware
// scanner can still be reading it when hdiutil unmounts it, which fails with
// "Resource busy". Only that error is worth another try.
export function diskImage(stage, dest, { create = hdiutil, wait = pause, tries = 5 } = {}) {
  for (let left = tries; ; left--) {
    const { status, output } = create(
      'create',
      '-ov',
      '-format',
      'UDZO',
      '-volname',
      'Kiana IDE',
      '-srcfolder',
      stage,
      dest,
    );
    if (status === 0) return;
    if (left === 1 || !output.includes('Resource busy')) {
      throw Error('hdiutil create failed with status ' + status + ': ' + output.trim());
    }
    wait(5000);
  }
}

export function attachApp(app, source, bin, platform) {
  applyFork(app, source, bin, true, platform);
  copyFileSync(join(root, '../LICENSE'), join(app, 'KIANA-LICENSE.txt'));
  copyFileSync(join(root, '../NOTICE'), join(app, 'KIANA-NOTICE.txt'));
}

export function macOS({ archive, stage, source, bin, platform, dest, temp }) {
  mkdirSync(stage);
  run('ditto', '-x', '-k', archive, stage);
  run('python3', '-B', join(root, 'scripts/macos.py'), join(stage, 'VSCodium.app'));
  const bundle = join(stage, 'Kiana IDE.app');
  const resources = join(bundle, 'Contents/Resources');
  const app = join(resources, 'app');
  const script = join(app, 'bin/codium');
  const cli = readFileSync(script, 'utf8')
    .replaceAll('VSCodium', 'Kiana IDE')
    .replaceAll('codium', 'kiana-ide');
  rmSync(join(app, 'bin'), { recursive: true });
  mkdirSync(join(app, 'bin'));
  writeFileSync(join(app, 'bin/kiana-ide'), cli, { mode: 0o755 });
  attachApp(app, source, bin, platform);
  const icons = join(temp, 'Kiana.iconset');
  mkdirSync(icons);
  for (const size of [16, 32, 128, 256, 512]) {
    for (const scale of [1, 2]) {
      const edge = String(size * scale);
      run(
        'sips',
        '-z',
        edge,
        edge,
        icon,
        '--out',
        join(icons, 'icon_' + size + 'x' + size + (scale === 2 ? '@2x' : '') + '.png'),
      );
    }
  }
  run('iconutil', '-c', 'icns', icons, '-o', join(resources, 'Kiana.icns'));
  // Local ad-hoc signature for the modified Electron bundle. Distribution
  // signing requires a Developer ID identity and notarization (see README).
  run('xattr', '-cr', bundle);
  run('codesign', '--force', '--deep', '--sign', '-', bundle);
  run('codesign', '--verify', '--deep', '--strict', bundle);
  symlinkSync('/Applications', join(stage, 'Applications'));
  diskImage(stage, dest);
}

// Git Bash can put GNU tar ahead of System32. It parses a drive letter
// as a remote host, and cannot unpack this ZIP. Use native Windows tools
// even when a shell prepends its own executables to PATH.
export function windowsTools(systemRoot = process.env.SystemRoot) {
  if (!systemRoot || !win32.isAbsolute(systemRoot)) throw Error('Expected an absolute Windows SystemRoot');
  const system = win32.join(systemRoot, 'System32');
  return { tar: win32.join(system, 'tar.exe'), curl: win32.join(system, 'curl.exe') };
}

export function windows({ archive, stage, source, bin, platform, dest, out, version }) {
  mkdirSync(stage);
  run(windowsTools().tar, '-xf', archive, '-C', stage);
  for (const suffix of ['.exe', '.VisualElementsManifest.xml'])
    renameSync(join(stage, 'VSCodium' + suffix), join(stage, 'Kiana IDE' + suffix));
  const cli = readFileSync(join(stage, 'bin/codium.cmd'), 'utf8').replaceAll(
    'VSCodium.exe',
    'Kiana IDE.exe',
  );
  rmSync(join(stage, 'bin'), { recursive: true });
  mkdirSync(join(stage, 'bin'));
  writeFileSync(join(stage, 'bin/kiana-ide.cmd'), cli);
  attachApp(join(stage, 'resources/app'), source, bin, platform);
  // A single PNG-compressed 192x192 ICO entry for the installer and shortcut.
  const png = readFileSync(join(root, '../cloud/web/kiana-192.png'));
  const header = Buffer.from([0, 0, 1, 0, 1, 0, 192, 192, 0, 0, 1, 0, 32, 0, 0, 0, 0, 0, 22, 0, 0, 0]);
  header.writeUInt32LE(png.length, 14);
  writeFileSync(join(stage, 'Kiana.ico'), Buffer.concat([header, png]));
  const iscc = [process.env['ProgramFiles(x86)'], process.env.ProgramFiles]
    .filter(Boolean)
    .map((root) => join(root, 'Inno Setup 6', 'ISCC.exe'))
    .find((compiler) => existsSync(compiler));
  run(
    iscc ?? 'iscc.exe',
    '/Qp',
    '/DStage=' + stage,
    '/DVersion=' + version,
    '/O' + out,
    '/F' + basename(dest, extname(dest)),
    join(root, 'scripts/windows.iss'),
  );
}
