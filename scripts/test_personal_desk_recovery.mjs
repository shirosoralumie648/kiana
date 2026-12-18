// Only disposable test sessions. Terminate our own receiving process during a
// provider request, then ask a separate CLI process to consult the Work store.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {once} from 'node:events';
import {readFile,writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import test from 'node:test';
import {setTimeout as delay} from 'node:timers/promises';
import {fixture} from './personal_desk_fixture.mjs';

async function startAndWait(t, setup, args) {
  const {binary,env,cwd,requests} = setup;
  const child = spawn(binary,['--offline','work',...args],{env,cwd,stdio:'ignore'});
  const exit = once(child,'exit');
  t.after(async () => {
    if (child.exitCode == null && !child.signalCode) child.kill('SIGKILL');
    await exit;
  });
  for (let n=0;n<400 && !requests.length && child.exitCode == null;n++) await delay(35);
  assert.equal(requests.length,1,'the process must actually have reached the local provider');
  return {child,exit};
}

test('reopening the desk for a local command cannot restart an interrupted model turn', {
  timeout:75000,
}, async t => {
  const setup = await fixture(t);
  const {cli,requests} = setup;
  await cli('link','gallery');
  const {child,exit} = await startAndWait(t,setup,['-p','gallery SLOW_TURN WEB_DISPATCH']);
  await assert.rejects(cli('-p','/work agenda'),/Cannot open Personal PM desk/);
  assert.equal(child.kill('SIGKILL'),true);
  await exit;
  assert.match(await cli('-p','/work agenda add 今天 出发前取票'),/#1/);
  assert.match(await cli('-p','/work agenda'),/出发前取票/);
  assert.equal(requests.length,1);
  assert.deepEqual(JSON.parse(await cli('portfolio','--json')).tickets,[]);
});

async function launch(t) {
  const setup = await fixture(t);
  const {cli,initProject,env,requests} = setup;
  await initProject();
  await cli('link','gallery');
  await cli('dispatch','gallery','Read README.md SLOW_TURN','--accept','file:README.md exists');
  const status = async () => JSON.parse(await cli('portfolio','--json')).tickets[0];
  const {id} = await status();
  const file = join(env.KIANA_CODING_AGENT_DIR,'http-daemon','personal-pm','portfolio.json');
  const {child,exit} = await startAndWait(t,setup,['take',id]);
  const snapshot = JSON.parse(await readFile(file,'utf8'));
  const ticket = snapshot.tickets[0];
  assert.equal(ticket.state,'running');
  assert.equal(ticket.receipt.runId,null,'reserving a worker is not evidence that it completed');
  return {id,cli,status,requests,file,snapshot,child,exit};
}

test('worker interruption stays bound to the original Run and never replays a side effect', {timeout:75000}, async t => {
  const {id,cli,status,requests,snapshot,child,exit} = await launch(t);
  assert.equal(child.kill('SIGKILL'),true);
  await exit;
  assert.equal((await status()).state,'running');
  assert.match(await cli('reconcile',id),/Handoff .*needs_review/);
  const row = await status();
  assert.equal(row.state,'needs_review');
  assert.match(row.receipt.runId,/^run-/);
  assert.equal(row.receipt.runId,snapshot.tickets[0].reservedRunId);
  await assert.rejects(cli('take',id));
  assert.equal(requests.length,1);
});

test('a lost final notification can recover only the reserved independent acceptance', {timeout:75000}, async t => {
  const {id,cli,status,requests,file,snapshot,exit} = await launch(t);
  assert.equal((await exit)[0],0);
  const final = await status();
  assert.equal(final.state,'accepted');
  const n = requests.length;
  assert.ok(!JSON.stringify(final).includes('reservedRunId'));
  // Even an independently accepted tip must not be attributed to a different
  // reservation, or to a legacy claim without a known Run ID.
  for (const reservedRunId of ['run-' + randomUUID(), undefined]) {
    const stale = structuredClone(snapshot);
    stale.tickets[0].reservedRunId = reservedRunId;
    await writeFile(file,JSON.stringify(stale));
    await assert.rejects(cli('reconcile',id),/latest Run differs/);
    const review = await status();
    assert.equal(review.state,'needs_review');
    assert.equal(review.receipt.runId,null);
    assert.equal(review.receipt.evidence,0);
    assert.equal(review.receipt.progress?.checkResults,undefined);
  }
  // Simulate just the portfolio write being lost after the project committed.
  await writeFile(file,JSON.stringify(snapshot));
  assert.match(await cli('reconcile',id),/Handoff .*accepted/);
  const recovered = await status();
  assert.equal(recovered.state,'accepted');
  assert.equal(recovered.receipt.runId,final.receipt.runId);
  assert.equal(recovered.receipt.runId,snapshot.tickets[0].reservedRunId);
  assert.equal(recovered.receipt.workUid,final.receipt.workUid);
  assert.deepEqual(recovered.receipt.progress.checkResults,[{family:'file_exists',status:'passed'}]);
  // Earlier receipts have only an aggregate. A reader must not synthesize
  // per-criterion outcomes for them, or accept a contradictory checklist.
  const saved = JSON.parse(await readFile(file,'utf8'));
  const progress = saved.tickets[0].receipt.progress;
  delete progress.checkResults;
  await writeFile(file,JSON.stringify(saved));
  assert.equal((await status()).receipt.progress.checkResults,undefined);
  for (const bad of [
    [{family:'file_exists',status:'failed'}],
    [{family:'file_exists',status:'passed',detail:'PRIVATE_RAW_DETAIL'}],
    Array(2).fill({family:'file_exists',status:'passed'}),
  ]) {
    progress.checkResults = bad;
    await writeFile(file,JSON.stringify(saved));
    await assert.rejects(status());
  }
  assert.equal(requests.length,n);
});
