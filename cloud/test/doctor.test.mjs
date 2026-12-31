import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { startCloud } from './fixture.mjs';
import { migrations } from '../scripts/doctor.mjs';
import { command, root } from '../scripts/wrangler.mjs';

function check(cloud, devVars) {
  const args = ['scripts/doctor.mjs', '--local', cloud.origin, '--persist-to', cloud.state];
  if (devVars) args.push('--dev-vars', devVars);
  const result = spawnSync(process.execPath, args, { cwd: root, encoding: 'utf8', timeout: 100000 });
  const report = result.stdout + result.stderr;
  assert.doesNotMatch(report, /client_id=|state=|local-only|kds1\.|BEGIN PRIVATE/);
  return { status: result.status, report };
}

function devVarsFile(t, origin) {
  const dir = mkdtempSync(join(tmpdir(), 'kiana-dev-vars-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const file = join(dir, '.dev.vars');
  const planner = {
    id: 'planner-1',
    name: 'Planner',
    api: 'openai-completions',
    contextWindow: 1000,
    maxTokens: 100,
    structuredOutput: true,
    cost: { input: 0, output: 0 },
    endpoint: origin + '/v1/chat/completions',
    secret: 'MODEL_KEY_PLANNER',
  };
  writeFileSync(
    file,
    ['MODEL_CATALOG=' + JSON.stringify([planner]), 'PM_DEFAULT_MODEL=planner-1', 'MODEL_KEY_PLANNER=sk-local'].join('\n') +
      '\n',
  );
  return file;
}

test(
  'doctor probes a local Worker, all migrations, GitHub redirect and a disposable R2 object',
  { timeout: 180000 },
  async (t) => {
    const cloud = await startCloud(t);
    const { status, report } = check(cloud, devVarsFile(t, cloud.origin));
    assert.match(report, /本地模式不读取 Cloudflare 的 Worker CPU/);
    assert.equal(status, 0, report);
    assert.ok(report.includes(migrations.at(-1)));
    assert.match(report, /未启用推送/);
    assert.match(report, /R2 测试对象已写入并删除/);
    assert.ok(report.includes(cloud.origin + '/api/auth/github/callback'));
  },
);

test(
  'doctor reports independent OAuth, D1 and push errors in a single pass',
  { timeout: 180000 },
  async (t) => {
    const cloud = await startCloud(t, {
      LOCAL_GITHUB_ORIGIN: '',
      PM_VAPID_SUBJECT: 'mailto:ops@example.com',
    });
    const last = migrations.at(-1);
    command()([
      'd1',
      'execute',
      'DB',
      '--local',
      '--config',
      cloud.config,
      '--persist-to',
      cloud.state,
      '--command',
      "DELETE FROM d1_migrations WHERE name='" + last + "'",
    ]);
    const { status, report } = check(cloud, devVarsFile(t, cloud.origin));
    assert.equal(status, 1, report);
    for (const hint of [last, 'GITHUB_CLIENT_SECRET', 'PM_VAPID_JWK', 'R2 测试对象已写入并删除'])
      assert.ok(report.includes(hint), report);
  },
);

test(
  'doctor --local reads planner bindings from --dev-vars and checks them',
  { timeout: 180000 },
  async (t) => {
    const cloud = await startCloud(t);
    const dir = mkdtempSync(join(tmpdir(), 'kiana-dev-vars-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const file = join(dir, '.dev.vars');
    const planner = {
      id: 'planner-1',
      name: 'Planner',
      api: 'openai-completions',
      contextWindow: 1000,
      maxTokens: 100,
      structuredOutput: true,
      cost: { input: 0, output: 0 },
      endpoint: cloud.origin + '/v1/chat/completions',
      secret: 'MODEL_KEY_PLANNER',
    };
    writeFileSync(
      file,
      ['MODEL_CATALOG=' + JSON.stringify([planner]), 'PM_DEFAULT_MODEL=planner-1', 'MODEL_KEY_PLANNER=sk-local'].join('\n') +
        '\n',
    );
    const result = spawnSync(
      process.execPath,
      ['scripts/doctor.mjs', '--local', cloud.origin, '--persist-to', cloud.state, '--dev-vars', file],
      { cwd: root, encoding: 'utf8', timeout: 100000 },
    );
    const report = result.stdout + result.stderr;
    assert.equal(result.status, 0, report);
    assert.match(report, /跳过上游连通性探测/);
  },
);
