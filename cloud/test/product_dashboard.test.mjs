import assert from 'node:assert/strict';
import {test} from 'node:test';
import {startCloud} from './fixture.mjs';

test('anonymous analytics counts v1/v2, masks rare groups and limits readers to administrators',
  {timeout:120000},async t=>{
  const cloud=await startCloud(t,{ADMIN_GITHUB_IDS:'42'});
  const endpoint='/v1/telemetry/product';
  const install={event:'install',os:'linux'};
  const send=batch=>cloud.send(endpoint,{data:batch});
  assert.equal((await send({version:1,events:[install,install,install,install,install]})).status,204);
  const v2={version:2,release:'1.2.3',events:[
    ...Array(5).fill({event:'first_turn',durationMs:42}),
    ...Array(5).fill({event:'session',durationMs:420,turns:2}),
    ...Array(5).fill({event:'command',command:'work',count:3}),
    ...Array(5).fill({event:'crash',stack:['0123456789abcdef']}),
    {event:'install',os:'windows'}
  ]};
  assert.equal((await send(v2)).status,204);
  assert.equal((await send(v2)).status,204); // Anonymous retries may repeat.
  for (const buildId of ['v1.2.3-aaa-linux-x86_64','v1.2.3-bbb-linux-x86_64']) {
    const events=Array(5).fill({event:'crash',stack:['0000000000001234'],buildId});
    assert.equal((await send({version:2,release:'1.2.3',events})).status,204);
  }
  assert.equal((await send({version:2,release:'untrusted private release label',events:Array(5).fill(install)})).status,204);
  assert.equal((await send({version:2,release:'1.2.3',events:[{...install,accountId:'should-not-appear'}]})).status,400);
  assert.equal((await send({version:1,events:[{...install,ip:'should-not-appear'}]})).status,400);
  assert.equal((await send({version:3,events:[install]})).status,400);
  const owner=await cloud.browser(42), outsider=await cloud.browser(91);
  const report='/api/admin/telemetry?days=7';
  assert.equal((await cloud.send(report,outsider)).status,404);
  assert.equal((await cloud.send(report)).status,404);
  assert.equal((await cloud.send(endpoint,{...owner,data:v2})).status,400);
  const response=await cloud.send(report,owner);
  assert.equal(response.status,200);
  assert.equal(response.headers.get('cache-control'),'no-store');
  const output=await response.json();
  const totals=Object.fromEntries(output.totals.map(row=>[row.event,row]));
  assert.equal(totals.install.samples,12);
  assert.equal(totals.first_turn.durationMs,420);
  assert.equal(totals.session.total,20);
  assert.equal(totals.command.total,30);
  assert.equal(totals.crash.samples,20);
  assert.ok(output.breakdowns.some(row=>row.event==='install'&&row.release==='other'&&row.samples===10));
  assert.ok(output.breakdowns.some(row=>row.event==='crash'&&row.release==='1.2.3'&&row.newFingerprint===1));
  const crashLabels=output.breakdowns.filter(row=>row.event==='crash'&&row.label.startsWith('v1.2.3-'));
  assert.equal(crashLabels.length,2);
  assert.equal(new Set(crashLabels.map(row=>row.label)).size,2);
  assert.ok(crashLabels.every(row=>row.samples===5&&row.newFingerprint===1));
  assert.doesNotMatch(JSON.stringify(output),/windows|untrusted private release label|accountId|deviceId|should-not-appear/u);
});
