import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import {
  checkPlanner,
  devVarsBindings,
  diagnose,
  doctor,
  migrations,
  readAdminConfig,
} from '../scripts/doctor.mjs';

const planner = {
  id: 'planner-1',
  name: 'Planner',
  api: 'openai-completions',
  contextWindow: 1000,
  maxTokens: 100,
  structuredOutput: true,
  cost: { input: 0, output: 0 },
  endpoint: 'https://api.example.com/v1/chat/completions',
  secret: 'MODEL_KEY_PLANNER',
};

function bindings({ catalog, secrets = [], defaultModel } = {}) {
  const map = new Map();
  if (catalog !== undefined)
    map.set('MODEL_CATALOG', {
      name: 'MODEL_CATALOG',
      text: typeof catalog === 'string' ? catalog : JSON.stringify(catalog),
    });
  if (defaultModel !== undefined)
    map.set('PM_DEFAULT_MODEL', { name: 'PM_DEFAULT_MODEL', text: defaultModel });
  for (const name of secrets) map.set(name, { name, type: 'secret_text' });
  return map;
}

function lines() {
  const out = [];
  return { out, log: (line) => out.push(line) };
}

test('planner check fails when no planning model is configured', async () => {
  const { out, log } = lines();
  const ok = await checkPlanner({ bindings: bindings(), origin: 'https://kiana.example', log });
  assert.equal(ok, false);
  assert.ok(out.some((line) => line.includes('地址/配置不对')));
});

test('planner check accepts an unset planning model only when allowPlannerUnset is true', async () => {
  const strict = lines();
  assert.equal(
    await checkPlanner({ bindings: bindings(), origin: 'https://kiana.example', log: strict.log }),
    false,
  );
  assert.ok(strict.out.some((line) => line.includes('地址/配置不对')));

  const allowed = lines();
  const ok = await checkPlanner({
    bindings: bindings(),
    origin: 'https://kiana.example',
    log: allowed.log,
    allowPlannerUnset: true,
  });
  assert.equal(ok, true);
  assert.ok(allowed.out.some((line) => line.includes('未配置规划模型')));
  assert.ok(!allowed.out.some((line) => line.includes('✗')));
});

test('allowPlannerUnset never excuses a broken or partially configured planning model', async () => {
  const cases = [
    { catalog: '{not json' },
    { catalog: [planner] },
    { catalog: [planner], secrets: ['MODEL_KEY_PLANNER'], defaultModel: 'ghost' },
    {
      catalog: [{ ...planner, api: 'anthropic-messages', structuredOutput: false }],
      secrets: ['MODEL_KEY_PLANNER'],
    },
  ];
  for (const args of cases) {
    const { out, log } = lines();
    const ok = await checkPlanner({
      bindings: bindings(args),
      origin: 'https://kiana.example',
      log,
      allowPlannerUnset: true,
    });
    assert.equal(ok, false, JSON.stringify(args));
    assert.ok(out.some((line) => line.includes('✗')), JSON.stringify(out));
  }
  const { out, log } = lines();
  const bad = { ...planner, endpoint: 'http://api.example.com/v1/chat/completions' };
  assert.equal(
    await checkPlanner({
      bindings: bindings(),
      config: { hostedModels: [bad] },
      origin: 'https://kiana.example',
      log,
      allowPlannerUnset: true,
    }),
    false,
  );
  assert.ok(out.some((line) => line.includes('✗')));
});

test('planner check rejects a whitespace MODEL_CATALOG as a bad address or config', async () => {
  const { out, log } = lines();
  const ok = await checkPlanner({
    bindings: bindings({ catalog: '   ' }),
    origin: 'https://kiana.example',
    log,
  });
  assert.equal(ok, false);
  assert.ok(out.some((line) => line.includes('地址/配置不对')));
});

test('planner check rejects an unparsable MODEL_CATALOG', async () => {
  const { out, log } = lines();
  const ok = await checkPlanner({
    bindings: bindings({ catalog: '{not json' }),
    origin: 'https://kiana.example',
    log,
  });
  assert.equal(ok, false);
  assert.ok(out.some((line) => line.includes('地址/配置不对')));
});

test('planner check rejects PM_DEFAULT_MODEL without any catalog', async () => {
  const { out, log } = lines();
  const ok = await checkPlanner({
    bindings: bindings({ defaultModel: 'planner-1' }),
    origin: 'https://kiana.example',
    log,
  });
  assert.equal(ok, false);
  assert.ok(out.some((line) => line.includes('地址/配置不对')));
});

