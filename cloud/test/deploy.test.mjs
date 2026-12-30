import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync, readFileSync, statSync } from 'node:fs';
import { test } from 'node:test';
import { latestVersion, setup } from '../scripts/deploy.mjs';
import { diagnose, migrations, missingMigrations } from '../scripts/doctor.mjs';
import { nodeVersionProblem } from '../scripts/node.mjs';
import {
  account,
  childEnv,
  command,
  deployHint,
  isStandalone,
  publish,
  root,
  settings,
  SetupError,
  wranglerInvocation,
  wranglerPin,
} from '../scripts/wrangler.mjs';

const uuid = '30000000-9999-8888-7777-111111111111';
const id = '1'.repeat(32);
const origin = 'https://kiana-account.example.workers.dev';
const vars = {
  KIANA_WORKERS_SUBDOMAIN: 'example',
  GITHUB_CLIENT_ID: 'client-dummy',
  GITHUB_CLIENT_SECRET: 'secret$-dummy',
};
function emptyAccount(worker = 'kiana-account') {
  const workerOrigin = 'https://' + worker + '.example.workers.dev';
  const database = worker;
  const bucketName = worker === 'kiana-account' ? 'kiana-backups' : worker + '-backups';
  const catalogName = worker === 'kiana-account' ? 'kiana-model-catalog' : worker + '-model-catalog';
  const actions = [],
    logs = [],
    dbs = [],
    bindings = new Map();
  let subdomain,
    bucket,
    catalog,
    config,
    applied = [];
  const api = async (path, { data } = {}) => {
    if (path === '/workers/subdomain') {
      if (data) {
        assert.equal(subdomain, undefined);
        actions.push('register');
        subdomain = data;
      }
      return subdomain;
    }
    if (path === '/workers/scripts/' + worker + '/settings')
      return bindings.size
        ? { bindings: [...bindings.values()].filter((v) => v.type !== 'secret_text') }
        : null;
    if (path === '/workers/scripts/' + worker + '/secrets')
      return [...bindings.values()].filter((v) => v.type === 'secret_text');
    if (path === '/r2/buckets/' + bucketName) return bucket;
    if (path === '/r2/buckets/' + catalogName) return catalog;
    assert.fail(path);
  };
  const wrangler = (args) => {
    assert.ok(!JSON.stringify(args).includes('dummy'));
    if (args[0] === 'deploy') {
      assert.deepEqual(args, ['deploy', '--dry-run']);
    } else if (args[0] === 'r2') {
      assert.deepEqual(args.slice(0, 3), ['r2', 'bucket', 'create']);
      if (args[3] === catalogName) {
        assert.ok(!catalog);
        actions.push('catalog');
        catalog = { name: args[3] };
      } else {
        assert.equal(args[3], bucketName);
        assert.ok(!bucket);
        actions.push('bucket');
        bucket = { name: args[3] };
      }
    } else if (args[1] === 'list') return dbs;
    else if (args[1] === 'create') {
      assert.equal(dbs.length, 0);
      assert.equal(args[2], database);
      actions.push('database');
      dbs.push({ name: args[2], uuid });
    } else if (args[1] === 'migrations') {
      assert.ok(args.includes('--remote') && args.includes('--force'));
      for (const name of migrations)
        if (!applied.includes(name)) {
          actions.push(name);
          applied.push(name);
        }
    } else if (args[1] === 'execute') return [{ results: applied.map((name) => ({ name })) }];
    else assert.fail(args[0]);
  };
  const changes = [];
  const uploaded = [];
  const opts = {
    cloud: { id, api, wrangler },
    env: { ...vars, PM_VAPID_SUBJECT: 'mailto:ops@example.org' },
    log: (line) => logs.push(line),
    prompt: () => assert.fail('unexpected prompt'),
    write(path, text) {
      assert.ok(path.endsWith('.wrangler-setup-' + worker + '.toml'));
      assert.ok(
        text.includes(uuid) && text.includes('[[migrations]]') && text.includes(workerOrigin),
      );
      assert.doesNotMatch(text, /dummy|GITHUB_CLIENT_SECRET|PM_VAPID_JWK/);
      config = text;
    },
    digest: () => 'a'.repeat(64),
    upload(run, path, values) {
      assert.equal(run, wrangler);
      assert.ok(config);
      actions.push('publish');
      changes.push(Object.keys(values).sort());
      uploaded.push(values);
      if (values.PM_VAPID_JWK) assert.equal(JSON.parse(values.PM_VAPID_JWK).crv, 'P-256');
      for (const name of Object.keys(values)) bindings.set(name, { name, type: 'secret_text' });
      for (const [, name, value] of config.matchAll(/^([A-Z_]+) = ("(?:[^"\\]|\\.)*")$/gm)) {
        bindings.set(name, { name, type: 'plain_text', text: JSON.parse(value) });
      }
      bindings.set('DB', { name: 'DB', id: uuid });
      bindings.set('BACKUPS', { name: 'BACKUPS', bucket_name: bucket.name });
      assert.match(config, new RegExp('binding = "CATALOG"\\nbucket_name = "' + catalogName + '"'));
      bindings.set('CATALOG', { name: 'CATALOG', bucket_name: catalog.name });
    },
    inspect: async (target) => {
      assert.equal(target.origin, workerOrigin);
      return true;
    },
  };
  return { opts, actions, logs, bindings, changes, uploaded, origin: workerOrigin, config: () => config };
}

