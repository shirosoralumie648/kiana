// Deployment checks are operator-side. The public Worker never accepts an
// unauthenticated command to write objects or run database queries.
import { randomUUID } from 'node:crypto';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { parseArgs } from 'node:util';
import { requireNode } from './node.mjs';
import {
  account,
  command,
  deploymentSettings,
  originFor,
  resourceNames,
  root,
  safe,
  SetupError,
} from './wrangler.mjs';
import { canPlan, catalogProblems } from './model-catalog.mjs';

requireNode();

export const migrations = readdirSync(join(root, 'migrations'))
  .filter((n) => /^\d+_.+\.sql$/.test(n))
  .sort();

export function missingMigrations(run, flags, database = 'DB') {
  const rows = run([
    'd1',
    'execute',
    database,
    ...flags,
    '--json',
    '--command',
    'SELECT name FROM d1_migrations ORDER BY name',
  ]);
  if (!Array.isArray(rows?.[0]?.results)) throw new SetupError('无法读取 d1_migrations。');
  const applied = new Set(rows[0].results.map((row) => row.name));
  return migrations.filter((name) => !applied.has(name));
}

// The latest admin_revisions snapshot, or null before any admin edit.
export function readAdminConfig(run, flags, database = 'DB') {
  const rows = run([
    'd1',
    'execute',
    database,
    ...flags,
    '--json',
    '--command',
    'SELECT value FROM admin_revisions ORDER BY revision DESC LIMIT 1',
  ]);
  if (!Array.isArray(rows?.[0]?.results)) throw new SetupError('无法读取 admin_revisions。');
  if (!rows[0].results.length) return null;
  return JSON.parse(rows[0].results[0].value);
}

// Local `wrangler dev` loads `.dev.vars` into vars and secret names. The file
// never holds the Cloudflare side bindings, so read it only for local checks.
export function devVarsBindings(path) {
  let text;
  try {
    text = readFileSync(path, 'utf8');
  } catch {
    return null;
  }
  const bindings = new Map();
  for (const line of text.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith('#')) continue;
    const at = trimmed.indexOf('=');
    if (at <= 0) continue;
    const name = trimmed.slice(0, at).trim();
    let value = trimmed.slice(at + 1).trim();
    if (value.length >= 2 && value[0] === value.at(-1) && (value[0] === '"' || value[0] === "'"))
      value = value.slice(1, -1);
    bindings.set(name, { name, text: value });
  }
  return bindings;
}

// Same order as the Worker's active_models: config.models picks and orders ids.
function whitelisted(models, ids) {
  if (!Array.isArray(ids)) return models;
  const rest = [...models];
  const result = [];
  for (const id of ids) {
    const index = rest.findIndex((model) => model.id === id);
    if (index >= 0) result.push(rest.splice(index, 1)[0]);
  }
  return result;
}

function localOrigin(value) {
  const u = new URL(value);
  if (u.origin !== value || u.protocol !== 'http:' || !['127.0.0.1', '[::1]'].includes(u.hostname))
    throw new SetupError('--local 只接受 HTTP 回环地址，例如 http://127.0.0.1:8787。');
  return u.origin;
}