test('planner check reports an invalid address or catalog shape', async () => {
  const { out, log } = lines();
  const bad = { ...planner, endpoint: 'http://api.example.com/v1/chat/completions' };
  const ok = await checkPlanner({
    bindings: bindings({ catalog: [bad], secrets: ['MODEL_KEY_PLANNER'] }),
    origin: 'https://kiana.example',
    log,
  });
  assert.equal(ok, false);
  assert.ok(out.some((line) => line.includes('地址/配置不对')));
});

test('planner check reports a missing secret name', async () => {
  const { out, log } = lines();
  const ok = await checkPlanner({
    bindings: bindings({ catalog: [planner] }),
    origin: 'https://kiana.example',
    log,
  });
  assert.equal(ok, false);
  assert.ok(out.some((line) => line.includes('密钥不对') && line.includes('MODEL_KEY_PLANNER')));
});

test('planner check reports a protocol or capability mismatch', async () => {
  const { out, log } = lines();
  const incapable = { ...planner, api: 'anthropic-messages', structuredOutput: false };
  const ok = await checkPlanner({
    bindings: bindings({ catalog: [incapable], secrets: ['MODEL_KEY_PLANNER'] }),
    origin: 'https://kiana.example',
    log,
  });
  assert.equal(ok, false);
  assert.ok(out.some((line) => line.includes('协议/能力不对')));
});

test('planner check reports a default model that cannot plan', async () => {
  const { out, log } = lines();
  const ok = await checkPlanner({
    bindings: bindings({ catalog: [planner], secrets: ['MODEL_KEY_PLANNER'], defaultModel: 'ghost' }),
    origin: 'https://kiana.example',
    log,
  });
  assert.equal(ok, false);
  assert.ok(out.some((line) => line.includes('配置不对')));
});

test('planner check skips the upstream probe without DOCTOR_TOKEN', async () => {
  const { out, log } = lines();
  let called = 0;
  const ok = await checkPlanner({
    bindings: bindings({ catalog: [planner], secrets: ['MODEL_KEY_PLANNER'] }),
    origin: 'https://kiana.example',
    log,
    request: async () => {
      called++;
      throw new Error('must not call');
    },
  });
  assert.equal(ok, true);
  assert.equal(called, 0);
  assert.ok(out.some((line) => line.includes('跳过上游连通性探测')));
});

test('planner check probes with the doctor token and reports success', async () => {
  const { out, log } = lines();
  let seen;
  const ok = await checkPlanner({
    bindings: bindings({ catalog: [planner], secrets: ['MODEL_KEY_PLANNER'] }),
    origin: 'https://kiana.example',
    log,
    token: 'doctor-secret',
    request: async (url, init) => {
      seen = { url, init };
      return { ok: true, status: 200, json: async () => ({ ok: true, model: 'planner-1' }) };
    },
  });
  assert.equal(ok, true);
  assert.equal(seen.url, 'https://kiana.example/api/admin/models/probe');
  assert.equal(seen.init.headers['X-Kiana-Doctor-Token'], 'doctor-secret');
  assert.deepEqual(JSON.parse(seen.init.body), { model: 'planner-1' });
  assert.ok(out.some((line) => line.includes('上游连通性探测通过')));
  assert.ok(!out.some((line) => line.includes('doctor-secret')));
});

test('planner check classifies upstream probe failures', async () => {
  const cases = [
    [{ ok: false, reason: 'secret_rejected', status: 401 }, '密钥不对'],
    [{ ok: false, reason: 'protocol_rejected', status: 400 }, '协议/模型能力不对'],
    [{ ok: false, reason: 'timeout' }, '地址不对或连不通'],
    [{ ok: false, reason: 'not_planning' }, '协议/模型能力不对'],
  ];
  for (const [payload, hint] of cases) {
    const { out, log } = lines();
    const ok = await checkPlanner({
      bindings: bindings({ catalog: [planner], secrets: ['MODEL_KEY_PLANNER'] }),
      origin: 'https://kiana.example',
      log,
      token: 'doctor-secret',
      request: async () => ({ ok: false, status: 200, json: async () => payload }),
    });
    assert.equal(ok, false, JSON.stringify(payload));
    assert.ok(out.some((line) => line.includes(hint)), JSON.stringify(out));
  }
});