test('empty account, second setup and recovery only provision absent objects and secrets', async () => {
  const { opts, actions, logs, bindings, changes } = emptyAccount();
  assert.equal(await setup({ yes: true }, opts), origin);
  assert.deepEqual(actions, ['register', 'database', 'bucket', 'catalog', ...migrations, 'publish']);
  assert.deepEqual(changes[0], ['GITHUB_CLIENT_ID', 'GITHUB_CLIENT_SECRET', 'PM_VAPID_JWK']);
  actions.length = 0;
  await setup({ yes: true }, { ...opts, env: {} });
  assert.deepEqual(actions, []);
  bindings.delete('GITHUB_CLIENT_SECRET');
  await setup({ yes: true }, opts);
  assert.deepEqual(changes[1], ['GITHUB_CLIENT_SECRET']);
  assert.deepEqual(actions, ['publish']);
  assert.doesNotMatch(logs.join('\n'), /dummy|privateKey/);
  assert.ok(logs.some((s) => s.endsWith('/api/auth/github/callback')));
});

test('adds a missing catalog binding once and refuses to repurpose backups', async () => {
  const { opts, actions, bindings } = emptyAccount();
  await setup({ yes: true }, opts);
  actions.length = 0;
  bindings.delete('CATALOG');
  await setup({ yes: true }, opts);
  assert.deepEqual(actions, ['publish']);
  actions.length = 0;
  bindings.get('CATALOG').bucket_name = 'kiana-backups';
  await assert.rejects(setup({ yes: true }, opts), /绑定不匹配/);
  assert.deepEqual(actions, []);
});

test('cancellation, missing input and conflicting Worker ownership make no remote writes', async () => {
  const { opts, actions, bindings } = emptyAccount();
  await assert.rejects(setup({}, { ...opts, prompt: async () => 'no' }), /已取消/);
  await assert.rejects(
    setup({ yes: true }, { ...opts, env: { KIANA_WORKERS_SUBDOMAIN: 'example' } }),
    /GITHUB_CLIENT_ID/,
  );
  bindings.set('DB', { name: 'DB', id: uuid });
  await assert.rejects(setup({ yes: true }, opts), /不匹配/);
  assert.deepEqual(actions, []);
});