export async function checkPlanner({
  bindings,
  origin,
  local = false,
  request = fetch,
  token,
  log = console.log,
  config,
  allowPlannerUnset = false,
}) {
  if (!bindings) {
    log('✗ 无法读取 Worker 绑定，规划模型检查未完成。');
    return false;
  }
  const text = bindings.get('MODEL_CATALOG')?.text;
  const hosted = Array.isArray(config?.hostedModels) ? config.hostedModels : [];
  const hasCatalog = typeof text === 'string' && text !== '';
  if (!hasCatalog && !hosted.length) {
    if (allowPlannerUnset) {
      log('· 未配置规划模型：按规则派工，管家暂时不能拆任务、挑设备。');
      return true;
    }
    log(
      '✗ 规划模型地址/配置不对：Worker 绑定里没有 MODEL_CATALOG，管理员也没有配置托管模型。请运行 npm run deploy:setup 或在管理后台配置。',
    );
    return false;
  }
  let models = [];
  if (hasCatalog) {
    const problems = catalogProblems(text, { local });
    if (problems.length) {
      log('✗ 规划模型地址/配置不对：' + problems[0]);
      return false;
    }
    models = JSON.parse(text);
  }
  if (hosted.length) {
    const problems = catalogProblems(JSON.stringify([...models, ...hosted]), { local });
    if (problems.length) {
      log('✗ 规划模型地址/配置不对：' + problems[0]);
      return false;
    }
    models = [...models, ...hosted];
  }
  models = whitelisted(models, config?.models);
  if (!models.length) {
    log('✗ 规划模型配置不对：管理员白名单 config.models 里没有可用的模型。');
    return false;
  }
  const missing = [...new Set(models.map((model) => model.secret).filter((name) => !bindings.has(name)))];
  if (missing.length) {
    log(
      '✗ 规划模型密钥不对：Worker 缺少 Secret ' + missing.join('、') + '，请运行 npx wrangler secret put ' + missing[0] + '。',
    );
    return false;
  }
  const planners = models.filter(canPlan);
  if (!planners.length) {
    log('✗ 规划模型协议/能力不对：没有可规划的模型（Messages / Responses / Gemini 需要 structuredOutput: true）。');
    return false;
  }
  const wanted = bindings.get('PM_DEFAULT_MODEL')?.text || '';
  const model = wanted ? planners.find((entry) => entry.id === wanted) : planners[0];
  if (!model) {
    log('✗ 规划模型配置不对：PM_DEFAULT_MODEL 指向的模型不存在或不能规划：' + wanted);
    return false;
  }
  if (!token) {
    log('· 跳过上游连通性探测（未设置 DOCTOR_TOKEN），只做静态校验。');
    return true;
  }
  let response;
  try {
    response = await request(origin + '/api/admin/models/probe', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Kiana-Doctor-Token': token },
      body: JSON.stringify({ model: model.id }),
      redirect: 'manual',
      signal: AbortSignal.timeout(20000),
    });
  } catch {
    log('✗ 规划模型上游连通性探测请求失败：' + model.id);
    return false;
  }
  let data;
  try {
    data = await response.json();
  } catch {
    data = null;
  }
  if (typeof data !== 'object' || data === null || Array.isArray(data)) {
    const status = response.status;
    const kind =
      status === 401 || status === 403
        ? '鉴权失败（DOCTOR_TOKEN 未获管理员权限）'
        : status === 404
          ? '鉴权失败（DOCTOR_TOKEN 不被接受或路径不存在）'
          : '响应不是 JSON';
    log('✗ 规划模型探测失败：' + kind + '（' + model.id + '，HTTP ' + status + '）');
    return false;
  }
  if (response.ok && data.ok === true) {
    log('✓ 规划模型上游连通性探测通过：' + model.id);
    return true;
  }
  const code = [data.reason, data.error].find((value) => typeof value === 'string' && /^[a-z_]+$/.test(value));
  const reason = code ?? '';
  const kind = {
    secret_rejected: '密钥不对（上游返回 401/403）',
    secret_missing: '密钥不对（Worker 缺少该模型的 Secret）',
    not_planning: '协议/模型能力不对（该模型不能规划）',
    protocol_rejected: '协议/模型能力不对（上游拒绝请求格式）',
    protocol_response: '协议/模型能力不对（响应结构不符）',
    pm_model_not_available: '配置不对（模型不在当前可用列表）',
    models_not_configured: '配置不对（MODEL_CATALOG 无法解析）',
    timeout: '地址不对或连不通（探测超时）',
    connection: '地址不对或连不通',
    rate_limited: '上游限流',
    upstream_server: '上游服务错误',
    upstream_response: '上游返回异常状态',
    login_required: '鉴权失败（DOCTOR_TOKEN 未获管理员权限）',
    admin_recent_login_required: '鉴权失败（管理员需要最近重新登录）',
    not_found: '鉴权失败（DOCTOR_TOKEN 不被接受或路径不存在）',
  }[reason];
  log('✗ 规划模型探测失败：' + (kind ?? '未知原因') + '（' + model.id + (reason ? '，' + reason : '') + '）');
  return false;
}