test('planner check classifies a non-JSON probe response by HTTP status', async () => {
  const cases = [
    [401, '鉴权失败'],
    [403, '鉴权失败'],
    [404, '鉴权失败'],
    [502, '响应不是 JSON'],
  ];
  for (const [status, hint] of cases) {
    const { out, log } = lines();
    const ok = await checkPlanner({
      bindings: bindings({ catalog: [planner], secrets: ['MODEL_KEY_PLANNER'] }),
      origin: 'https://kiana.example',
      log,
      token: 'doctor-secret',
      request: async () => ({
        ok: false,
        status,
        json: async () => {
          throw new SyntaxError('Unexpected token < in JSON at position 0');
        },
      }),
    });
    assert.equal(ok, false, String(status));
    assert.ok(out.some((line) => line.includes(hint) && line.includes('HTTP ' + status)), JSON.stringify(out));
  }
});

test('planner check rejects a JSON null or array probe response without throwing', async () => {
  const cases = [
    [null, 200, '响应不是 JSON'],
    [null, 401, '鉴权失败'],
    [['ok'], 502, '响应不是 JSON'],
  ];
  for (const [payload, status, hint] of cases) {
    const { out, log } = lines();
    const ok = await checkPlanner({
      bindings: bindings({ catalog: [planner], secrets: ['MODEL_KEY_PLANNER'] }),
      origin: 'https://kiana.example',
      log,
      token: 'doctor-secret',
      request: async () => ({ ok: status === 200, status, json: async () => payload }),
    });
    assert.equal(ok, false, JSON.stringify(payload));
    assert.ok(out.some((line) => line.includes(hint) && line.includes('HTTP ' + status)), JSON.stringify(out));
  }
});

test('planner check fails when the Worker bindings cannot be read', async () => {
  const { out, log } = lines();
  assert.equal(await checkPlanner({ origin: 'https://kiana.example', log }), false);
  assert.ok(out.some((line) => line.includes('无法读取 Worker 绑定')));
});

test('planner check reads a real Fault body instead of a probe verdict', async () => {
  const cases = [
    [{ error: 'pm_model_not_available' }, 409, '配置不对'],
    [{ error: 'models_not_configured' }, 503, '配置不对'],
    [{ error: 'not_found' }, 404, '鉴权失败'],
    [{ error: 'login_required' }, 401, '鉴权失败'],
  ];
  for (const [payload, status, hint] of cases) {
    const { out, log } = lines();
    const ok = await checkPlanner({
      bindings: bindings({ catalog: [planner], secrets: ['MODEL_KEY_PLANNER'] }),
      origin: 'https://kiana.example',
      log,
      token: 'doctor-secret',
      request: async () => ({ ok: false, status, json: async () => payload }),
    });
    assert.equal(ok, false, JSON.stringify(payload));
    assert.ok(out.some((line) => line.includes(hint)), JSON.stringify(out));
  }
});

test('planner check merges admin hosted models without MODEL_CATALOG', async () => {
  const { out, log } = lines();
  const ok = await checkPlanner({
    bindings: bindings({ secrets: ['MODEL_KEY_PLANNER'] }),
    config: { hostedModels: [planner] },
    origin: 'https://kiana.example',
    log,
  });
  assert.equal(ok, true);
  assert.ok(out.some((line) => line.includes('跳过上游连通性探测')));
});

test('planner check reports a hosted model with a missing secret', async () => {
  const { out, log } = lines();
  const ok = await checkPlanner({
    bindings: bindings(),
    config: { hostedModels: [planner] },
    origin: 'https://kiana.example',
    log,
  });
  assert.equal(ok, false);
  assert.ok(out.some((line) => line.includes('密钥不对') && line.includes('MODEL_KEY_PLANNER')));
});

test('planner check applies the admin config.models whitelist before choosing', async () => {
  const other = { ...planner, id: 'other-1', name: 'Other', secret: 'MODEL_KEY_OTHER' };
  const { out, log } = lines();
  const ok = await checkPlanner({
    bindings: bindings({ catalog: [planner, other], secrets: ['MODEL_KEY_PLANNER', 'MODEL_KEY_OTHER'] }),
    config: { models: ['other-1'] },
    origin: 'https://kiana.example',
    log,
  });
  assert.equal(ok, true);

  const blocked = lines();
  const denied = await checkPlanner({
    bindings: bindings({ catalog: [planner], secrets: ['MODEL_KEY_PLANNER'] }),
    config: { models: ['ghost'] },
    origin: 'https://kiana.example',
    log: blocked.log,
  });
  assert.equal(denied, false);
  assert.ok(blocked.out.some((line) => line.includes('配置不对')));
});

