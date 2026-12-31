// Run only the pinned Wrangler: the checkout uses its local install, a
// Node-only release package has no node_modules and falls back to npx.
// Neither its raw responses nor subprocess errors are safe to print (they may
// contain keys or headers).
import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { workerCpuReport } from './worker-cpu.mjs';

export const root = fileURLToPath(new URL('..', import.meta.url));
export const template = readFileSync(join(root, 'wrangler.toml'), 'utf8');
export const WRANGLER_VERSION = '4.176.0';
const localWrangler = join(root, 'node_modules', 'wrangler', 'bin', 'wrangler.js');

export class SetupError extends Error {}
export function safe(error) {
  return error instanceof SetupError ? error.message : '操作失败，请检查网络、目录权限和 Wrangler 安装。';
}

export function childEnv(env = process.env) {
  const child = {
    ...env,
    WRANGLER_SEND_METRICS: 'false',
    CLOUDFLARE_LOAD_DEV_VARS_FROM_DOT_ENV: 'false',
  };
  for (const key of Object.keys(child))
    if (
      key.startsWith('MODEL_KEY_') ||
      ['GITHUB_CLIENT_SECRET', 'GITHUB_CLIENT_ID', 'PM_VAPID_JWK', 'KIANA_MODEL_KEY', 'DOCTOR_TOKEN'].includes(key)
    )
      delete child[key];
  return child;
}

export function wranglerPin(pkg = (() => {
  try {
    return JSON.parse(readFileSync(join(root, 'package.json'), 'utf8'));
  } catch {
    return {};
  }
})()) {
  const pin = pkg.wranglerVersion ?? pkg.devDependencies?.wrangler ?? WRANGLER_VERSION;
  if (pin !== WRANGLER_VERSION) {
    throw new SetupError('wrangler 版本必须固定为 ' + WRANGLER_VERSION + '。');
  }
  return pin;
}

export function wranglerInvocation({
  local = existsSync(localWrangler),
  platform = process.platform,
  pin = wranglerPin(),
} = {}) {
  if (local) return { file: process.execPath, args: [localWrangler], shell: false };
  return {
    file: platform === 'win32' ? 'npx.cmd' : 'npx',
    args: ['--yes', 'wrangler@' + pin],
    shell: platform === 'win32',
  };
}

export function isStandalone(directory = root) {
  return existsSync(join(directory, 'VERSION'));
}

export function deployHint(standalone, dryRun) {
  if (!dryRun) return '请检查 Worker 发布权限及 workers.dev 子域。';
  return standalone
    ? '请确认 kiana-cloud 发行包完整（build/index.js 和 build/index_bg.wasm 存在），否则重新下载发行包。'
    : '请运行 npm run build 检查 Rust 和 worker-build。';
}

export function command(env = process.env, directory = root) {
  const child = childEnv(env);
  const standalone = isStandalone(directory);
  return (args, input) => {
    if (
      standalone &&
      args[0] === 'deploy' &&
      (!existsSync(join(directory, 'build', 'index.js')) ||
        !existsSync(join(directory, 'build', 'index_bg.wasm')))
    ) {
      throw new SetupError(
        '发行包不完整：缺少 build/index.js 或 build/index_bg.wasm，请重新下载 kiana-cloud 发行包。',
      );
    }
    const invocation = wranglerInvocation();
    const result = spawnSync(invocation.file, [...invocation.args, ...args], {
      cwd: directory,
      env: child,
      input,
      encoding: 'utf8',
      maxBuffer: 8 * 1024 * 1024,
      stdio: ['pipe', 'pipe', 'pipe'],
      timeout: 30 * 60 * 1000,
      shell: invocation.shell,
    });
    const task = args[0] === 'deploy' ? 'deploy' : args.slice(0, 2).join(' ');
    if (result.status !== 0) {
      const code = result.stderr?.match(/\[code: (\d+)\]/)?.[1];
      const hint =
        {
          'auth token': '请运行 npx wrangler login 或设置 CLOUDFLARE_API_TOKEN。',
          'whoami --json':
            '请运行 npx wrangler login 或设置 CLOUDFLARE_ACCOUNT_ID 和 CLOUDFLARE_API_TOKEN。',
          'r2 bucket': '请确认账号已启用 R2，并有存储桶创建权限。',
          'd1 migrations': '请用同一配置运行 wrangler d1 migrations list DB --remote 排查未应用的迁移。',
          deploy: deployHint(standalone, args.includes('--dry-run')),
        }[task] ?? '请检查账号和资源权限。';
      throw new SetupError('wrangler ' + task + ' 失败' + (code ? '（' + code + '）' : '') + '。' + hint);
    }
    if (!args.includes('--json')) return;
    try {
      return JSON.parse(result.stdout);
    } catch {
      throw new SetupError('wrangler ' + task + ' 没有返回有效 JSON。');
    }
  };
}