test('release version defaults to Cargo.toml and version changes republish', async () => {
  const { opts, actions, bindings } = emptyAccount();
  const expected = latestVersion({});
  await setup({ yes: true }, opts);
  assert.equal(bindings.get('PUBLIC_LATEST_VERSION')?.text, expected);
  actions.length = 0;
  await setup({ yes: true }, { ...opts, env: {} });
  assert.deepEqual(actions, []);
  bindings.set('PUBLIC_LATEST_VERSION', {
    name: 'PUBLIC_LATEST_VERSION',
    type: 'plain_text',
    text: '0.0.1',
  });
  await setup({ yes: true }, opts);
  assert.deepEqual(actions, ['publish']);
  assert.equal(bindings.get('PUBLIC_LATEST_VERSION')?.text, expected);
  actions.length = 0;
  bindings.delete('PUBLIC_LATEST_VERSION');
  await setup({ yes: true }, opts);
  assert.deepEqual(actions, ['publish']);
  assert.equal(bindings.get('PUBLIC_LATEST_VERSION')?.text, expected);
});

test('PUBLIC_LATEST_VERSION environment override is written and tracked', async () => {
  const { opts, actions, bindings } = emptyAccount();
  const env = { ...opts.env, PUBLIC_LATEST_VERSION: '2.1.0' };
  await setup({ yes: true }, { ...opts, env });
  assert.equal(bindings.get('PUBLIC_LATEST_VERSION')?.text, '2.1.0');
  actions.length = 0;
  await setup({ yes: true }, { ...opts, env });
  assert.deepEqual(actions, []);
  await setup({ yes: true }, { ...opts, env: { ...env, PUBLIC_LATEST_VERSION: '2.2.0-rc.1+build.4' } });
  assert.deepEqual(actions, ['publish']);
  assert.equal(bindings.get('PUBLIC_LATEST_VERSION')?.text, '2.2.0-rc.1+build.4');
  const empty = emptyAccount();
  await setup({ yes: true }, { ...empty.opts, env: { ...empty.opts.env, PUBLIC_LATEST_VERSION: '' } });
  assert.equal(empty.bindings.get('PUBLIC_LATEST_VERSION')?.text, latestVersion({}));
});

test('custom Worker name writes the release version and skips unchanged reruns', async () => {
  const { opts, actions, bindings, origin: customOrigin } = emptyAccount('my-kiana');
  assert.equal(await setup({ name: 'my-kiana', yes: true }, opts), customOrigin);
  assert.equal(bindings.get('PUBLIC_LATEST_VERSION')?.text, latestVersion({}));
  actions.length = 0;
  await setup({ name: 'my-kiana', yes: true }, opts);
  assert.deepEqual(actions, []);
});

test('invalid PUBLIC_LATEST_VERSION fails before any remote write', async () => {
  for (const bad of ['v1', '1.2', '1.2.3 with space', '1.2.3\n', '1.2.' + '0'.repeat(61)]) {
    const { opts, actions } = emptyAccount();
    await assert.rejects(
      setup({ yes: true }, { ...opts, env: { ...opts.env, PUBLIC_LATEST_VERSION: bad } }),
      (error) => error instanceof SetupError && /PUBLIC_LATEST_VERSION/.test(error.message),
    );
    assert.deepEqual(actions, []);
  }
});

test('latestVersion reads the packaged VERSION file before the workspace Cargo.toml', (t) => {
  const base = mkdtempSync(join(tmpdir(), 'kiana-version-'));
  t.after(() => rmSync(base, { recursive: true, force: true }));
  const dir = join(base, 'cloud');
  mkdirSync(dir);
  writeFileSync(join(base, 'Cargo.toml'), '[workspace.package]\nversion = "3.4.5"\n');
  assert.equal(latestVersion({}, dir), '3.4.5');
  writeFileSync(join(dir, 'VERSION'), '9.8.7\n');
  assert.equal(latestVersion({}, dir), '9.8.7');
  assert.equal(latestVersion({ PUBLIC_LATEST_VERSION: '1.2.3' }, dir), '1.2.3');
  writeFileSync(join(dir, 'VERSION'), 'not a version');
  assert.throws(() => latestVersion({}, dir), /VERSION/);
  writeFileSync(join(dir, 'VERSION'), '');
  assert.throws(() => latestVersion({}, dir), /VERSION/);
  rmSync(join(dir, 'VERSION'));
  writeFileSync(join(base, 'Cargo.toml'), '[workspace.package]\nversion = "not a version"\n');
  assert.throws(() => latestVersion({}, dir), /Cargo\.toml \[workspace\.package\] version/);
});

