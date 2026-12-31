import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { buildCloudPackage, runtimeModules, stripBuildSection } from '../scripts/package.mjs';

const cloud = fileURLToPath(new URL('..', import.meta.url));
const repo = fileURLToPath(new URL('../..', import.meta.url));

function makeCloud(t) {
  const base = mkdtempSync(join(tmpdir(), 'kiana-cloud-package-test-'));
  t.after(() => rmSync(base, { recursive: true, force: true }));
  const dir = join(base, 'cloud');
  mkdirSync(dir, { recursive: true });
  for (const name of ['wrangler.toml', 'package.json', 'README.md'])
    cpSync(join(cloud, name), join(dir, name));
  for (const name of ['scripts', 'web', 'migrations'])
    cpSync(join(cloud, name), join(dir, name), { recursive: true });
  mkdirSync(join(dir, 'build'));
  writeFileSync(join(dir, 'build', 'index.js'), 'export default {};');
  writeFileSync(join(dir, 'build', 'index_bg.wasm'), '\0asm');
  return { base, dir };
}

test('buildCloudPackage writes the Node-only archive without the Rust build section', (t) => {
  const { base, dir } = makeCloud(t);
  const out = join(base, 'kiana-cloud-1.2.3.tar.gz');
  assert.equal(buildCloudPackage({ version: '1.2.3', out, cloud: dir, repo }), out);
  const listed = spawnSync('tar', ['-tzf', out], { encoding: 'utf8' });
  assert.equal(listed.status, 0, listed.stderr);
  const names = listed.stdout.split('\n').filter(Boolean);
  const top = 'kiana-cloud-1.2.3/';
  assert.ok(names.every((name) => name === top.slice(0, -1) || name.startsWith(top)));
  const files = new Set(names.filter((name) => !name.endsWith('/')));
  for (const name of [
    'VERSION',
    'package.json',
    'wrangler.toml',
    'README.md',
    'LICENSE',
    'NOTICE',
    'build/index.js',
    'build/index_bg.wasm',
    'scripts/deploy.mjs',
    'scripts/doctor.mjs',
    'scripts/worker-cpu.mjs',
    'scripts/wrangler.mjs',
    'scripts/vapid.mjs',
    'scripts/node.mjs',
  ])
    assert.ok(files.has(top + name), name);
  assert.ok([...files].some((name) => name.startsWith(top + 'web/')));
  assert.ok([...files].some((name) => name.startsWith(top + 'migrations/') && name.endsWith('.sql')));
  assert.ok(
    !names.some((name) => /node_modules|(^|\/)target(\/|$)|Cargo\.(toml|lock)|\.test\.mjs|console-visual/.test(name)),
  );
  const read = (name) =>
    spawnSync('tar', ['-xOzf', out, top + name], { encoding: 'utf8' }).stdout;
  assert.equal(read('VERSION').trim(), '1.2.3');
  assert.deepEqual(JSON.parse(read('package.json')), {
    name: 'kiana-cloud',
    private: true,
    type: 'module',
    version: '1.2.3',
    scripts: {
      'deploy:setup': 'node scripts/deploy.mjs',
      doctor: 'node scripts/doctor.mjs',
    },
    wranglerVersion: '4.176.0',
  });
  const toml = read('wrangler.toml');
  assert.doesNotMatch(toml, /^\[build\]/m);
  assert.doesNotMatch(toml, /worker-build/);
  assert.match(toml, /^main = "build\/index\.js"$/m);
  assert.match(toml, /^\[assets\]$/m);
  assert.match(toml, /^\[\[d1_databases\]\]$/m);
  assert.match(toml, /^\[\[r2_buckets\]\]$/m);
  assert.match(toml, /^\[\[durable_objects\.bindings\]\]$/m);
  assert.match(toml, /^\[triggers\]$/m);
  assert.match(toml, /^crons = \["\*\/15 \* \* \* \*"\]$/m);
});

test('buildCloudPackage refuses a tree without the built Worker', (t) => {
  const { base, dir } = makeCloud(t);
  rmSync(join(dir, 'build', 'index.js'));
  assert.throws(
    () => buildCloudPackage({ version: '1.2.3', out: join(base, 'x.tar.gz'), cloud: dir, repo }),
    /build\/index\.js/,
  );
});

