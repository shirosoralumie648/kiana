// Reproducible input pins. No npm postinstall hook, live workspace or
// system-installed Code binary participates in the package.
import { execFileSync } from 'node:child_process';
import { join, resolve, dirname, basename } from 'node:path';
import {
  readFileSync,
  writeFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  chmodSync,
  copyFileSync,
  renameSync,
  symlinkSync,
  readdirSync,
  lstatSync,
  rmSync,
} from 'node:fs';
import assert from 'node:assert/strict';
import { root, lock, sourcePath, patchSource, sha256 } from './fork.mjs';

import { attachApp, windows, windowsTools, macOS } from './platforms.mjs';
const platform = process.platform + '-' + process.arch;
const pin = lock.distribution.platforms[platform];
assert(pin, 'Unsupported IDE target ' + platform);
const suffix = {
  'win32-x64': 'windows-x86_64.exe',
  'darwin-arm64': 'macos-aarch64.dmg',
  'darwin-x64': 'macos-x86_64.dmg',
  'linux-x64': 'linux-x86_64.deb',
}[platform];
const distribution = lock.distribution;
const cache = resolve(process.env.KIANA_IDE_CACHE || join(root, 'cache'));
const out = join(root, 'dist');
const work = join(root, '.build');
for (const dir of [cache, out, work]) mkdirSync(dir, { recursive: true });
const temp = mkdtempSync(join(work, 'package-'));
const stage = join(temp, 'stage');
const base = join(temp, 'base');
const bin = join(temp, 'bin');
const install = join(stage, 'usr/share/kiana-ide');
const pkg = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8'));

function get(name, url) {
  const local = join(cache, name);
  if (existsSync(local)) return local;
  const partial = join(temp, name);
  execFileSync(process.platform === 'win32' ? windowsTools().curl : 'curl', [
    '--fail',
    '--silent',
    '--show-error',
    '--location',
    '--retry',
    '3',
    '--proto',
    '=https',
    '--proto-redir',
    '=https',
    '--max-time',
    '300',
    url,
    '-o',
    partial,
  ]);
  copyFileSync(partial, local);
  return local;
}

function put(path, content) {
  const file = join(stage, path);
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(file, content);
}

function executable(src, dst) {
  assert(lstatSync(src).isFile(), 'Expected a regular file: ' + src);
  if (process.platform !== 'linux') {
    copyFileSync(src, join(bin, dst));
    if (process.platform !== 'win32') chmodSync(join(bin, dst), 0o755);
    return;
  }
  execFileSync('strip', ['--strip-unneeded', '-o', join(bin, dst), src]);
  chmodSync(join(bin, dst), 0o755);
}

// The editor's upstream dependencies cover Electron. The CLI, helper and
// Node module can import newer libc symbols or need additional libraries.
function nativeDependencies() {
  const debian = join(temp, 'debian');
  mkdirSync(debian);
  mkdirSync(join(stage, 'DEBIAN'));
  writeFileSync(join(debian, 'control'), 'Source: kiana-ide\n\nPackage: kiana-ide\nArchitecture: amd64\n');
  const programs = ['kiana', 'kiana-env', 'desktop.node'].map((name) =>
    join(install, 'resources/app/extensions/kiana/bin', name),
  );
  const output = execFileSync('dpkg-shlibdeps', ['-O', ...programs], { cwd: temp, encoding: 'utf8' });
  const depends = output.match(/^shlibs:Depends=(.+)$/m)?.[1];
  assert(depends?.includes('libc6 ('), 'Missing native library dependencies');
  console.log('Kiana runtime dependencies', depends);
  return depends;
}

function permissions(path) {
  const stat = lstatSync(path);
  if (stat.isSymbolicLink()) return;
  if (stat.isDirectory()) {
    chmodSync(path, 0o755);
    for (const name of readdirSync(path)) permissions(join(path, name));
  } else {
    chmodSync(path, stat.mode & 0o111 ? 0o755 : 0o644);
  }
}

