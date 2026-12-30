// Provision the account stack only when explicitly invoked by an operator.
import { createHash, randomUUID } from 'node:crypto';
import { readFileSync, readdirSync, statSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { createInterface } from 'node:readline/promises';
import { Writable } from 'node:stream';
import { parseArgs } from 'node:util';
import { vapidKey } from './vapid.mjs';
import { diagnose, missingMigrations } from './doctor.mjs';
import { MODEL_APIS, checkModel, readCatalog, secretNameFor, upsertModel } from './model-catalog.mjs';
import { requireNode } from './node.mjs';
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

requireNode();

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

function workspaceVersion(directory = root) {
  let source;
  try {
    source = readFileSync(join(directory, '..', 'Cargo.toml'), 'utf8');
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

const LATEST_RULE =
  '必须是至少三段点分的版本号（例如 1.2.3），不超过 64 字节，以 ASCII 数字开头，只含 ASCII 字母数字和 .-+。';

function validLatest(version) {
  return (
    typeof version === 'string' &&
    Buffer.byteLength(version, 'utf8') <= 64 &&
    version.split('.').length >= 3 &&
    /^[0-9]/.test(version) &&
    !/[^0-9A-Za-z.+-]/.test(version)
  );
}

// Keep the same rules as cloud/src/service/capabilities.rs release().
// A packaged archive carries VERSION next to the scripts; a checkout falls
// back to the workspace Cargo.toml.
export function latestVersion(env = process.env, directory = root) {
  const override = env.PUBLIC_LATEST_VERSION;
  if (override !== undefined && override !== '') {
    if (!validLatest(override)) throw new SetupError('PUBLIC_LATEST_VERSION ' + LATEST_RULE);
    return override;
  }
  let packaged;
  try {
    packaged = readFileSync(join(directory, 'VERSION'), 'utf8').trim();
  } catch (error) {
    if (error?.code !== 'ENOENT') throw new SetupError('无法读取发行包的 VERSION 文件。');
  }
  if (packaged !== undefined) {
    if (!validLatest(packaged)) throw new SetupError('发行包 VERSION ' + LATEST_RULE);
    return packaged;
  }
  const version = workspaceVersion(directory);
  if (!validLatest(version)) throw new SetupError('Cargo.toml [workspace.package] version ' + LATEST_RULE);
  return version;
}

function render({ name, database, bucket, catalog }, uuid, origin, subject, version, planner = {}) {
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
    (subject ? 'PM_VAPID_SUBJECT = ' + JSON.stringify(subject) + '\n' : '') +
    (planner.catalog != null ? 'MODEL_CATALOG = ' + JSON.stringify(planner.catalog) + '\n' : '') +
    (planner.defaultModel != null ? 'PM_DEFAULT_MODEL = ' + JSON.stringify(planner.defaultModel) + '\n' : '')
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

function wholeNumber(answer, fallback, label) {
  if (answer === undefined || answer === '') return fallback;
  const value = Number(answer);
  if (!Number.isInteger(value) || value <= 0) throw new SetupError(label + ' 必须是正整数。');
  return value;
}

async function chooseApi(prompt) {
  const lines = MODEL_APIS.map((entry, i) => i + 1 + ') ' + entry.label + ' — ' + entry.value).join('\n');
  const answer = (await prompt('选择协议：\n' + lines + '\n输入序号或协议名（默认 1）: ')).trim();
  if (answer === '') return MODEL_APIS[0].value;
  const byIndex = MODEL_APIS[Number(answer) - 1];
  if (byIndex) return byIndex.value;
  if (MODEL_APIS.some((entry) => entry.value === answer)) return answer;
  throw new SetupError('未知协议：' + answer);
}

// Optional planning-model step. Returns the MODEL_CATALOG text and default
// model variable to render, plus secret values to pass only via --secrets-file.
async function planningModel(bindings, options, env, prompt, log = () => {}) {
  const existing = getText(bindings, 'MODEL_CATALOG') || undefined;
  const existingDefault = getText(bindings, 'PM_DEFAULT_MODEL') || undefined;
  if (existing && readCatalog(existing) === null)
    throw new SetupError('现有 MODEL_CATALOG 无法通过校验，请先修正再运行 deploy:setup。');
  const keep = { catalog: existing, defaultModel: existingDefault, secrets: {} };
  const skip = () => {
    log(
      existing || existingDefault
        ? '保留现有规划模型配置。'
        : '未配置规划模型：管家按规则派工，配上规划模型后能拆任务、挑设备。',
    );
    return { ...keep, skipped: true };
  };
  const envApi = (env.KIANA_MODEL_API || '').trim();
  const envEndpoint = (env.KIANA_MODEL_ENDPOINT || '').trim();
  const envId = (env.KIANA_MODEL_ID || '').trim();
  const envKey = env.KIANA_MODEL_KEY || '';
  if ([envApi, envEndpoint, envId, envKey].some((v) => v !== '')) {
    if (!envApi || !envEndpoint || !envId || !envKey)
      throw new SetupError(
        '无人值守配置规划模型需要同时设置 KIANA_MODEL_API、KIANA_MODEL_ENDPOINT、KIANA_MODEL_ID、KIANA_MODEL_KEY。',
      );
    if (!envKey.trim() || /[\r\n]/.test(envKey)) throw new SetupError('缺少有效的 API 密钥。');
    const list = existing ? readCatalog(existing) : [];
    const same = list.find((entry) => entry.id === envId);
    const taken = new Set([...list.map((entry) => entry.secret), ...secretBindingNames(bindings)]);
    const model = {
      id: envId,
      name: (env.KIANA_MODEL_NAME || envId).trim(),
      api: envApi,
      contextWindow: wholeNumber(env.KIANA_MODEL_CONTEXT_WINDOW, 128000, 'KIANA_MODEL_CONTEXT_WINDOW'),
      maxTokens: wholeNumber(env.KIANA_MODEL_MAX_TOKENS, 8192, 'KIANA_MODEL_MAX_TOKENS'),
      structuredOutput: true,
      cost: { input: 0, output: 0 },
      endpoint: envEndpoint,
      secret: (env.KIANA_MODEL_SECRET || '').trim() || same?.secret || secretNameFor(envId, taken),
    };
    const issues = checkModel(model);
    if (issues.length) throw new SetupError('规划模型配置不合法：' + issues.map((i) => i.message).join('；'));
    let catalog;
    try {
      catalog = upsertModel(existing ?? '', model);
    } catch (error) {
      throw new SetupError('规划模型配置不合法：' + error.message);
    }
    const secrets = bindings?.has(model.secret) ? {} : { [model.secret]: envKey };
    return { catalog, defaultModel: envId, secrets };
  }
  if (options.yes) return skip();
  if (prompt === ask && !process.stdin.isTTY) return skip();
  if (!yes((await prompt('是否给管家配一个规划模型？[y/N] ')) ?? '')) return skip();
  const api = await chooseApi(prompt);
  const endpoint = (await prompt('模型地址（https）: ')).trim();
  const id = (await prompt('模型 ID: ')).trim();
  const name = (await prompt('显示名称（回车用模型 ID）: ')).trim() || id;
  const contextWindow = wholeNumber(await prompt('上下文窗口（回车 128000）: '), 128000, '上下文窗口');
  const maxTokens = wholeNumber(await prompt('最大输出 tokens（回车 8192）: '), 8192, '最大输出 tokens');
  const list = existing ? readCatalog(existing) : [];
  const taken = new Set([...list.map((entry) => entry.secret), ...secretBindingNames(bindings)]);
  const suggested = secretNameFor(id, taken);
  const secret = (await prompt('Worker Secret 名（回车 ' + suggested + '）: ')).trim() || suggested;
  const key = await prompt('API 密钥（输入已隐藏）: ', true);
  if (!key || !key.trim() || /[\r\n]/.test(key)) throw new SetupError('缺少有效的 API 密钥。');
  const model = {
    id,
    name,
    api,
    contextWindow,
    maxTokens,
    structuredOutput: true,
    cost: { input: 0, output: 0 },
    endpoint,
    secret,
  };
  const issues = checkModel(model);
  if (issues.length) throw new SetupError('规划模型配置不合法：' + issues.map((i) => i.message).join('；'));
  let catalog;
  try {
    catalog = upsertModel(existing ?? '', model);
  } catch (error) {
    throw new SetupError('规划模型配置不合法：' + error.message);
  }
  return { catalog, defaultModel: id, secrets: { [secret]: key } };
}

function secretBindingNames(bindings) {
  if (!bindings) return [];
  return [...bindings.values()].filter((v) => v?.type === 'secret_text').map((v) => v.name);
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
  const { secrets: credentialSecrets, subject } = await credentials(current, options, env, prompt);
  const planner = await planningModel(current, options, env, prompt, log);
  const secrets = { ...credentialSecrets, ...planner.secrets };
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
  const text = render(target, db, origin, subject, latest, planner);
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
  const fresh = (await settings(api, name)) ?? current;
  const ok = await inspect({
    run,
    origin,
    flags,
    bucket,
    log,
    waitForDns: !!deploy,
    bindings: fresh,
    database,
    token: env.DOCTOR_TOKEN,
    allowPlannerUnset: planner.skipped === true && !getText(current, 'MODEL_CATALOG'),
  });
  if (!ok)
    throw new SetupError(
      '部署自检未通过。新域名生效可能需要几分钟，稍后运行 npm run doctor -- --name ' + name + '。',
    );
  if (options['origin-file']) write(options['origin-file'], origin + '\n');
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
        'origin-file': { type: 'string' },
        help: { type: 'boolean' },
      },
    });
    if (values.help)
      console.log(
        'npm run deploy:setup -- [--name <Worker>] [--push] [--force] [--yes] [--origin-file <文件>]',
      );
    else await setup(values);
  } catch (error) {
    console.error(safe(error));
    process.exitCode = 1;
  }
}