test('buildCloudPackage refuses a tree without the Worker wasm', (t) => {
  const { base, dir } = makeCloud(t);
  rmSync(join(dir, 'build', 'index_bg.wasm'));
  assert.throws(
    () => buildCloudPackage({ version: '1.2.3', out: join(base, 'x.tar.gz'), cloud: dir, repo }),
    /index_bg\.wasm/,
  );
});

test('buildCloudPackage refuses an invalid version', (t) => {
  const { base, dir } = makeCloud(t);
  for (const bad of ['v1', '1.2', '1.2.3 x', '1.2.3-', '1..2', '01.2.3', '1.2.3-01', '1.2.3-alpha.01'])
    assert.throws(
      () => buildCloudPackage({ version: bad, out: join(base, 'x.tar.gz'), cloud: dir, repo }),
      /version/,
    );
});

test('stripBuildSection drops only the build section', () => {
  const out = stripBuildSection(
    'name = "x"\n\n[build]\ncommand = "worker-build --release --locked"\n\n[assets]\ndirectory = "./web"\n',
  );
  assert.doesNotMatch(out, /\[build\]|worker-build/);
  assert.match(out, /^name = "x"$/m);
  assert.match(out, /^\[assets\]$/m);
  for (const header of ['[ build ]', '["build"]', '[build.upload]', '[[build]]']) {
    const text = 'name = "x"\n' + header + '\ncommand = "worker-build"\n[assets]\ndirectory = "./web"\n';
    const stripped = stripBuildSection(text);
    assert.doesNotMatch(stripped, /worker-build/, header);
    assert.match(stripped, /^\[assets\]$/m, header);
  }
});

test('runtimeModules follows transitive imports and rejects missing files', (t) => {
  const base = mkdtempSync(join(tmpdir(), 'kiana-cloud-imports-'));
  t.after(() => rmSync(base, { recursive: true, force: true }));
  const scripts = join(base, 'scripts');
  mkdirSync(join(scripts, 'sub'), { recursive: true });
  writeFileSync(join(scripts, 'deploy.mjs'), "import { a } from './a.mjs';\nimport './b.mjs';\n");
  writeFileSync(join(scripts, 'doctor.mjs'), "import { c } from './sub/c.mjs';\n");
  writeFileSync(join(scripts, 'a.mjs'), 'export const a = 1;\n');
  writeFileSync(join(scripts, 'b.mjs'), 'export const b = 2;\n');
  writeFileSync(join(scripts, 'sub', 'c.mjs'), 'export const c = 3;\n');
  assert.deepEqual(runtimeModules(scripts), ['a.mjs', 'b.mjs', 'deploy.mjs', 'doctor.mjs', 'sub/c.mjs']);
  writeFileSync(join(scripts, 'deploy.mjs'), "import './missing.mjs';\n");
  assert.throws(() => runtimeModules(scripts), /missing\.mjs/);
});

test('package CLI prints usage and exits non-zero without arguments', () => {
  const result = spawnSync(process.execPath, [join(cloud, 'scripts', 'package.mjs')], {
    encoding: 'utf8',
  });
  assert.equal(result.status, 1);
  assert.match(result.stdout, /--version/);
});

test('package archive has no symlinks or path traversal', (t) => {
  const { base, dir } = makeCloud(t);
  const out = join(base, 'kiana-cloud-1.2.3.tar.gz');
  buildCloudPackage({ version: '1.2.3', out, cloud: dir, repo });
  const verbose = spawnSync('tar', ['-tvzf', out], { encoding: 'utf8' }).stdout;
  for (const line of verbose.split('\n').filter(Boolean))
    assert.match(line.charAt(0), /^[-d]$/, line);
  assert.ok(!verbose.includes(' -> '));
  assert.ok(!verbose.includes('..'));
  assert.equal(readFileSync(out).length > 0, true);
});

test('buildCloudPackage rejects a symlink in the package tree', (t) => {
  if (process.platform === 'win32') return;
  const { base, dir } = makeCloud(t);
  symlinkSync(join(dir, 'build', 'index.js'), join(dir, 'build', 'link.js'));
  assert.throws(
    () => buildCloudPackage({ version: '1.2.3', out: join(base, 'x.tar.gz'), cloud: dir, repo }),
    /符号链接/,
  );
});
