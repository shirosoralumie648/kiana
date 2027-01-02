import assert from 'node:assert/strict';
import { test } from 'node:test';
import { doctor, migrations } from '../scripts/doctor.mjs';
import { workerCpuReport } from '../scripts/worker-cpu.mjs';
import { account } from '../scripts/wrangler.mjs';

const id = 'a'.repeat(32);
const name = 'custom-worker';
const token = 'fixture-analytics-only';
const now = Date.parse('2026-12-31T00:05:00Z');
const graphql = 'https://api.cloudflare.com/client/v4/graphql';
const row = (cpuTimeP99, requests = 41) => ({ sum: { requests }, quantiles: { cpuTimeP99 } });
const data = (rows) => ({ data: { viewer: { accounts: [{ workersInvocationsAdaptive: rows }] } } });
const report = (request, limitMs) => workerCpuReport({ request, id, token, name, limitMs, now });
const measure = (us, limitMs) => report(async () => Response.json(data([row(us)])), limitMs);

test('queries only the named Worker in the account over the last 15 minutes, without redirects', async () => {
  const calls = [];
  const line = await report(async (url, options) => {
    calls.push({ url, options });
    return Response.json(data([row(7999)]));
  }, 10);
  assert.equal(calls.length, 1);
  const [{ url, options }] = calls;
  assert.equal(url, graphql);
  assert.equal(options.method, 'POST');
  assert.equal(options.redirect, 'error');
  assert.ok(options.signal instanceof AbortSignal);
  assert.equal(options.headers.authorization, 'Bearer ' + token);
  const { query, variables } = JSON.parse(options.body);
  assert.match(query, /accounts\(filter: \{ accountTag: \$account/);
  assert.match(query, /scriptName: \$script, datetime_geq: \$start, datetime_leq: \$end/);
  assert.match(query, /cpuTimeP99/);
  assert.deepEqual(variables, {
    account: id,
    script: name,
    start: '2026-12-30T23:50:00.000Z',
    end: '2026-12-31T00:05:00.000Z',
  });
  assert.match(line, /41 次请求，P99 7\.999 ms，Worker 配置上限 10 ms/);
  assert.doesNotMatch(line, /⚠|fixture-analytics-only/);
});

test('formats fractional microseconds without showing an unreached threshold', async () => {
  assert.match(await measure(39999.9, 50), /^· .*P99 39\.9999 ms，/);
  assert.match(await measure(40000.1, 50), /^⚠ .*P99 40\.0001 ms，.*80%/);
  assert.match(await measure(1.005, 10), /^· .*P99 0\.001005 ms，/);
  assert.match(await measure(1e-7, 10), /^· .*P99 1e-10 ms，/);
});

test('uses the deployed limit and distinguishes 80% from the full limit', async () => {
  assert.match(await measure(7999.75, 10), /^· .*P99 7\.99975 ms/);
  assert.match(await measure(9999.75, 10), /⚠.*P99 9\.99975 ms.*80%/);
  assert.doesNotMatch(await measure(10000, 50), /⚠|免费版/);
  assert.match(await measure(40000, 50), /⚠.*P99 40\.000 ms.*上限 50 ms.*80%/);
  assert.match(await measure(50000, 50), /⚠.*已达到或超过/);
  assert.match(await measure(51000, 50), /⚠.*已达到或超过/);
  for (const limit of [undefined, null, 0, -1, '50', Number.NaN])
    assert.match(await measure(8000, limit), /⚠.*免费版参考值.*10 ms.*80%/);
});

test('an absent sample, a measured zero, rejected access and malformed data are distinct', async () => {
  for (const rows of [[], [row(null, 0)]])
    assert.match(await report(async () => Response.json(data(rows))), /未测.*没有可用的请求样本/);
  assert.match(await measure(0, 10), /P99 0\.000 ms/);
  for (const result of [
    null,
    {},
    data(null),
    { ...data([row(1)]), errors: {} },
    data([row(-1)]),
    data([row('8000')]),
    data([row(1, -1)]),
    data([row(1), row(2)]),
  ]) {
    assert.match(await report(async () => Response.json(result)), /未测.*无法读取/);
  }
  for (const response of [
    () => new Response(token, { status: 403 }),
    () => Response.json({ ...data([row(99999)]), errors: [{ message: 'permission denied ' + token }] }),
  ]) {
    const line = await report(response);
    assert.match(line, /未测.*Account Analytics/);
    assert.doesNotMatch(line, /P99|fixture-analytics-only/);
  }
  for (const request of [
    () => Response.json({ errors: [{ message: token }] }),
    () => new Response(token, { status: 429 }),
    () => new Response(token),
    () => {
      throw new Error(token);
    },
  ]) {
    const line = await report(request);
    assert.match(line, /未测.*无法读取/);
    assert.doesNotMatch(line, /fixture-analytics-only/);
  }
});

test('remote doctor reads settings once and analytics is advisory even when unavailable', async () => {
  for (const [denied, healthy] of [
    [true, true],
    [false, true],
    [false, false],
  ]) {
    const lines = [];
    const calls = [];
    const origin = 'https://' + name + '.example.workers.dev';
    const bindings = [
      { name: 'PUBLIC_ORIGIN', text: origin },
      { name: 'DB', id: 'a'.repeat(36) },
      { name: 'BACKUPS', bucket_name: name + '-backups' },
      { name: 'CATALOG', bucket_name: name + '-model-catalog' },
      {
        name: 'MODEL_CATALOG',
        text: JSON.stringify([
          {
            id: 'plan',
            name: 'Planner',
            api: 'openai-completions',
            endpoint: 'https://example.com/v1/chat/completions',
            contextWindow: 1000,
            maxTokens: 100,
            structuredOutput: true,
            secret: 'MODEL_KEY_PLAN',
            cost: { input: 0, output: 0 },
          },
        ]),
      },
    ];
    const services = new Map([
      ['/workers/subdomain', { subdomain: 'example' }],
      ['/workers/scripts/' + name + '/settings', { bindings, limits: { cpu_ms: 50 } }],
      [
        '/workers/scripts/' + name + '/secrets',
        ['GITHUB_CLIENT_ID', 'GITHUB_CLIENT_SECRET', 'MODEL_KEY_PLAN'].map((name) => ({ name })),
      ],
    ]);
    const cloud = account(
      { CLOUDFLARE_ACCOUNT_ID: id, CLOUDFLARE_API_TOKEN: token },
      assert.fail,
      async (url, opts) => {
        calls.push(url);
        if (url === graphql) {
          assert.equal(JSON.parse(opts.body).variables.script, name);
          return denied ? new Response(token, { status: 403 }) : Response.json(data([row(41000)]));
        }
        const path = url.slice(('https://api.cloudflare.com/client/v4/accounts/' + id).length);
        assert.ok(services.has(path));
        return Response.json({ success: true, result: services.get(path) });
      },
    );
    const run = (args) => {
      if (args[0] === 'd1')
        return [{ results: args.at(-1).includes('d1_migrations') ? migrations.map((name) => ({ name })) : [] }];
      assert.equal(args[0], 'r2');
    };
    const request = async (url) => {
      if (url === origin + '/api/health?details=1') return Response.json({ ok: healthy, push: 'off' });
      if (url === origin + '/api/admin/models/probe') return Response.json({ ok: true });
      assert.equal(url, origin + '/api/auth/github');
      const callback = encodeURIComponent(url + '/callback');
      return Response.redirect(
        'https://github.com/login/oauth/authorize?client_id=test&code_challenge_method=S256&redirect_uri=' +
          callback,
      );
    };
    const ok = await doctor(
      { name },
      {
        connect: () => ({ ...cloud, wrangler: run }),
        request,
        log: (line) => lines.push(line),
      },
    );
    assert.equal(ok, healthy, lines.join('\n'));
    assert.equal(calls.filter((url) => url.endsWith('/settings')).length, 1);
    assert.equal(calls.filter((url) => url === graphql).length, 1);
    assert.match(lines.join('\n'), denied ? /未测.*Account Analytics/ : /⚠.*P99 41\.000 ms.*50 ms/);
    assert.doesNotMatch(lines.join('\n'), /fixture-analytics-only/);
  }
});
