import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync,writeFileSync,mkdirSync} from 'node:fs';
import {join} from 'node:path';
import {promisify} from 'node:util';
import {execFile} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import {setup} from './model_fixture.mjs';
import {waitFor} from './fixture.mjs';
import {executor} from './executor.mjs';
import {terminal} from './terminal.mjs';

async function servePM(host){
  const proc=host.run(['host','pm','--listen','127.0.0.1:0']);
  const origin=await waitFor(()=>{
    if(proc.child.exitCode!==null)throw Error(proc.err.slice(0,200));
    if(proc.out.includes('\n'))return JSON.parse(proc.out.split('\n')[0]).origin;
  },20000);
  assert.equal((await fetch(origin+'/api/pm')).status,401);
  return {origin,stop:async()=>{proc.child.kill('SIGINT');assert.equal(await proc.done,0);}};
}

for(const storage of ['cloud','host']){
  test('one Personal PM from two CLI profiles via '+storage,
    {skip:!process.env.KIANA_TEST_BIN,timeout:200000},async t=>{
    const cloud=await setup(t);
    const owner=await cloud.browser();
    const a=await executor(t,cloud,owner);
    const b=terminal(t,cloud.origin,'Laptop');
    const controller=await b.login(cloud,owner);
    const worker=await a.start('--allow-write');
    let service,host;
    if(storage==='host'){
      host=terminal(t,cloud.origin,'Personal PM');
      await host.login(cloud,owner);
      service=await servePM(host);
    }
    for(const device of [a,b]){
      await device.call(['config','set','pm.location',service?.origin??'cloud']);
    }
    const call=async(device,...words)=>JSON.parse(await device.call(['work','pm',...words,'--json']));
    if(!service){
      assert.equal((await b.call(['work','--web'])).trim(),cloud.origin+'/pm');
      assert.equal(JSON.parse(await b.call(['work','desk','--json'])).tickets.length,0);
    }
    const launched=JSON.parse(await b.call(['work','desk','--model','custom/local','--json']));
    assert.equal(launched.preferences.model,null);
    const view=await call(b,'status');
    assert.deepEqual(view.tools,['list_projects','dispatch_project','check_progress','verify_submission','ask_user']);
    // A project cannot redirect the user or receive a device credential.
    mkdirSync(join(b.cwd,'.kiana'),{recursive:true});
    writeFileSync(join(b.cwd,'.kiana','settings.json'),JSON.stringify({pm:{location:'http://127.0.0.1:1'}}));
    const say='请在 Builder 的 gallery 项目检查 README.md 是否存在';
    const reply=JSON.parse(await b.call(['work','-p',say,'--json']));
    const task=reply.tickets[0];
    assert.equal(task.device,a.device.id);
    assert.equal(task.state,'accepted',JSON.stringify(task));
    assert.equal(task.receipt.checks,'passed');
    assert.equal(task.receipt.toolCalls,1);
    assert.equal(a.model.workers,1);
    const same=await call(a,'status');
    assert.equal(same.conversation[0].text,say);
    assert.deepEqual(same.tickets,reply.tickets);
    assert.doesNotMatch(JSON.stringify(same),/PRIVATE_|fixture-key/);
    const missing=await call(b,'send','检查项目','--project','gallery','--device','absent');
    assert.equal(missing.tickets[0].attention,'device_unavailable');
    assert.equal(a.model.workers,1);
    const chosen=await call(a,'choose',missing.tickets[0].taskId,'Builder','gallery','--wait');
    // Read-only questions get the shared answer criterion when no planner model runs.
    assert.equal(chosen.tickets[0].state,'accepted');
    assert.deepEqual(chosen.tickets[0].acceptanceCriteria,['run_answered:non_empty']);
    assert.equal(a.model.workers,2);
    await call(b,'prefer','gallery');

    a.model.action='write';
    const sent=await call(b,'send','生成签收单','--write','--accept','file:reviewed.md exists','--wait');
    const review=sent.tickets[0];
    assert.equal(review.approvals.length,1,JSON.stringify(review));
    // The first card can precede the executor's capability handshake.
    const {requestId:request}=review.approvals[0];
    const instanceId=review.approvals[0].instanceId??await waitFor(async()=>{
      const ticket=(await call(b,'status')).tickets.find(t=>t.taskId===review.taskId);
      return ticket.approvals.find(c=>c.requestId===request)?.instanceId;
    });
    assert.ok(typeof instanceId==='string'&&instanceId.length>0);
    const approve=['work','pm','approve',review.taskId,request];
    const unconfirmed=b.run([...approve,instanceId]);
    assert.notEqual(await unconfirmed.done,0);
    const missingInstance=b.run([...approve,'--confirm']);
    assert.notEqual(await missingInstance.done,0);
    const other=(instanceId[0]==='0'?'1':'0')+instanceId.slice(1);
    const mismatched=b.run([...approve,other,'--confirm']);
    assert.notEqual(await mismatched.done,0);
    assert.equal((await call(b,'status')).tickets[0].approvals[0].instanceId,instanceId);
    const before=Date.now();
    const decision=await call(a,'approve',review.taskId,request,instanceId,'--confirm');
    const submitted=decision.tickets[0];
    assert.equal(submitted.approvals[0].instanceId,instanceId);
    assert.equal(submitted.pendingApprovals.length,1);
    const pending=submitted.pendingApprovals[0];
    assert.equal(pending.requestId,request);
    assert.equal(pending.instanceId,instanceId);
    assert.equal(pending.decision,'once');
    assert.ok(pending.decisionId);
    const applied=await waitFor(async()=>{
      const ticket=(await call(b,'status')).tickets.find(t=>t.taskId===review.taskId);
      return ticket.approvalReceipts?.some(r=>r.requestId===request&&r.decisionId===pending.decisionId&&r.outcome==='applied')&&ticket;
    },2000-(Date.now()-before));
    assert.equal(applied.approvals.length,0);
    assert.equal(applied.pendingApprovals?.length??0,0);
    assert.ok(Date.now()-before<2000,'decision should be visible to another client within two seconds');
    assert.equal((await call(a,'status')).tickets.find(t=>t.taskId===review.taskId).approvals.length,0);
    await waitFor(async()=> (await call(b,'status')).tickets[0].state==='accepted',22000);
    assert.equal(readFileSync(join(a.cwd,'reviewed.md'),'utf8'),'approved');
    const duplicate=b.run([...approve,instanceId,'--confirm']);
    assert.notEqual(await duplicate.done,0);
    assert.equal(a.model.workers,3);
    const offline=b.run(['--offline','work','pm','status']);
    assert.notEqual(await offline.done,0);
    assert.ok(!JSON.stringify(sent).includes(controller.token));

    // Enable the planner explicitly. The fixture observes exactly the
    // bounded input that an account model would receive.
    await call(b,'model','sky-chat');
    const chat=await call(b,'send','下一步你有什么建议？');
    assert.equal(chat.conversation.at(-1).text,'PM_TEST_RESPONSE');
    assert.deepEqual(chat.tickets,(await call(a,'status')).tickets);
    assert.equal(a.model.workers,3);
    const prompt=cloud.calls.at(-1).body;
    assert.equal(prompt.tools,undefined);
    assert.doesNotMatch(JSON.stringify(prompt),/PRIVATE_|fixture-key|requestId|device-session|operator-key/);
    assert.ok(JSON.parse(prompt.messages.at(-1).content).recentFirst.length<=8);
    const refused=b.run(['work','pm','send','PM_INVALID']);
    assert.notEqual(await refused.done,0);
    assert.equal((await call(a,'status')).revision,chat.revision);
    a.model.action='read';
    const proposed=await call(b,'send','PM_PLAN 检查项目说明','--wait');
    const card=proposed.tickets[0];
    assert.equal(card.attention,'confirm_dispatch');
    assert.equal(card.device,null);
    assert.equal(a.model.workers,3);
    const planned=await call(b,'choose',card.taskId,a.device.id,'gallery','--confirm','--wait');
    assert.equal(planned.tickets[0].state,'accepted');
    assert.deepEqual(planned.tickets[0].acceptanceCriteria,['file:README.md exists']);
    assert.equal(a.model.workers,4);
    await call(b,'model','-');
    if(service){
      await service.stop();
      service=await servePM(host);
      await b.call(['config','set','pm.location',service.origin]);
      const after=await call(b,'status');
      assert.equal(after.tickets[0].state,'accepted');
      assert.equal(after.preferences.project,'gallery');
      assert.equal(after.conversation[0].text,say);
      await service.stop();
    }else{
      await promisify(execFile)('python3',['-B',fileURLToPath(new URL('account_pm.py',import.meta.url)),
          process.env.KIANA_TEST_BIN],{cwd:b.cwd,env:b.env,timeout:50000});
    }
    await a.call(['daemon','stop']);
    assert.equal(await worker.done,0);
  });
}
