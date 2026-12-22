import assert from 'node:assert/strict';
import { test } from 'node:test';
import { startCloud, waitFor } from './fixture.mjs';

test('operational probes, correlation, and anonymous log dimensions', {timeout: 120000}, async t => {
  const fixture = await startCloud(t);
  assert.deepEqual(await (await fixture.send('/api/health')).json(), {ok: true});
  const ready = await fixture.send('/api/ready');
  assert.equal(ready.status, 200);
  const report = await ready.json();
  assert.deepEqual(report.dependencies, {d1:true, backups:true, catalog:true, relay:true, upstream:null});
  assert.deepEqual(await (await fixture.send('/api/ready')).json(), report);
  assert.equal((await fixture.send('/internal/readiness')).status, 401);

  const sentinel = 'must-not-log-caller-path-query-body-or-token';
  const error = await fixture.send('/api/private/' + sentinel + '?text=' + sentinel, {
    token: sentinel, data: {text: sentinel}, headers: {'X-Kiana-Request-Id': sentinel},
  });
  assert.equal(error.status, 404);
  const requestId = error.headers.get('X-Kiana-Request-Id');
  assert.match(requestId, /^[A-Za-z0-9_-]{43}$/);
  await waitFor(() => fixture.log().split('\n').some(line => line.includes('ops_http') && line.includes(requestId)));
  const entries = fixture.log().split('\n').filter(line => line.includes('ops_http') || line.includes('ops_dependency'));
  assert.ok(entries.every(line => !line.includes(sentinel)));
});

test('missing upstream probe keeps liveness independent from readiness', {timeout: 120000}, async t => {
  const fixture = await startCloud(t, {KIANA_UPSTREAM_READINESS_URL: 'http://invalid.invalid'});
  assert.equal((await fixture.send('/api/health')).status, 200);
  const failed = await fixture.send('/api/ready');
  assert.equal(failed.status, 503);
  assert.equal((await failed.json()).dependencies.upstream, false);
});

for (const [section, key] of [['d1_databases','d1'],['r2_buckets','backups']]) {
  test('missing local binding degrades only its readiness dimension: ' + key, {timeout: 120000}, async t => {
    const removeBinding = text => text.replace(new RegExp('\\[\\[' + section + '\\]\\][^\\[]+'), '');
    const fixture = await startCloud(t, {}, undefined, false, removeBinding);
    assert.equal((await fixture.send('/api/health')).status, 200);
    const response = await fixture.send('/api/ready');
    assert.equal(response.status, 503);
    const report = await response.json();
    assert.deepEqual(report.dependencies, {...{d1:true, backups:true, catalog:true, relay:true, upstream:null}, [key]:false});
  });
}
