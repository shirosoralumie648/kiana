// Provision the account stack only when explicitly invoked by an operator.
import { createHash, randomUUID } from 'node:crypto';
import { readFileSync, readdirSync, statSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { createInterface } from 'node:readline/promises';
import { Writable } from 'node:stream';
import { parseArgs } from 'node:util';
import { vapidKey } from './vapid.mjs';
import { diagnose, missingMigrations } from './doctor.mjs';
import {
  account,
  originFor,
  publish,
  resourceNames,
  root,
  safe,
  settings,
  SetupError,
  template,
} from './wrangler.mjs';

export async function ask(label, secret = false) {
  if (!process.stdin.isTTY)
    throw new SetupError('需要交互式终端。无人值守时请配置所需环境变量并显式传入 --yes。');
  const muted = new Writable({
    write(_chunk, _encoding, next) {
      next();
    },
  });
  const rl = createInterface({
    input: process.stdin,
    output: secret ? muted : process.stdout,
    terminal: true,
    historySize: 0,
  });
  const controller = new AbortController();
  rl.on('SIGINT', () => controller.abort());
  rl.on('close', () => controller.abort());
  try {
    if (secret) process.stdout.write(label);
    return (await rl.question(secret ? '' : label, { signal: controller.signal })).trim();
  } catch {
    throw new SetupError('已取消部署。');
  } finally {
    rl.close();
    if (secret) process.stdout.write('\n');
  }
}

const yes = (answer) => /^(y|yes|是)$/i.test(answer);
const getText = (bindings, name) => bindings?.get(name)?.text;
const findDb = (run, name) => run(['d1', 'list', '--json']).find((db) => db.name === name)?.uuid;

function workspaceVersion() {
  let source;
  try {
    source = readFileSync(join(root, '..', 'Cargo.toml'), 'utf8');
  } catch {
    throw new SetupError('无法读取仓库根目录的 Cargo.toml 中的 [workspace.package] version。');
  }
  let inWorkspace = false;
  for (const line of source.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (/^\[[^\]]+\]$/.test(trimmed)) {
      inWorkspace = trimmed === '[workspace.package]';
      continue;
    }
    if (!inWorkspace) continue;
    const match = trimmed.match(/^version\s*=\s*"([^"]*)"\s*(?:#.*)?$/);
    if (match) return match[1];
  }
  throw new SetupError('无法从仓库根目录的 Cargo.toml 读取 [workspace.package] 的 version。');
}

// Keep the same rules as cloud/src/service/capabilities.rs release().
export function latestVersion(env = process.env) {
  const override = env.PUBLIC_LATEST_VERSION;
  const version = override === undefined || override === '' ? workspaceVersion() : override;
  if (
    typeof version !== 'string' ||
    Buffer.byteLength(version, 'utf8') > 64 ||
    version.split('.').length < 3 ||
    !/^[0-9]/.test(version) ||
    /[^0-9A-Za-z.+-]/.test(version)
  ) {
    throw new SetupError(
      'PUBLIC_LATEST_VERSION 必须是至少三段点分的版本号（例如 1.2.3），不超过 64 字节，以 ASCII 数字开头，只含 ASCII 字母数字和 .-+。',
    );
  }
  return version;
}