// An API token is only used against the fixed Cloudflare API origin. A
// permission or transport failure must never be mistaken for a missing resource.
export function account(env = process.env, run = command(env), request = fetch) {
  let id = env.CLOUDFLARE_ACCOUNT_ID;
  if (!id) {
    const { accounts } = run(['whoami', '--json']);
    if (accounts?.length === 1) id = accounts[0].id;
  }
  if (!/^[a-f0-9]{32}$/i.test(id ?? '')) {
    throw new SetupError('请在 CLOUDFLARE_ACCOUNT_ID 指定要部署的 Cloudflare 账号 ID。');
  }
  const token = env.CLOUDFLARE_API_TOKEN || run(['auth', 'token', '--json']).token;
  if (!token) throw new SetupError('请使用 wrangler login 或 Cloudflare API Token 登录。');
  const wrangler = command({ ...env, CLOUDFLARE_ACCOUNT_ID: id });
  async function api(path, { missing = [], data } = {}) {
    const result = await request('https://api.cloudflare.com/client/v4/accounts/' + id + path, {
      method: data ? 'PUT' : 'GET',
      redirect: 'error',
      signal: AbortSignal.timeout(30000),
      headers: { authorization: 'Bearer ' + token, 'content-type': 'application/json' },
      body: data ? JSON.stringify(data) : undefined,
    });
    const json = await result.json();
    if (result.ok && json.success && json.result != null) return json.result;
    const code = json.errors?.[0]?.code;
    if (result.status === 404 && missing.includes(code)) return null;
    throw new SetupError(
      'Cloudflare ' +
        path +
        ' 失败，状态 ' +
        result.status +
        (Number.isInteger(code) ? '，错误码 ' + code : '') +
        '。请核对账号和权限。',
    );
  }
  const workerCpu = (name, limitMs) => workerCpuReport({ request, id, token, name, limitMs });
  return { id, wrangler, api, workerCpu };
}

export function resourceNames(name = 'kiana-account') {
  if (!/^[a-z][a-z0-9-]{1,46}[a-z0-9]$/.test(name)) {
    throw new SetupError(
      'Worker 名称应为 3 至 48 位小写字母、数字或短横线，以字母开头，以字母或数字结尾。',
    );
  }
  return {
    name,
    database: name,
    bucket: name === 'kiana-account' ? 'kiana-backups' : name + '-backups',
    catalog: name === 'kiana-account' ? 'kiana-model-catalog' : name + '-model-catalog',
    config: join(root, '.wrangler-setup-' + name + '.toml'),
  };
}

export function originFor(name, subdomain) {
  if (!/^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(subdomain ?? '')) {
    throw new SetupError('请填写一个有效的 workers.dev 子域名标签。');
  }
  return 'https://' + name + '.' + subdomain + '.workers.dev';
}

export async function settings(api, name) {
  return (await deploymentSettings(api, name))?.bindings ?? null;
}

export async function deploymentSettings(api, name) {
  const current = await api('/workers/scripts/' + name + '/settings', { missing: [10007, 10090] });
  if (!current) return null;
  if (!Array.isArray(current.bindings)) throw new SetupError('读取 Worker 绑定失败，已停止。');
  // Do not infer absence from a redacted settings response. Explicitly
  // query the names before deciding whether a new VAPID key is needed.
  const secrets = await api('/workers/scripts/' + name + '/secrets');
  if (!Array.isArray(secrets)) throw new SetupError('无法核对 Worker 密钥名称，已停止。');
  return {
    bindings: new Map([...current.bindings, ...secrets].map((v) => [v.name, v])),
    cpuMs: current.limits?.cpu_ms,
  };
}

// Wrangler supports an additive JSON secrets file on the initial publish.
// Keep it outside the repository and remove it even after a failed deploy.
export function publish(run, config, values) {
  const args = ['deploy', '--config', config, '--keep-vars'];
  if (!Object.keys(values).length) return run(args);
  const dir = mkdtempSync(join(tmpdir(), 'kiana-secrets-'));
  try {
    const file = join(dir, 'secrets.json');
    writeFileSync(file, JSON.stringify(values), { flag: 'wx', mode: 0o600 });
    return run([...args, '--secrets-file', file]);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