export async function diagnose({
  run,
  origin,
  flags,
  bucket,
  bindings,
  local = false,
  request = fetch,
  log = console.log,
  waitForDns = false,
  database = 'DB',
  token,
  allowPlannerUnset = false,
}) {
  let ok = true;
  const pass = (message) => log('✓ ' + message);
  function fail(message) {
    ok = false;
    log('✗ ' + message);
  }
  const get = (path) =>
    request(origin + path, { redirect: 'manual', signal: AbortSignal.timeout(12000) });
  try {
    let response;
    for (let attempt = 0; ; attempt++) {
      try {
        response = await get('/api/health?details=1');
      } catch {
        response = undefined;
      }
      if (response?.ok || !waitForDns || attempt >= 4) break;
      await delay(1000 * 2 ** attempt);
    }
    if (!response) throw new SetupError('服务未响应。');
    const body = await response.json();
    if (response.ok && body.ok) pass('服务健康检查通过');
    else fail('健康检查失败，请核对 PUBLIC_ORIGIN 及 Worker 路由。');
    if (body.push === 'off') pass('未启用推送，可继续使用网页同步');
    else if (body.push === 'configured') pass('VAPID 密钥和联系地址格式正确');
    else fail('推送配置异常，请检查 PM_VAPID_SUBJECT、PM_VAPID_JWK 和 Worker 版本。');
  } catch {
    fail('无法访问 /api/health，请检查服务地址或 DNS。');
  }

  try {
    const missing = missingMigrations(run, flags, database);
    if (missing.length)
      fail('D1 缺少迁移 ' + missing.join('、') + '。请重新运行部署或执行 d1 migrations apply。');
    else pass('D1 已应用全部迁移，最新为 ' + migrations.at(-1));
  } catch {
    fail('D1 迁移记录不可读，请检查 DB 绑定和权限，并执行 d1 migrations apply。');
  }

  if (bindings && !local) {
    for (const key of ['GITHUB_CLIENT_ID', 'GITHUB_CLIENT_SECRET']) {
      if (!bindings.has(key)) fail('OAuth 缺少 ' + key + '。请重新运行 npm run deploy:setup。');
    }
  }
  try {
    const res = await get('/api/auth/github');
    if (res.status === 503) {
      fail('OAuth 未就绪，请检查 GITHUB_CLIENT_ID、GITHUB_CLIENT_SECRET 及 D1 迁移。');
    } else {
      // Inspect the redirect only. Never print or follow its temporary OAuth state.
      const url = new URL(res.headers.get('location'));
      const issuer =
        url.origin === 'https://github.com' ||
        (local && url.protocol === 'http:' && url.hostname === '127.0.0.1');
      const callback = origin + '/api/auth/github/callback';
      if (
        ![302, 303, 307].includes(res.status) ||
        !issuer ||
        url.pathname !== '/login/oauth/authorize' ||
        !url.searchParams.get('client_id') ||
        url.searchParams.get('redirect_uri') !== callback ||
        url.searchParams.get('code_challenge_method') !== 'S256'
      )
        fail('OAuth 跳转或回调地址异常，期望 ' + callback);
      else pass('Worker 发出的 GitHub OAuth 回调为 ' + callback);
    }
  } catch {
    fail('无法验证 OAuth 回调，请检查 GitHub OAuth App 和 D1。');
  }

  let adminConfig = null;
  let adminConfigReadable = true;
  try {
    adminConfig = readAdminConfig(run, flags, database);
  } catch {
    adminConfigReadable = false;
    fail('无法读取管理员配置 admin_revisions，规划模型检查未完成。');
  }
  if (
    adminConfigReadable &&
    !(await checkPlanner({
      bindings,
      origin,
      local,
      request,
      token,
      log,
      config: adminConfig,
      allowPlannerUnset,
    }))
  )
    ok = false;

  const key = bucket + '/doctor/' + randomUUID();
  try {
    run(['r2', 'object', 'put', key, ...flags, '--pipe'], 'Kiana deployment probe');
    try {
      run(['r2', 'object', 'delete', key, ...flags]);
      pass('R2 测试对象已写入并删除');
    } catch {
      fail('R2 写入成功，清理失败，请删除测试对象 ' + key);
    }
  } catch {
    fail('R2 写入失败，请检查 BACKUPS 绑定和 R2 权限。');
  }
  return ok;
}

