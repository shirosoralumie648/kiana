// Build the Node-only kiana-cloud release archive from a built cloud tree.
import { spawnSync } from 'node:child_process';
import {
  cpSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { requireNode } from './node.mjs';
import { wranglerPin } from './wrangler.mjs';

export const PACKAGE_NAME = 'kiana-cloud';
export const WRANGLER_VERSION = '4.176.0';

const cloudRoot = fileURLToPath(new URL('..', import.meta.url));
const repoRoot = join(cloudRoot, '..');

requireNode();

const PRERELEASE_IDENTIFIER = '(?:0|[1-9][0-9]*|[0-9A-Za-z-]*[A-Za-z-][0-9A-Za-z-]*)';
const SEMVER = new RegExp(
  `^(?:0|[1-9][0-9]*)\\.(?:0|[1-9][0-9]*)\\.(?:0|[1-9][0-9]*)(?:-${PRERELEASE_IDENTIFIER}(?:\\.${PRERELEASE_IDENTIFIER})*)?(?:\\+[0-9A-Za-z-]+(?:\\.[0-9A-Za-z-]+)*)?$`,
);

export function validateVersion(version) {
  if (typeof version !== 'string' || Buffer.byteLength(version, 'utf8') > 64 || !SEMVER.test(version)) {
    throw new Error('--version 必须是严格 semver 版本号（例如 1.2.3 或 1.2.3-rc.1），不超过 64 字节。');
  }
  return version;
}

function buildSectionHeader(line) {
  const match = /^\s*\[\[?\s*([^\]]+?)\s*\]\]?\s*(?:#.*)?$/.exec(line);
  if (!match) return false;
  return match[1].split('.')[0].trim().replace(/^["']|["']$/g, '') === 'build';
}

// Drop the whole [build] section: the archive ships prebuilt build/index.js and
// must never require worker-build at deploy time.
export function stripBuildSection(text) {
  const lines = text.split(/\r?\n/);
  const kept = [];
  let skipping = false;
  for (const line of lines) {
    if (/^\s*\[/.test(line)) skipping = buildSectionHeader(line);
    if (!skipping) kept.push(line);
  }
  return kept.join('\n');
}

function importsOf(source) {
  const found = [];
  for (const match of source.matchAll(/\bfrom\s+['"]([^'"]+)['"]/g)) found.push(match[1]);
  for (const match of source.matchAll(/\bimport\s*\(\s*['"]([^'"]+)['"]\s*\)/g)) found.push(match[1]);
  for (const match of source.matchAll(/^\s*import\s+['"]([^'"]+)['"]/gm)) found.push(match[1]);
  return found;
}

// Walk the runtime import graph from the two CLI entry points so a new local
// module can never be left out of the archive.
export function runtimeModules(scripts = join(cloudRoot, 'scripts')) {
  const seen = new Set();
  const queue = ['deploy.mjs', 'doctor.mjs'];
  while (queue.length) {
    const name = queue.shift();
    if (seen.has(name)) continue;
    seen.add(name);
    const source = readFileSync(join(scripts, name), 'utf8');
    for (const spec of importsOf(source)) {
      if (!spec.startsWith('.')) continue;
      const target = resolve(scripts, spec);
      if (!target.startsWith(scripts + sep) || !target.endsWith('.mjs')) continue;
      const relativeName = relative(scripts, target).replaceAll('\\', '/');
      if (!existsSync(target)) throw new Error('运行期脚本缺少依赖：' + spec);
      queue.push(relativeName);
    }
  }
  return [...seen].sort();
}

function packageJson(version, cloud) {
  let source;
  try {
    source = JSON.parse(readFileSync(join(cloud, 'package.json'), 'utf8'));
  } catch {
    throw new Error('无法读取 cloud/package.json 中的 wrangler 版本。');
  }
  wranglerPin(source);
  return (
    JSON.stringify(
      {
        name: PACKAGE_NAME,
        private: true,
        type: 'module',
        version,
        scripts: {
          'deploy:setup': 'node scripts/deploy.mjs',
          doctor: 'node scripts/doctor.mjs',
        },
        wranglerVersion: WRANGLER_VERSION,
      },
      null,
      2,
    ) + '\n'
  );
}

function assertTree(top) {
  const forbidden = [];
  const links = [];
  const visit = (dir) => {
    for (const name of readdirSync(dir)) {
      const path = join(dir, name);
      const stat = lstatSync(path);
      if (stat.isSymbolicLink()) {
        links.push(path);
        continue;
      }
      if (name === 'node_modules' || name === 'target' || name === 'Cargo.toml' || name === 'Cargo.lock')
        forbidden.push(path);
      if (stat.isDirectory()) visit(path);
    }
  };
  visit(top);
  if (links.length) throw new Error('发行包不应包含符号链接：' + links.join('、'));
  if (forbidden.length) throw new Error('发行包不应包含：' + forbidden.join('、'));
}

export function buildCloudPackage({ version, out, cloud = cloudRoot, repo = repoRoot }) {
  validateVersion(version);
  if (
    !existsSync(join(cloud, 'build', 'index.js')) ||
    !existsSync(join(cloud, 'build', 'index_bg.wasm'))
  ) {
    throw new Error(
      '缺少 cloud/build/index.js 或 cloud/build/index_bg.wasm，请先构建 Worker（npm --prefix cloud run build）。',
    );
  }
  const name = PACKAGE_NAME + '-' + version;
  const staging = mkdtempSync(join(tmpdir(), 'kiana-cloud-package-'));
  try {
    const top = join(staging, name);
    mkdirSync(top, { recursive: true });
    writeFileSync(join(top, 'VERSION'), version + '\n');
    writeFileSync(join(top, 'package.json'), packageJson(version, cloud));
    writeFileSync(
      join(top, 'wrangler.toml'),
      stripBuildSection(readFileSync(join(cloud, 'wrangler.toml'), 'utf8')),
    );
    for (const dir of ['build', 'web', 'migrations']) {
      cpSync(join(cloud, dir), join(top, dir), { recursive: true });
    }
    for (const name of runtimeModules(join(cloud, 'scripts'))) {
      mkdirSync(dirname(join(top, 'scripts', name)), { recursive: true });
      cpSync(join(cloud, 'scripts', name), join(top, 'scripts', name));
    }
    cpSync(join(cloud, 'README.md'), join(top, 'README.md'));
    cpSync(join(repo, 'LICENSE'), join(top, 'LICENSE'));
    cpSync(join(repo, 'NOTICE'), join(top, 'NOTICE'));
    assertTree(top);
    const target = resolve(out);
    mkdirSync(dirname(target), { recursive: true });
    const result = spawnSync('tar', ['-czf', target, '-C', staging, name], { encoding: 'utf8' });
    if (result.error || result.status !== 0) {
      throw new Error('tar 创建发行包失败：' + (result.error?.message || result.stderr?.trim() || '未知错误'));
    }
    return target;
  } finally {
    rmSync(staging, { recursive: true, force: true });
  }
}

if (import.meta.main) {
  try {
    const { values } = parseArgs({
      options: {
        version: { type: 'string' },
        out: { type: 'string' },
        help: { type: 'boolean' },
      },
    });
    if (values.help || !values.version || !values.out) {
      console.log('node cloud/scripts/package.mjs --version <x.y.z> --out <kiana-cloud-x.y.z.tar.gz>');
      if (!values.help) process.exitCode = 1;
    } else {
      console.log(buildCloudPackage({ version: values.version, out: values.out }));
    }
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