function linux({ archive: deb, source, dest }) {
  execFileSync('dpkg-deb', ['--extract', deb, base]);
  mkdirSync(dirname(install), { recursive: true });
  renameSync(join(base, 'usr/share/codium'), install);
  renameSync(join(install, 'codium'), join(install, 'kiana-ide'));
  // Drop the unused tunnel executable. Retain the MIT notice on the CLI.
  const wrapper = readFileSync(join(install, 'bin/codium'), 'utf8')
    .replaceAll('VSCodium', 'Kiana IDE')
    .replaceAll('codium', 'kiana-ide');
  rmSync(join(install, 'bin'), { recursive: true });
  mkdirSync(join(install, 'bin'));
  writeFileSync(join(install, 'bin/kiana-ide'), wrapper, { mode: 0o755 });
  mkdirSync(join(stage, 'usr/bin'), { recursive: true });
  symlinkSync('../share/kiana-ide/bin/kiana-ide', join(stage, 'usr/bin/kiana-ide'));
  attachApp(join(install, 'resources/app'), source, bin, platform);
  put(
    'usr/share/applications/kiana-ide.desktop',
    [
      '[Desktop Entry]',
      'Name=Kiana IDE',
      'Comment=Kiana Agent and Work',
      'Type=Application',
      'Exec=/usr/bin/kiana-ide %F',
      'Terminal=false',
      'Icon=kiana-ide',
      'Categories=Development;IDE;TextEditor;',
      'StartupWMClass=Kiana IDE',
      'MimeType=text/plain;inode/directory;application/x-kiana-ide-workspace;',
      '',
    ].join('\n'),
  );
  put(
    'usr/share/icons/hicolor/512x512/apps/kiana-ide.png',
    readFileSync(join(root, '../cloud/web/kiana-512.png')),
  );
  const notices = readFileSync(join(install, 'resources/app/LICENSE.txt'), 'utf8');
  put(
    'usr/share/doc/kiana-ide/copyright',
    [
      'Kiana IDE · https://github.com/shirosoralumie648/kiana',
      readFileSync(join(root, '../LICENSE'), 'utf8'),
      'Code - OSS · https://github.com/microsoft/vscode/tree/' + lock.source.commit,
      'VSCodium · https://github.com/VSCodium/vscodium/tree/' + distribution.commit,
      notices,
      'See also /usr/share/kiana-ide/LICENSES.chromium.html and resources/app/ThirdPartyNotices.txt',
      '',
    ].join('\n'),
  );
  const depends = execFileSync('dpkg-deb', ['--field', deb, 'Depends'], { encoding: 'utf8' }).trim();
  const version = pkg.version + '+oss' + distribution.tag;
  put(
    'DEBIAN/control',
    [
      'Package: kiana-ide',
      'Version: ' + version,
      'Architecture: amd64',
      'Section: editors',
      'Priority: optional',
      'Maintainer: Kiana contributors <shirosoralumie648@users.noreply.github.com>',
      'Depends: ' + [depends, nativeDependencies(), 'git'].join(', '),
      'Description: Kiana IDE with a local Agent and personal Work desk',
      '',
    ].join('\n'),
  );
  permissions(stage);
  // Only Chromium's verified upstream sandbox helper has this permission.
  const helper = join(install, 'chrome-sandbox');
  assert(lstatSync(helper).isFile());
  chmodSync(helper, 0o4755);
  execFileSync('dpkg-deb', ['--build', '--root-owner-group', '-Zzstd', '-z6', stage, dest], {
    stdio: 'inherit',
  });
}

try {
  const archive = get(
    pin.asset,
    'https://github.com/' +
      distribution.repository +
      '/releases/download/' +
      distribution.tag +
      '/' +
      pin.asset,
  );
  assert.equal(sha256(readFileSync(archive)), pin.sha256, 'Unexpected Code - OSS package digest');
  const upstream = get(
    'upstream-workbench.ts',
    'https://raw.githubusercontent.com/' +
      lock.source.repository +
      '/' +
      lock.source.commit +
      '/' +
      sourcePath,
  );
  const source = patchSource(readFileSync(upstream, 'utf8'));
  mkdirSync(bin);
  const cliDir = resolve(process.env.KIANA_IDE_CLI_DIR || join(root, '../target/release'));
  const nativeDir = resolve(process.env.KIANA_IDE_NATIVE_DIR || join(root, 'native/target/release'));
  const ext = process.platform === 'win32' ? '.exe' : '';
  for (const name of ['kiana', 'kiana-env']) executable(join(cliDir, name + ext), name + ext);
  const native = {
    linux: 'libkiana_ide_native.so',
    darwin: 'libkiana_ide_native.dylib',
    win32: 'kiana_ide_native.dll',
  };
  executable(join(nativeDir, native[process.platform]), 'desktop.node');
  if (ext) copyFileSync(join(bin, 'kiana.exe'), join(bin, 'kiana-host.exe'));
  else symlinkSync('kiana', join(bin, 'kiana-host'));

  const dest = join(out, 'kiana-ide-' + pkg.version + '-' + suffix);
  const build = { linux, darwin: macOS, win32: windows }[process.platform];
  build({ archive, stage, source, bin, platform, dest, out, version: pkg.version, temp });
  writeFileSync(dest + '.sha256', sha256(readFileSync(dest)) + '  ' + basename(dest) + '\n');
  console.log(dest);
} finally {
  rmSync(temp, { recursive: true, force: true });
}
