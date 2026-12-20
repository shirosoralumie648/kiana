import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { test } from 'node:test';
import { startCloud } from './fixture.mjs';
import { migrations } from '../scripts/doctor.mjs';
import { command, root } from '../scripts/wrangler.mjs';

function check(cloud) {
  const result = spawnSync(
    process.execPath,
    ['scripts/doctor.mjs', '--local', cloud.origin, '--persist-to', cloud.state],
    { cwd: root, encoding: 'utf8', timeout: 100000 },
  );
  const report = result.stdout + result.stderr;
  assert.doesNotMatch(report, /client_id=|state=|local-only|kds1\.|BEGIN PRIVATE/);
  return { status: result.status, report };
}

test(
  'doctor probes a local Worker, all migrations, GitHub redirect and a disposable R2 object',
  { timeout: 180000 },
  async (t) => {
    const cloud = await startCloud(t);
    const { status, report } = check(cloud);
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
    const { status, report } = check(cloud);
    assert.equal(status, 1, report);
    for (const hint of [last, 'GITHUB_CLIENT_SECRET', 'PM_VAPID_JWK', 'R2 测试对象已写入并删除'])
      assert.ok(report.includes(hint), report);
  },
);
