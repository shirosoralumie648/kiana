// A local Project PM asks two different questions before one Worker runs.
// Each answer is submitted in a new client process with the original Work.
import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {readFile,writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import test from 'node:test';
import {promisify} from 'node:util';
import {planningFixture,textContent} from './personal_desk_fixture.mjs';

async function questions(t) {
  const setup = await planningFixture(t);
  const {binary,cwd,env,id} = setup;
  const project = async (args = '', dir = cwd) => {
    const process = promisify(execFile)(binary,['--offline','--app','work','-p',
      '/work decision ' + id + args], {cwd:dir, env,timeout:30000});
    process.child.stdin.end();
    return (await process).stdout;
  };
  async function current(n) {
    const display = await project();
    assert.match(display,new RegExp('PRIVATE_QUESTION_' + n));
    assert.match(display,/--reply [a-f0-9]{24} /);
    return display.match(/--reply ([a-f0-9]{24}) /)[1];
  }
  const reply = (key,message) => project(' --reply ' + key + ' ' + message);
  return {...setup,current,project,reply};
}

test('clarifications stay project-local and only a fresh answer may route the original handoff', {timeout:120000}, async t => {
  const {cli,plans,workers,initial,status,id,current,reply,cwd,requests} = await questions(t);
  const first = await current(1);
  await assert.rejects(reply('bad','PRIVATE_IGNORED'),/问题编号/);
  assert.equal(plans.length,1);
  await assert.rejects(reply(first,'PRIVATE_FIRST 只处理个人相册'));
  const second = await current(2);
  assert.notEqual(first,second);
  assert.equal(plans.length,2);
  assert.equal(workers.length,0);
  assert.match(textContent(plans[1]),/PRIVATE_FIRST/);
  assert.match(textContent(plans[1]),/PRIVATE_QUESTION_1/);
  await assert.rejects(reply(first,'PRIVATE_STALE'),/问题编号/);
  assert.equal(plans.length,2);
  const resolved = await reply(second,'PRIVATE_SECOND 按照原约定只生成清单');
  assert.match(resolved,/accepted/);
  const final = await status();
  assert.equal(final.id,id);
  assert.equal(final.receipt.workUid,initial.receipt.workUid);
  assert.equal(final.receipt.workId,initial.receipt.workId);
  assert.equal(final.state,'accepted');
  assert.deepEqual(final.acceptanceCriteria,initial.acceptanceCriteria);
  assert.equal(final.receipt.progress.escalated,false);
  assert.equal(plans.length,3);
  assert.equal(workers.length,2);
  assert.match(textContent(plans[2]),/PRIVATE_SECOND/);
  assert.match(textContent(plans[2]),/PRIVATE_FIRST/);
  assert.match(textContent(plans[2]),/PRIVATE_QUESTION_1/);
  assert.match(textContent(plans[2]),/PRIVATE_QUESTION_2/);
  assert.doesNotMatch(textContent(workers[0]),/PRIVATE_STALE|PRIVATE_IGNORED/);
  assert.match(textContent(workers[0]),/禁止公开相册/);
  assert.deepEqual(JSON.parse(await readFile(join(cwd,'manifest.json'),'utf8')),{ok:true});
  await assert.rejects(reply(second,'重复答复'));
  assert.equal(plans.length,3);
  assert.equal(workers.length,2);
  await cli('desk','-p','gallery 进度如何');
  assert.doesNotMatch(textContent(requests.at(-1)),/PRIVATE_/);
  assert.match(textContent(requests.at(-1)),/accepted/);
});

test('a different project, changed version or amended charter cannot consume the same question', {timeout:90000}, async t => {
  const {cli,plans,workers,initial,status,current,reply,project,cwd} = await questions(t);
  const key = await current(1);
  await assert.rejects(project('',join(cwd,'..','second-project')));
  assert.ok(initial.receipt.progress.planningRevision);
  await writeFile(join(cwd,'README.md'),'different checkout\n');
  await assert.rejects(reply(key,'确认'),/版本已经变化/);
  await cli('charter','gallery','--revision','1','--goal','仅维护旅行相册');
  await assert.rejects(reply(key,'确认'),/待答复/);
  assert.equal((await status()).outdated,true);
  assert.equal(plans.length,1);
  assert.equal(workers.length,0);
});

test('the project JSON command keeps answers off argv and refuses mismatched stdin or command modes', {timeout:90000}, async t => {
  const {cli,plans,workers,id,binary,cwd,env,current} = await questions(t);
  const question = JSON.parse(await cli('decision',id));
  assert.deepEqual(Object.keys(question).sort(),['id','key','project','question']);
  assert.equal(question.id,id);
  assert.equal(question.project,'gallery');
  assert.equal(question.key,await current(1));
  assert.match(question.question,/PRIVATE_QUESTION_1/);
  const reply = (text,...extra) => {
    const p = promisify(execFile)(binary,['--offline','work','decision',id,'--reply-stdin',question.key,...extra], {cwd,env,timeout:30000});
    p.child.stdin.end(text);
    return p;
  };
  await assert.rejects(reply(' '),/单行答复/);
  await assert.rejects(reply('PRIVATE_INVALID\nsecond'),/单行答复/);
  await assert.rejects(reply('旅'.repeat(257)),/单行答复/);
  await assert.rejects(reply('PRIVATE_INVALID','--api-key-stdin'));
  await assert.rejects(reply('PRIVATE_INVALID','--pm-expect','0'.repeat(64)));
  await assert.rejects(reply('PRIVATE_INVALID','--pm-reconcile',id));
  await assert.rejects(reply('PRIVATE_INVALID','--reply-stdin',question.key));
  assert.equal(plans.length,1);
  assert.equal(workers.length,0);
  await assert.rejects(reply('PRIVATE_DIRECT 只核对相册清单\r\n'));
  assert.equal(plans.length,2);
  assert.match(textContent(plans[1]),/PRIVATE_DIRECT/);
  assert.doesNotMatch(textContent(plans[1]),/PRIVATE_INVALID/);
  assert.notEqual((await current(2)),question.key);
});