test('--origin-file is written only after inspect succeeds and reruns stay idempotent', async (t) => {
  const base = mkdtempSync(join(tmpdir(), 'kiana-origin-file-'));
  t.after(() => rmSync(base, { recursive: true, force: true }));
  const file = join(base, 'cloud-origin');
  const { opts, actions } = emptyAccount();
  const original = opts.write;
  opts.write = (path, text) => {
    if (path === file) writeFileSync(path, text, { mode: 0o600 });
    else original(path, text);
  };
  assert.equal(await setup({ yes: true, 'origin-file': file }, opts), origin);
  assert.equal(readFileSync(file, 'utf8'), origin + '\n');
  assert.equal(statSync(file).mode & 0o777, 0o600);
  actions.length = 0;
  await setup({ yes: true, 'origin-file': file }, opts);
  assert.deepEqual(actions, []);

  const failed = join(base, 'failed-origin');
  const again = emptyAccount();
  const keep = again.opts.write;
  again.opts.write = (path, text) => {
    if (path === failed) writeFileSync(path, text);
    else keep(path, text);
  };
  again.opts.inspect = async () => false;
  await assert.rejects(setup({ yes: true, 'origin-file': failed }, again.opts), /自检未通过/);
  assert.equal(existsSync(failed), false);
});

test('wrangler falls back to npx with the pinned version outside the checkout', () => {
  const linux = wranglerInvocation({ local: false, platform: 'linux', pin: '4.176.0' });
  assert.equal(linux.file, 'npx');
  assert.deepEqual(linux.args, ['--yes', 'wrangler@4.176.0']);
  assert.equal(linux.shell, false);
  const win = wranglerInvocation({ local: false, platform: 'win32', pin: '4.176.0' });
  assert.equal(win.file, 'npx.cmd');
  assert.equal(win.shell, true);
  const local = wranglerInvocation({ local: true, pin: '4.176.0' });
  assert.equal(local.file, process.execPath);
  assert.match(local.args[0], /node_modules[\\/]wrangler[\\/]bin[\\/]wrangler\.js$/);
  assert.equal(wranglerInvocation({ local: false, platform: 'linux' }).args[1], 'wrangler@4.176.0');
});

test('wranglerPin reads wranglerVersion first and rejects any other pin', () => {
  assert.equal(wranglerPin({ wranglerVersion: '4.176.0' }), '4.176.0');
  assert.equal(wranglerPin({ devDependencies: { wrangler: '4.176.0' } }), '4.176.0');
  assert.equal(
    wranglerPin({ wranglerVersion: '4.176.0', devDependencies: { wrangler: '9.9.9' } }),
    '4.176.0',
  );
  assert.throws(() => wranglerPin({ wranglerVersion: '9.9.9' }), /4\.176\.0/);
  assert.throws(() => wranglerPin({ devDependencies: { wrangler: '9.9.9' } }), /4\.176\.0/);
});

test('standalone package without build files reports a package error before wrangler runs', (t) => {
  const base = mkdtempSync(join(tmpdir(), 'kiana-standalone-'));
  t.after(() => rmSync(base, { recursive: true, force: true }));
  writeFileSync(join(base, 'VERSION'), '1.2.3\n');
  assert.equal(isStandalone(base), true);
  assert.equal(isStandalone(join(base, 'missing')), false);
  const run = command({}, base);
  assert.throws(() => run(['deploy', '--dry-run']), /发行包不完整.*build\/index\.js/);
  assert.throws(() => run(['deploy']), /发行包不完整.*build\/index\.js/);
  mkdirSync(join(base, 'build'));
  writeFileSync(join(base, 'build', 'index.js'), 'export default {};');
  assert.throws(() => run(['deploy', '--dry-run']), /index_bg\.wasm/);
  assert.throws(() => run(['deploy']), /index_bg\.wasm/);
});

test('deploy hints distinguish the checkout from the standalone package', () => {
  assert.match(deployHint(false, true), /npm run build/);
  assert.match(deployHint(false, true), /Rust/);
  assert.match(deployHint(true, true), /发行包/);
  assert.match(deployHint(false, false), /发布权限/);
});