function render({ name, database, bucket, catalog }, uuid, origin, subject, version) {
  if (!/^[a-f\d]{8}-(?:[a-f\d]{4}-){3}[a-f\d]{12}$/i.test(uuid ?? '')) {
    throw new SetupError('D1 没有返回有效的数据库 ID。');
  }
  // Build once in a dry-run before creating any live resources. Publish the
  // exact artifact just checked. Keep all DO migrations from the template.
  const config = template
    .replace(/^name = "kiana-account"/m, 'name = ' + JSON.stringify(name))
    .replace(/^database_name = "kiana-account"/m, 'database_name = ' + JSON.stringify(database))
    .replace('00000000-0000-4000-8000-000000000001', uuid)
    .replace('bucket_name = "kiana-backups"', 'bucket_name = ' + JSON.stringify(bucket))
    .replace('bucket_name = "kiana-model-catalog"', 'bucket_name = ' + JSON.stringify(catalog))
    .replace(/\[build\][^\[]+/, '');
  return (
    config +
    '\n[vars]\nPUBLIC_ORIGIN = ' +
    JSON.stringify(origin) +
    '\nPUBLIC_LATEST_VERSION = ' +
    JSON.stringify(version) +
    '\n' +
    (subject ? 'PM_VAPID_SUBJECT = ' + JSON.stringify(subject) + '\n' : '')
  );
}

function fingerprint(config) {
  const hash = createHash('sha256').update(config);
  for (const dir of ['build', 'web', 'migrations']) {
    for (const name of readdirSync(join(root, dir), { recursive: true }).sort()) {
      const path = join(root, dir, name);
      if (!statSync(path).isFile()) continue;
      const bytes = readFileSync(path);
      hash.update(JSON.stringify([dir, name.replaceAll('\\', '/'), bytes.length])).update(bytes);
    }
  }
  return hash.digest('hex');
}

function save(path, contents) {
  const tmp = path + '.' + randomUUID() + '.tmp';
  try {
    writeFileSync(tmp, contents, { flag: 'wx', mode: 0o600 });
    renameSync(tmp, path);
  } finally {
    rmSync(tmp, { force: true });
  }
}

async function credentials(bindings, options, env, prompt) {
  const secrets = {};
  for (const key of ['GITHUB_CLIENT_ID', 'GITHUB_CLIENT_SECRET']) {
    if (bindings?.has(key)) continue;
    const value = env[key] || (!options.yes && (await prompt(key + '（输入已隐藏）: ', true)));
    if (!value || !value.trim() || /[\r\n]/.test(value))
      throw new SetupError('缺少有效的 ' + key + '，请在 GitHub OAuth App 中取得该值。');
    secrets[key] = value;
  }
  let subject = getText(bindings, 'PM_VAPID_SUBJECT');
  const hasKey = bindings?.has('PM_VAPID_JWK');
  const push =
    options.push ||
    subject ||
    hasKey ||
    env.PM_VAPID_SUBJECT ||
    (!options.yes && yes(await prompt('是否启用浏览器推送并补齐 VAPID 配置？[y/N] ')));
  if (push) {
    subject ||=
      env.PM_VAPID_SUBJECT || (!options.yes && (await prompt('VAPID 联系方式（mailto: 或 HTTPS）: ')));
    if (
      !subject ||
      subject.length > 320 ||
      !/^(mailto:[^\s@]+@[^\s@]+|https:\/\/\S+)$/i.test(subject) ||
      !URL.canParse(subject)
    ) {
      throw new SetupError('推送需要有效的 PM_VAPID_SUBJECT，例如 mailto:ops@example.org。');
    }
    if (!hasKey) {
      secrets.PM_VAPID_JWK = await vapidKey();
    }
  }
  return { secrets, subject };
}

// Tests replace only provider and filesystem boundaries. The same planning,
// identity checks, secret selection and migration decisions run in both modes.
export async function setup(
  options,
  {
    cloud = account(),
    env = process.env,
    prompt = ask,
    log = console.log,
    write = save,
    digest = fingerprint,
    upload = publish,
    inspect = diagnose,
  } = {},
) {
  const target = resourceNames(options.name);
  const { name, database, bucket, catalog, config } = target;
  const latest = latestVersion(env);
  const { api, wrangler: run, id } = cloud;
  const registered = await api('/workers/subdomain', { missing: [10007] });
  const subdomain =
    registered?.subdomain ||
    env.KIANA_WORKERS_SUBDOMAIN ||
    (!options.yes && (await prompt('首次使用 workers.dev，请填写账号子域名前缀: ')));
  if (!subdomain) throw new SetupError('首次部署需要设置 KIANA_WORKERS_SUBDOMAIN。');
  const origin = originFor(name, subdomain);
  const current = await settings(api, name);
  let db = findDb(run, database);
  const storage = await api('/r2/buckets/' + bucket, { missing: [10006] });
  const metadata = await api('/r2/buckets/' + catalog, { missing: [10006] });
  if (
    current &&
    (getText(current, 'PUBLIC_ORIGIN') !== origin ||
      !db ||
      current.get('DB')?.id !== db ||
      current.get('BACKUPS')?.bucket_name !== bucket ||
      (current.has('CATALOG') && current.get('CATALOG')?.bucket_name !== catalog))
  ) {
    throw new SetupError('同名 Worker 的服务地址或数据绑定不匹配，已停止。请用 --name 选择独立服务。');
  }
  log('Cloudflare 账号 ' + id + '  ·  ' + origin);
  log(
    (db ? '复用' : '创建') +
      ' D1 ' +
      database +
      '，' +
      (storage ? '复用' : '创建') +
      ' R2 ' +
      bucket +
      '。',
  );
  log((metadata ? '复用' : '创建') + '独立的模型目录 R2 ' + catalog + '。');
  log('GitHub OAuth App 回调地址请填 ' + origin + '/api/auth/github/callback');
  if (
    !options.yes &&
    !yes(await prompt('确认应用缺少的迁移并将服务发布到此地址？可能产生费用。[y/N] '))
  ) {
    throw new SetupError('已取消，未修改云端资源。');
  }
  const { secrets, subject } = await credentials(current, options, env, prompt);
  log('正在检查 Worker 构建…');
  run(['deploy', '--dry-run']);
  if (!registered) {
    const saved = await api('/workers/subdomain', { data: { subdomain } });
    if (saved.subdomain !== subdomain) throw new SetupError('账号子域名确认失败。');
  }
  if (!db) {
    run(['d1', 'create', database, '--no-update-config']);
    db = findDb(run, database);
  }
  if (!storage) run(['r2', 'bucket', 'create', bucket, '--no-update-config']);
  if (!metadata) run(['r2', 'bucket', 'create', catalog, '--no-update-config']);
  const text = render(target, db, origin, subject, latest);
  const revision = digest(text);
  write(config, text + 'KIANA_DEPLOY_REV = ' + JSON.stringify(revision) + '\n');
  const flags = ['--config', config, '--remote'];
  // Wrangler maintains d1_migrations and skips previously applied files.
  run(['d1', 'migrations', 'apply', 'DB', ...flags, '--force']);
  const missing = missingMigrations(run, flags);
  if (missing.length) throw new SetupError('部署前检查发现缺少 D1 迁移 ' + missing.join('、'));
  const deploy =
    options.force ||
    !current?.has('CATALOG') ||
    getText(current, 'KIANA_DEPLOY_REV') !== revision ||
    latest !== getText(current, 'PUBLIC_LATEST_VERSION') ||
    subject !== getText(current, 'PM_VAPID_SUBJECT') ||
    Object.keys(secrets).length > 0;
  if (deploy) {
    log('正在发布 Worker…');
    upload(run, config, secrets);
  } else log('代码、配置和密钥均已就绪，跳过重复发布。');
  log('Kiana 服务地址 ' + origin);
  log('export KIANA_API_BASE_URL=' + origin);
  log('kiana login --device-code');
  const ok = await inspect({ run, origin, flags, bucket, log, waitForDns: !!deploy });
  if (!ok)
    throw new SetupError(
      '部署自检未通过。新域名生效可能需要几分钟，稍后运行 npm run doctor -- --name ' + name + '。',
    );
  return origin;
}

if (import.meta.main) {
  try {
    const { values } = parseArgs({
      options: {
        name: { type: 'string' },
        yes: { type: 'boolean' },
        push: { type: 'boolean' },
        force: { type: 'boolean' },
        help: { type: 'boolean' },
      },
    });
    if (values.help) console.log('npm run deploy:setup -- [--name <Worker>] [--push] [--force] [--yes]');
    else await setup(values);
  } catch (error) {
    console.error(safe(error));
    process.exitCode = 1;
  }
}
