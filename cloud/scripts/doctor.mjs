// Deployment checks are operator-side. The public Worker never accepts an
// unauthenticated command to write objects or run database queries.
import { randomUUID } from 'node:crypto';
import { readdirSync } from 'node:fs';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { parseArgs } from 'node:util';
import {
  account,
  command,
  originFor,
  resourceNames,
  root,
  safe,
  settings,
  SetupError,
} from './wrangler.mjs';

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

function localOrigin(value) {
  const u = new URL(value);
  if (u.origin !== value || u.protocol !== 'http:' || !['127.0.0.1', '[::1]'].includes(u.hostname))
    throw new SetupError('--local 只接受 HTTP 回环地址，例如 http://127.0.0.1:8787。');
  return u.origin;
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

  if (bindings) {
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

export async function doctor(values) {
  if (values.local) {
    const flags = ['--local'];
    if (values['persist-to']) flags.push('--persist-to', values['persist-to']);
    return diagnose({
      run: command(),
      origin: localOrigin(values.local),
      local: true,
      flags,
      bucket: 'kiana-backups',
    });
  }
  const { name, bucket, catalog } = resourceNames(values.name);
  const { wrangler: run, api } = account();
  const origin = originFor(name, (await api('/workers/subdomain')).subdomain);
  const bindings = await settings(api, name);
  if (!bindings) throw new SetupError('未找到已部署的 Worker，请先运行 npm run deploy:setup。');
  if (bindings.get('PUBLIC_ORIGIN')?.text !== origin || bindings.get('BACKUPS')?.bucket_name !== bucket)
    throw new SetupError('PUBLIC_ORIGIN 或 BACKUPS 与部署目标不符，请核对 Worker 名称。');
  if (bindings.get('CATALOG')?.bucket_name !== catalog || catalog === bucket)
    throw new SetupError('模型目录需要独立的 CATALOG 绑定，请重新运行 npm run deploy:setup。');
  // Query the live binding, even on a new workstation without the local
  // setup file or where its placeholder database is still present.
  const database = bindings.get('DB')?.id;
  if (!/^[a-f0-9-]{36}$/i.test(database ?? '')) throw new SetupError('缺少有效的 D1 DB 绑定。');
  return diagnose({ run, origin, flags: ['--remote'], bucket, bindings, database });
}

if (import.meta.main) {
  try {
    const { values } = parseArgs({
      options: {
        name: { type: 'string' },
        local: { type: 'string' },
        'persist-to': { type: 'string' },
        help: { type: 'boolean' },
      },
    });
    if (values.help)
      console.log(
        'npm run doctor -- [--name <Worker>] [--local http://127.0.0.1:8787 [--persist-to <目录>]]',
      );
    else if (!(await doctor(values))) process.exitCode = 1;
  } catch (error) {
    console.error(safe(error));
    process.exitCode = 1;
  }
}
