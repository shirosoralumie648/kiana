import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { existsSync, mkdtempSync, rmSync, writeFileSync, readFileSync, statSync } from 'node:fs';
import { test } from 'node:test';
import { setup } from '../scripts/deploy.mjs';
import { migrations, missingMigrations } from '../scripts/doctor.mjs';
import { account, command, publish, root, settings } from '../scripts/wrangler.mjs';

const uuid = '30000000-9999-8888-7777-111111111111';
const id = '1'.repeat(32);
const origin = 'https://kiana-account.example.workers.dev';
const vars = {
  KIANA_WORKERS_SUBDOMAIN: 'example',
  GITHUB_CLIENT_ID: 'client-dummy',
  GITHUB_CLIENT_SECRET: 'secret$-dummy',
};
function emptyAccount() {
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
    if (path === '/workers/scripts/kiana-account/settings')
      return bindings.size
        ? { bindings: [...bindings.values()].filter((v) => v.type !== 'secret_text') }
        : null;
    if (path === '/workers/scripts/kiana-account/secrets')
      return [...bindings.values()].filter((v) => v.type === 'secret_text');
    if (path === '/r2/buckets/kiana-backups') return bucket;
    if (path === '/r2/buckets/kiana-model-catalog') return catalog;
    assert.fail(path);
  };
  const wrangler = (args) => {
    assert.ok(!JSON.stringify(args).includes('dummy'));
    if (args[0] === 'deploy') {
      assert.deepEqual(args, ['deploy', '--dry-run']);
    } else if (args[0] === 'r2') {
      assert.deepEqual(args.slice(0, 3), ['r2', 'bucket', 'create']);
      if (args[3] === 'kiana-model-catalog') {
        assert.ok(!catalog);
        actions.push('catalog');
        catalog = { name: args[3] };
      } else {
        assert.equal(args[3], 'kiana-backups');
        assert.ok(!bucket);
        actions.push('bucket');
        bucket = { name: args[3] };
      }
    } else if (args[1] === 'list') return dbs;
    else if (args[1] === 'create') {
      assert.equal(dbs.length, 0);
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
  const opts = {
    cloud: { id, api, wrangler },
    env: { ...vars, PM_VAPID_SUBJECT: 'mailto:ops@example.org' },
    log: (line) => logs.push(line),
    prompt: () => assert.fail('unexpected prompt'),
    write(path, text) {
      assert.match(path, /\.wrangler-setup-kiana-account\.toml$/);
      assert.ok(text.includes(uuid) && text.includes('[[migrations]]') && text.includes(origin));
      assert.doesNotMatch(text, /dummy|GITHUB_CLIENT_SECRET|PM_VAPID_JWK/);
      config = text;
    },
    digest: () => 'a'.repeat(64),
    upload(run, path, values) {
      assert.equal(run, wrangler);
      assert.ok(config);
      actions.push('publish');
      changes.push(Object.keys(values).sort());
      if (values.PM_VAPID_JWK) assert.equal(JSON.parse(values.PM_VAPID_JWK).crv, 'P-256');
      for (const name of Object.keys(values)) bindings.set(name, { name, type: 'secret_text' });
      for (const [, name, value] of config.matchAll(/^([A-Z_]+) = ("[^"]+")$/gm)) {
        bindings.set(name, { name, type: 'plain_text', text: JSON.parse(value) });
      }
      bindings.set('DB', { name: 'DB', id: uuid });
      bindings.set('BACKUPS', { name: 'BACKUPS', bucket_name: bucket.name });
      assert.match(config, /binding = "CATALOG"\nbucket_name = "kiana-model-catalog"/);
      bindings.set('CATALOG', { name: 'CATALOG', bucket_name: catalog.name });
    },
    inspect: async (target) => {
      assert.equal(target.origin, origin);
      return true;
    },
  };
  return { opts, actions, logs, bindings, changes };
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