test('planner check rejects an invalid admin hosted model', async () => {
  const { out, log } = lines();
  const bad = { ...planner, endpoint: 'http://api.example.com/v1/chat/completions' };
  const ok = await checkPlanner({
    bindings: bindings({ secrets: ['MODEL_KEY_PLANNER'] }),
    config: { hostedModels: [bad] },
    origin: 'https://kiana.example',
    log,
  });
  assert.equal(ok, false);
  assert.ok(out.some((line) => line.includes('地址/配置不对')));
});

test('local doctor reads planner bindings from a .dev.vars file', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'kiana-doctor-'));
  try {
    const file = join(dir, '.dev.vars');
    writeFileSync(
      file,
      [
        '# local secrets',
        'GITHUB_CLIENT_ID=local-id',
        'MODEL_CATALOG=' + "'" + JSON.stringify([planner]) + "'",
        'PM_DEFAULT_MODEL=planner-1',
        'MODEL_KEY_PLANNER=sk-local-secret',
      ].join('\n') + '\n',
    );
    const parsed = devVarsBindings(file);
    assert.equal(parsed.get('GITHUB_CLIENT_ID').text, 'local-id');
    assert.equal(parsed.get('MODEL_KEY_PLANNER').text, 'sk-local-secret');
    const { log } = lines();
    const ok = await checkPlanner({
      bindings: parsed,
      origin: 'http://127.0.0.1:8787',
      local: true,
      log,
    });
    assert.equal(ok, true);
    assert.equal(devVarsBindings(join(dir, 'missing')), null);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('readAdminConfig reads the latest admin_revisions snapshot', () => {
  const snapshot = { hostedModels: [planner], models: ['planner-1'] };
  const run = (args) => {
    assert.ok(args.some((value) => value.includes('admin_revisions')));
    return [{ results: [{ value: JSON.stringify(snapshot) }] }];
  };
  assert.deepEqual(readAdminConfig(run, ['--remote'], 'db-name'), snapshot);
  assert.equal(readAdminConfig(() => [{ results: [] }], ['--remote']), null);
  assert.throws(() => readAdminConfig(() => [{}], ['--remote']), /admin_revisions/);
});

test('doctor --local reports a missing .dev.vars file instead of passing', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'kiana-doctor-'));
  try {
    await assert.rejects(
      () => doctor({ local: 'http://127.0.0.1:8787', 'dev-vars': join(dir, 'missing') }),
      /无法读取本地绑定/,
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('diagnose fails when admin_revisions cannot be read', async () => {
  const { out, log } = lines();
  const run = (args) => {
    const text = args.join(' ');
    if (text.includes('d1_migrations')) return [{ results: migrations.map((name) => ({ name })) }];
    if (text.includes('admin_revisions')) throw new Error('d1 unavailable');
    return [];
  };
  const origin = 'http://127.0.0.1:8787';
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
  const ok = await diagnose({
    run,
    origin,
    flags: ['--local'],
    bucket: 'kiana-backups',
    bindings: bindings({ catalog: [planner], secrets: ['MODEL_KEY_PLANNER'] }),
    local: true,
    request,
    log,
  });
  assert.equal(ok, false);
  assert.ok(out.some((line) => line.includes('无法读取管理员配置')));
});

test('diagnose accepts an unset planning model only with allowPlannerUnset', async () => {
  const origin = 'http://127.0.0.1:8787';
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
  const run = (args) => {
    const text = args.join(' ');
    if (text.includes('d1_migrations')) return [{ results: migrations.map((name) => ({ name })) }];
    if (text.includes('admin_revisions')) return [{ results: [] }];
    return [];
  };
  const strict = lines();
  const strictOk = await diagnose({
    run,
    origin,
    flags: ['--local'],
    bucket: 'kiana-backups',
    bindings: bindings(),
    local: true,
    request,
    log: strict.log,
  });
  assert.equal(strictOk, false);
  assert.ok(strict.out.some((line) => line.includes('地址/配置不对')));

  const allowed = lines();
  const ok = await diagnose({
    run,
    origin,
    flags: ['--local'],
    bucket: 'kiana-backups',
    bindings: bindings(),
    local: true,
    request,
    log: allowed.log,
    allowPlannerUnset: true,
  });
  assert.equal(ok, true);
  assert.ok(allowed.out.some((line) => line.includes('未配置规划模型')));
  assert.ok(!allowed.out.some((line) => line.includes('✗')));
});
