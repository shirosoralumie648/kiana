import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { join } from 'node:path';
import { test } from 'node:test';
import { startCloud } from './fixture.mjs';

const cwd = fileURLToPath(new URL('..', import.meta.url));
const wrangler = join(cwd, 'node_modules', 'wrangler', 'bin', 'wrangler.js');
const api = '/api/account/security';

function d1(fixture, sql) {
  return execFileSync(process.execPath, [wrangler, 'd1', 'execute', 'DB', '--local',
    '--persist-to', fixture.state, '--config', fixture.config, '--command', sql, '--json'],
  { cwd, env: {...process.env, WRANGLER_SEND_METRICS: 'false'}, timeout: 60_000, encoding: 'utf8' });
}

test('local account session listing, owner-scoped revoke, recent login and export', {timeout:150000}, async t => {
  const fixture = await startCloud(t);
  const {send, browser} = fixture;
  const owner = await browser(250, '/account'), phone = await browser(250);
  const outsider = await browser(251);
  assert.equal(owner.location, '/account');
  const view = async cookie => (await (await send(api, cookie)).json());
  const own = await view(owner);
  assert.equal(own.sessions.length, 2);
  assert.equal(own.events.filter(event => event.kind === 'login').length, 2);
  assert.equal(JSON.stringify(own).includes('digest'), false);
  const browserId = own.sessions.find(session => !session.current).id;
  const foreignId = (await view(outsider)).sessions[0].id;
  await send(api + '/revoke', {...owner,data:{id:foreignId}});
  assert.equal((await send('/api/auth/status', outsider)).status, 200);
  assert.equal((await send(api + '/revoke', {...owner,data:{id:browserId}})).status, 204);
  assert.equal((await send(api + '/renew', {...phone,method:'POST'})).status, 401);
  assert.equal((await view(owner)).sessions.length, 1);
  const renewed = await (await send(api + '/renew', {...owner,method:'POST'})).json();
  assert.ok(renewed.sessions[0].expiresAt <= renewed.sessions[0].absoluteAt);

  const credentials = await fixture.enroll(owner.cookie, 'fixture only');
  const devices = await (await send('/api/account/export?section=devices', owner)).json();
  assert.equal(devices.rows[0].id, credentials.id);
  assert.equal(JSON.stringify(devices).includes(credentials.token), false);
  assert.ok(!/token|digest|endpoint/.test(JSON.stringify(devices)));

  // Alter only the isolated fixture's login timestamp.
  d1(fixture, "UPDATE browser_sessions SET created_at=1 WHERE account_id=(SELECT id FROM accounts WHERE github_id='250')");
  assert.equal((await send('/api/account/delete', {...owner,data:{confirm:'delete'}})).status, 403);
  assert.equal((await send(api + '/renew', {...owner,method:'POST'})).status, 200);
  assert.equal((await send('/api/account/delete', {...owner,data:{confirm:'delete'}})).status, 403);
  const pairOnOldSession=await fixture.enroll(owner.cookie,'old login');
  const revoke='/api/devices/'+credentials.id;
  assert.equal((await send(revoke,{token:pairOnOldSession.token,method:'DELETE'})).status,403);
  assert.equal((await send(revoke,{...owner,method:'DELETE'})).status,403);
  assert.equal((await send('/api/auth/status',{token:credentials.token})).status,200);
  assert.equal((await send('/api/devices/'+pairOnOldSession.id,{token:pairOnOldSession.token,method:'DELETE'})).status,204);
  const fresh = await browser(250);
  const requested = await (await send('/api/account/delete', {...fresh,data:{confirm:'delete'}})).json();
  assert.ok(requested.deletion.dueAt >= Date.now() + 6 * 86400_000);
  const cancelled = await (await send('/api/account/delete', {...fresh,method:'DELETE'})).json();
  assert.equal(cancelled.deletion, null);
});

test('scheduled cleanup retires a fixture account before its GitHub identity can create a fresh desk', {
  timeout: 150000,
}, async t => {
  const fixture = await startCloud(t, {}, undefined, true);
  const {send, browser, origin} = fixture;
  const owner = await browser(252);
  const initial = await (await send('/api/auth/status', owner)).json();
  const device = await fixture.enroll(owner.cookie, 'fixture device');
  const stream = '1'.repeat(64);
  const backup = await send('/api/backups/' + stream + '/0', {
    token: device.token,
    method: 'PUT',
    headers: {
      'content-type':'application/octet-stream',
      'x-kiana-vault':'2'.repeat(64),'x-kiana-project':'3'.repeat(64),
      'x-kiana-previous':'0'.repeat(64),'x-kiana-tag':'4'.repeat(64),'x-kiana-final':'1',
    },
    body: Buffer.concat([Buffer.from('KBA1'), Buffer.alloc(64,5)]),
  });
  assert.equal(backup.status, 201);
  assert.equal((await send('/api/account/delete', {...owner,data:{confirm:'delete'}})).status, 200);

  // Advance only the isolated fixture's durable timestamps, keeping production
  // grace and upload deadlines unchanged.
  d1(fixture, "UPDATE account_deletions SET due_at=1");
  const tick = async () => {
    const response = await fetch(origin + '/__scheduled?cron=*/15+*+*+*+*');
    assert.equal(response.status, 200, await response.text());
  };
  await tick();
  assert.equal((await send('/api/auth/status', owner)).status, 401);
  assert.equal((await send('/api/auth/status', {token:device.token})).status, 401);
  d1(fixture, "UPDATE account_deletions SET started_at=1");
  await tick();
  await tick();
  const counts = JSON.parse(d1(fixture,
    'SELECT (SELECT count(*) FROM accounts) AS accounts,(SELECT count(*) FROM backup_parts) AS backups,(SELECT count(*) FROM backup_garbage) AS garbage,(SELECT count(*) FROM browser_sessions) AS sessions'));
  assert.deepEqual(counts[0].results[0], {accounts:0,backups:0,garbage:0,sessions:0});
  const fresh = await browser(252);
  const current = await (await send('/api/auth/status', fresh)).json();
  assert.notEqual(current.accountId, initial.accountId);
  assert.equal((await (await send('/api/account/export?section=devices', fresh)).json()).rows.length, 0);
});