test('old Node is rejected with a Node 24.2 message before the CLI does any work', () => {
  assert.equal(nodeVersionProblem('24.2.0', true), null);
  assert.equal(nodeVersionProblem('26.12.1', true), null);
  assert.match(nodeVersionProblem('20.18.0', true), /Node\.js 24\.2/);
  assert.match(nodeVersionProblem('24.1.9', true), /Node\.js 24\.2/);
  assert.match(nodeVersionProblem('24.2.0', false), /import\.meta\.main/);
  const moduleUrl = new URL('../scripts/node.mjs', import.meta.url).href;
  const script =
    "Object.defineProperty(process.versions, 'node', { value: '20.18.0' });" +
    'const { requireNode } = await import(' +
    JSON.stringify(moduleUrl) +
    ');' +
    'requireNode(); console.log("ran");';
  const result = spawnSync(process.execPath, ['--input-type=module', '-e', script], {
    encoding: 'utf8',
  });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Node\.js 24\.2/);
  assert.equal(result.stdout, '');
});

test('interactive OAuth prompts are hidden and optional push can stay off', async () => {
  const { opts, changes } = emptyAccount();
  const answers = ['example', 'yes', 'id-dummy', 'secret-dummy', 'no'];
  const fields = [];
  const prompt = async (label, hidden) => {
    if (hidden) fields.push(label.split('（')[0]);
    return answers.shift();
  };
  await setup({}, { ...opts, prompt, env: {} });
  assert.deepEqual(fields, ['GITHUB_CLIENT_ID', 'GITHUB_CLIENT_SECRET']);
  assert.deepEqual(changes, [['GITHUB_CLIENT_ID', 'GITHUB_CLIENT_SECRET']]);
});

test('JSON upload file is private, literal, never in args and removed after deploy failure', () => {
  let path;
  assert.throws(
    () =>
      publish(
        (args) => {
          path = args.at(-1);
          if (process.platform !== 'win32') assert.equal(statSync(path).mode & 0o777, 0o600);
          assert.equal(
            JSON.parse(readFileSync(path, 'utf8')).GITHUB_CLIENT_SECRET,
            vars.GITHUB_CLIENT_SECRET,
          );
          assert.ok(!args.join(' ').includes('dummy'));
          throw Error('interrupted');
        },
        'sample.toml',
        vars,
      ),
    /interrupted/,
  );
  assert.ok(!existsSync(path));
});

test('permission errors and unexpected redirects cannot cause creation or disclose credentials', async () => {
  const env = { CLOUDFLARE_ACCOUNT_ID: id, CLOUDFLARE_API_TOKEN: 'fake-token' };
  const seen = [];
  const mock = async (url, opts) => {
    seen.push(url);
    assert.equal(opts.redirect, 'error');
    assert.equal(opts.headers.authorization, 'Bearer fake-token');
    return Response.json(
      { success: false, errors: [{ code: 10007, message: 'secret-dummy' }] },
      { status: 403 },
    );
  };
  const client = account(env, () => assert.fail(), mock);
  await assert.rejects(
    settings(client.api, 'kiana-account'),
    (e) => e.message.includes('403') && !e.message.includes('dummy'),
  );
  assert.deepEqual(seen, [
    'https://api.cloudflare.com/client/v4/accounts/' + id + '/workers/scripts/kiana-account/settings',
  ]);
});