export async function doctor(values, { connect = account, request = fetch, log = console.log } = {}) {
  if (values.local) {
    const flags = ['--local'];
    if (values['persist-to']) flags.push('--persist-to', values['persist-to']);
    const file = values['dev-vars'] ?? join(root, '.dev.vars');
    const bindings = devVarsBindings(file);
    if (!bindings)
      throw new SetupError('无法读取本地绑定文件 ' + file + '。请检查 --dev-vars，或先运行 npm run deploy:setup。');
    log('· 本地模式不读取 Cloudflare 的 Worker CPU 指标。');
    return diagnose({
      request,
      log,
      run: command(),
      origin: localOrigin(values.local),
      local: true,
      flags,
      bucket: 'kiana-backups',
      bindings,
      token: process.env.DOCTOR_TOKEN,
    });
  }
  const { name, bucket, catalog } = resourceNames(values.name);
  const { wrangler: run, api, workerCpu } = connect();
  const origin = originFor(name, (await api('/workers/subdomain')).subdomain);
  const current = await deploymentSettings(api, name);
  if (!current) throw new SetupError('未找到已部署的 Worker，请先运行 npm run deploy:setup。');
  const { bindings, cpuMs } = current;
  if (bindings.get('PUBLIC_ORIGIN')?.text !== origin || bindings.get('BACKUPS')?.bucket_name !== bucket)
    throw new SetupError('PUBLIC_ORIGIN 或 BACKUPS 与部署目标不符，请核对 Worker 名称。');
  if (bindings.get('CATALOG')?.bucket_name !== catalog || catalog === bucket)
    throw new SetupError('模型目录需要独立的 CATALOG 绑定，请重新运行 npm run deploy:setup。');
  // Query the live binding, even on a new workstation without the local
  // setup file or where its placeholder database is still present.
  const database = bindings.get('DB')?.id;
  if (!/^[a-f0-9-]{36}$/i.test(database ?? '')) throw new SetupError('缺少有效的 D1 DB 绑定。');
  const cpu = workerCpu(name, cpuMs);
  const ok = await diagnose({
    request,
    log,
    run,
    origin,
    flags: ['--remote'],
    bucket,
    bindings,
    database,
    token: process.env.DOCTOR_TOKEN,
  });
  log(await cpu);
  return ok;
}

if (import.meta.main) {
  try {
    const { values } = parseArgs({
      options: {
        name: { type: 'string' },
        local: { type: 'string' },
        'persist-to': { type: 'string' },
        'dev-vars': { type: 'string' },
        help: { type: 'boolean' },
      },
    });
    if (values.help)
      console.log(
        'npm run doctor -- [--name <Worker>] [--local http://127.0.0.1:8787 [--persist-to <目录>] [--dev-vars <文件>]]',
      );
    else if (!(await doctor(values))) process.exitCode = 1;
  } catch (error) {
    console.error(safe(error));
    process.exitCode = 1;
  }
}