test(
  'generated config deploys in Wrangler dry-run and migrations are repeatable on local D1',
  { timeout: 150000 },
  async (t) => {
    const { opts } = emptyAccount();
    const dir = mkdtempSync(join(tmpdir(), 'kiana-deploy-check-'));
    const config = join(root, '.wrangler-test-' + randomUUID() + '.toml');
    t.after(() => {
      rmSync(config, { force: true });
      rmSync(dir, { recursive: true, force: true });
    });
    const env = { ...process.env };
    for (const key of Object.keys(env))
      if (key.startsWith('CLOUDFLARE_') || key.startsWith('CF_')) delete env[key];
    const local = command(env);
    const run = opts.cloud.wrangler;
    let count = 0;
    opts.cloud.wrangler = (args) => {
      if (args[0] === 'd1' && ['migrations', 'execute'].includes(args[1])) {
        const flags = args.map((v) => (v === '--remote' ? '--local' : v.endsWith('.toml') ? config : v));
        return local([...flags, '--persist-to', dir]);
      }
      return run(args);
    };
    opts.write = (_, text) => writeFileSync(config, text);
    opts.upload = (_run, _path, values) => {
      publish((args) => local([...args, '--dry-run']), config, values);
      count++;
    };
    await setup({ yes: true }, opts);
    assert.equal(count, 1);
    const flags = ['--config', config, '--local', '--persist-to', dir];
    local(['d1', 'migrations', 'apply', 'DB', ...flags, '--force']);
    assert.deepEqual(missingMigrations(local, flags), []);
  },
);

const plannerEnv = {
  KIANA_MODEL_API: 'openai-completions',
  KIANA_MODEL_ENDPOINT: 'https://api.example.com/v1/chat/completions',
  KIANA_MODEL_ID: 'planner-1',
  KIANA_MODEL_KEY: 'sk-test-secret-value',
};

// Run the real diagnose() with only the Worker and D1 boundaries faked.
function realInspect(origin) {
  const callback = origin + '/api/auth/github/callback';
  const location =
    'https://github.com/login/oauth/authorize?client_id=client-id&redirect_uri=' +
    encodeURIComponent(callback) +
    '&code_challenge_method=S256';
  const request = async (url) => {
    if (url.includes('/api/health'))
      return { ok: true, status: 200, json: async () => ({ ok: true, push: 'off' }) };
    if (url.includes('/api/auth/github'))
      return { status: 302, headers: { get: () => location } };
    throw new Error('unexpected request ' + url);
  };
  const wrap = (run) => (args) => {
    if (args[0] === 'r2' && args[1] === 'object') return;
    if (args[1] === 'execute' && args.join(' ').includes('admin_revisions')) return [{ results: [] }];
    return run(args);
  };
  return (target) => diagnose({ ...target, request, run: wrap(target.run) });
}

test('unattended planning model writes MODEL_CATALOG, PM_DEFAULT_MODEL and only the secret', async () => {
  const { opts, logs, bindings, changes, uploaded, config } = emptyAccount();
  await setup({ yes: true }, { ...opts, env: { ...opts.env, ...plannerEnv } });
  assert.equal(bindings.get('PM_DEFAULT_MODEL')?.text, 'planner-1');
  const list = JSON.parse(bindings.get('MODEL_CATALOG')?.text);
  assert.deepEqual(list, [
    {
      id: 'planner-1',
      name: 'planner-1',
      api: 'openai-completions',
      contextWindow: 128000,
      maxTokens: 8192,
      structuredOutput: true,
      cost: { input: 0, output: 0 },
      endpoint: 'https://api.example.com/v1/chat/completions',
      secret: 'MODEL_KEY_PLANNER_1',
    },
  ]);
  assert.ok(changes[0].includes('MODEL_KEY_PLANNER_1'));
  assert.equal(uploaded[0].MODEL_KEY_PLANNER_1, 'sk-test-secret-value');
  assert.ok(!config().includes('sk-test-secret-value'));
  assert.ok(!bindings.get('MODEL_CATALOG').text.includes('sk-test-secret-value'));
  assert.ok(!JSON.stringify(logs).includes('sk-test-secret-value'));
});

test('unattended planning model setup is idempotent across identical runs', async () => {
  const { opts, actions, changes, uploaded } = emptyAccount();
  const env = { ...opts.env, ...plannerEnv };
  await setup({ yes: true }, { ...opts, env });
  assert.ok(changes[0].includes('MODEL_KEY_PLANNER_1'));
  assert.ok(actions.includes('publish'));
  actions.length = 0;
  changes.length = 0;
  await setup({ yes: true }, { ...opts, env });
  assert.deepEqual(actions, []);
  assert.deepEqual(changes, []);
  assert.equal(uploaded.length, 1);
});

test('unattended planning model rejects a blank or newline KIANA_MODEL_KEY before remote writes', async () => {
  for (const key of ['   ', 'sk-test\nvalue', 'sk-test\rvalue']) {
    const { opts, actions } = emptyAccount();
    await assert.rejects(
      setup({ yes: true }, { ...opts, env: { ...opts.env, ...plannerEnv, KIANA_MODEL_KEY: key } }),
      (error) => error instanceof SetupError && /API 密钥/.test(error.message),
    );
    assert.deepEqual(actions, []);
  }
});

test('a changed planning model reuses an existing secret binding without uploading it again', async () => {
  const { opts, actions, bindings, changes } = emptyAccount();
  opts.digest = (text) => text;
  const env = { ...opts.env, ...plannerEnv };
  await setup({ yes: true }, { ...opts, env });
  assert.ok(bindings.has('MODEL_KEY_PLANNER_1'));
  actions.length = 0;
  changes.length = 0;
  await setup(
    { yes: true },
    {
      ...opts,
      env: { ...opts.env, ...plannerEnv, KIANA_MODEL_ID: 'planner-2', KIANA_MODEL_SECRET: 'MODEL_KEY_PLANNER_1' },
    },
  );
  assert.ok(actions.includes('publish'));
  assert.deepEqual(changes, [[]]);
  const list = JSON.parse(bindings.get('MODEL_CATALOG').text);
  assert.deepEqual(list.map((model) => model.id), ['planner-1', 'planner-2']);
  assert.equal(bindings.get('PM_DEFAULT_MODEL').text, 'planner-2');
  assert.equal(list[1].secret, 'MODEL_KEY_PLANNER_1');
});

test('deploy self-check receives refreshed bindings including MODEL_CATALOG', async () => {
  const { opts } = emptyAccount();
  let seen;
  opts.inspect = async (target) => {
    seen = target;
    return true;
  };
  await setup({ yes: true }, { ...opts, env: { ...opts.env, ...plannerEnv, DOCTOR_TOKEN: 'doctor-secret' } });
  assert.ok(seen.bindings instanceof Map);
  assert.equal(seen.bindings.get('PM_DEFAULT_MODEL')?.text, 'planner-1');
  assert.equal(JSON.parse(seen.bindings.get('MODEL_CATALOG').text)[0].id, 'planner-1');
  assert.equal(seen.database, 'kiana-account');
  assert.ok(seen.flags.includes('--remote'));
  assert.equal(seen.token, 'doctor-secret');
});

test('skipping the planning model keeps deployment working without MODEL_CATALOG', async () => {
  const { opts, actions, logs, bindings, changes } = emptyAccount();
  opts.inspect = realInspect(origin);
  await setup({ yes: true }, opts);
  assert.equal(bindings.get('MODEL_CATALOG'), undefined);
  assert.equal(bindings.get('PM_DEFAULT_MODEL'), undefined);
  assert.deepEqual(changes[0], ['GITHUB_CLIENT_ID', 'GITHUB_CLIENT_SECRET', 'PM_VAPID_JWK']);
  assert.ok(actions.includes('publish'));
  assert.ok(logs.some((line) => line.includes('未配置规划模型')));
  assert.ok(logs.some((line) => line.includes('服务健康检查通过')));
  assert.ok(!logs.some((line) => line.includes('部署自检未通过')));
});

test('an existing broken MODEL_CATALOG still fails the deploy self-check when skipping', async () => {
  const { opts, logs, bindings } = emptyAccount();
  opts.inspect = realInspect(origin);
  await setup({ yes: true }, opts);
  bindings.set('MODEL_CATALOG', {
    name: 'MODEL_CATALOG',
    type: 'plain_text',
    text: JSON.stringify([
      {
        id: 'planner-1',
        name: 'Planner',
        api: 'openai-completions',
        contextWindow: 1000,
        maxTokens: 100,
        structuredOutput: true,
        cost: { input: 0, output: 0 },
        endpoint: 'https://api.example.com/v1/chat/completions',
        secret: 'MODEL_KEY_PLANNER',
      },
    ]),
  });
  await assert.rejects(setup({ yes: true }, opts), /部署自检未通过/);
  assert.ok(logs.some((line) => line.includes('密钥不对') && line.includes('MODEL_KEY_PLANNER')));
});

test('interactive planning model flow asks for a hidden key and writes the catalog', async () => {
  const { opts, changes, bindings } = emptyAccount();
  const answers = [
    'example',
    'yes',
    'id-dummy',
    'secret-dummy',
    'no',
    'yes',
    '2',
    'https://api.anthropic.com/v1/messages',
    'claude-planner',
    'Claude Planner',
    '200000',
    '4096',
    '',
    'sk-ant-test',
  ];
  const fields = [];
  const prompt = async (label, hidden) => {
    if (hidden) fields.push(label.split('（')[0]);
    return answers.shift();
  };
  await setup({}, { ...opts, prompt, env: {} });
  assert.deepEqual(fields, ['GITHUB_CLIENT_ID', 'GITHUB_CLIENT_SECRET', 'API 密钥']);
  const model = JSON.parse(bindings.get('MODEL_CATALOG').text)[0];
  assert.equal(model.api, 'anthropic-messages');
  assert.equal(model.structuredOutput, true);
  assert.equal(model.contextWindow, 200000);
  assert.equal(model.maxTokens, 4096);
  assert.equal(model.secret, 'MODEL_KEY_CLAUDE_PLANNER');
  assert.equal(model.name, 'Claude Planner');
  assert.equal(bindings.get('PM_DEFAULT_MODEL').text, 'claude-planner');
  assert.deepEqual(changes[0], ['GITHUB_CLIENT_ID', 'GITHUB_CLIENT_SECRET', 'MODEL_KEY_CLAUDE_PLANNER']);
});

test('invalid planning model endpoint or secret name fails before any remote write', async () => {
  for (const [key, value] of [
    ['KIANA_MODEL_ENDPOINT', 'http://api.example.com/v1/chat/completions'],
    ['KIANA_MODEL_SECRET', 'lowercase-secret'],
  ]) {
    const { opts, actions } = emptyAccount();
    await assert.rejects(
      setup({ yes: true }, { ...opts, env: { ...opts.env, ...plannerEnv, [key]: value } }),
      (error) => error instanceof SetupError && /规划模型配置不合法/.test(error.message),
    );
    assert.deepEqual(actions, []);
  }
});

test('existing MODEL_CATALOG entries survive a planning model update', async () => {
  const { opts, actions, bindings } = emptyAccount();
  await setup({ yes: true }, opts);
  const prior = {
    id: 'env-model',
    name: 'Env model',
    api: 'openai-completions',
    contextWindow: 98304,
    maxTokens: 4096,
    structuredOutput: true,
    cost: { input: 1.2, output: 3.5 },
    endpoint: 'https://env.example.com/v1/chat/completions',
    secret: 'MODEL_KEY_ENV',
  };
  bindings.set('MODEL_CATALOG', { name: 'MODEL_CATALOG', type: 'plain_text', text: JSON.stringify([prior]) });
  bindings.set('PM_DEFAULT_MODEL', { name: 'PM_DEFAULT_MODEL', type: 'plain_text', text: 'env-model' });
  actions.length = 0;
  await setup({ yes: true }, { ...opts, env: { ...opts.env, ...plannerEnv } });
  const list = JSON.parse(bindings.get('MODEL_CATALOG').text);
  assert.deepEqual(list.map((model) => model.id), ['env-model', 'planner-1']);
  assert.deepEqual(list[0], prior);
  assert.equal(bindings.get('PM_DEFAULT_MODEL').text, 'planner-1');
  assert.ok(actions.includes('publish'));
});

test('wrangler child environment drops model keys and doctor token', () => {
  const child = childEnv({ MODEL_KEY_TEST: 'secret', KIANA_MODEL_KEY: 'secret', DOCTOR_TOKEN: 'secret', KEEP: 'yes' });
  assert.equal(child.MODEL_KEY_TEST, undefined);
  assert.equal(child.KIANA_MODEL_KEY, undefined);
  assert.equal(child.DOCTOR_TOKEN, undefined);
  assert.equal(child.KEEP, 'yes');
});
