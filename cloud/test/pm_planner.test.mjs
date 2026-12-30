import {test} from 'node:test';
import assert from 'node:assert/strict';
import {setup} from './model_fixture.mjs';
import {executor} from './executor.mjs';
import {waitFor} from './fixture.mjs';

test('account PM splits one sentence, waits for card review, then routes to two real executors',
  {skip:!process.env.KIANA_TEST_BIN,timeout:160000},async t=>{
    const cloud=await setup(t,12);
    const owner=await cloud.browser();
    const a=await executor(t,cloud,owner);
    const b=await executor(t,cloud,owner,'billing','Accounts');
    for(const site of [a,b])await site.call(['config','set','pm.location','cloud']);
    const left=await a.start('--project-description','gallery=相册');
    const right=await b.start('--allow-write','--allow-execute','--project-description','billing=发票服务');
    const call=async(site,...args)=>JSON.parse(await site.call(['work','pm',...args,'--json']));
    await call(a,'model','sky-chat');
    const msg='检查 gallery 的 README，再跑一下 billing 的测试';
    const planned=await call(b,'send',msg,'--wait');
    const context=JSON.parse(cloud.calls.at(-1).body.messages.at(-1).content);
    assert.equal(context.projects.find(p=>p.project==='billing').description,'发票服务');
    assert.ok(!JSON.stringify(context).includes(a.cwd));
    assert.equal(planned.tickets.length,2);
    const [execute,read]=planned.tickets;
    for(const [ticket,device] of [[execute,b.device],[read,a.device]]){
      assert.equal(ticket.attention,'confirm_dispatch');
      assert.equal(ticket.device,null);
      assert.equal(ticket.plan.suggestedDevice,device.id);
      assert.equal(ticket.choices[0].device,device.id);
    }
    assert.equal(execute.access,'execute');
    assert.equal(read.access,'read');
    const unconfirmed=a.run(['work','pm','choose',execute.taskId,b.device.id,'billing']);
    assert.notEqual(await unconfirmed.done,0);
    assert.equal(b.model.workers+a.model.workers,0);
    const confirm=async(site,ticket,target)=>
      (await call(site,'choose',ticket.taskId,target.device.id,ticket.project,'--confirm','--wait'))
        .tickets.find(t=>t.taskId===ticket.taskId);
    assert.equal((await confirm(b,read,a)).state,'accepted');
    assert.equal(b.model.workers,0);
    // Only the on-device worker chooses a command. The account sends
    // a typed objective and cannot push any command to the shell.
    b.model.action='bash';
    b.model.args={command:"test -s README.md && printf 'BILLING_TEST_OK\\n'"};
    let ran=await confirm(a,execute,b);
    if(ran.approvals.length){
      assert.equal(ran.approvals.length,1);
      assert.equal(ran.approvals[0].tool,'bash');
      const {requestId}=ran.approvals[0];
      const instanceId=ran.approvals[0].instanceId??await waitFor(async()=>{
        const ticket=(await call(a,'status')).tickets.find(t=>t.taskId===execute.taskId);
        return ticket.approvals.find(c=>c.requestId===requestId)?.instanceId;
      });
      assert.ok(typeof instanceId==='string'&&instanceId.length>0);
      const done=await call(a,'approve',ran.taskId,requestId,instanceId,'--confirm','--wait');
      ran=done.tickets.find(t=>t.taskId===execute.taskId);
      assert.equal(ran.state,'accepted',JSON.stringify(ran));
      assert.equal(ran.approvals.length,0);
      const applied=ticket=>ticket.approvalReceipts?.some(r=>r.requestId===requestId&&r.outcome==='applied');
      if(!applied(ran))await waitFor(async()=>applied((await call(a,'status')).tickets.find(t=>t.taskId===execute.taskId)));
    }
    assert.equal(ran.device,b.device.id);
    assert.equal(ran.state,'accepted',JSON.stringify(ran));
    assert.ok(b.model.calls.some(tools=>tools.includes('bash')));
    assert.match(JSON.stringify(b.model.results),/BILLING_TEST_OK/);
    assert.equal(a.model.workers,1);
    assert.equal(b.model.workers,1);
    await call(b,'auto-read','on');
    const wrong=(await call(a,'send','错配设备')).tickets[0];
    assert.equal(wrong.attention,'suggestion_project');
    assert.equal(wrong.device,null);
    assert.match(wrong.plan.routingNote,/未登记/);
    const automatic=await call(b,'send','看看相册','--wait');
    assert.equal(automatic.tickets[0].device,a.device.id);
    assert.equal(automatic.tickets[0].state,'accepted');
    await waitFor(()=>a.model.workers===2);
    assert.equal(b.model.workers,1);
    for (const [site,worker] of [[a,left],[b,right]]) {
      await site.call(['daemon','stop']);
      assert.equal(await worker.done,0);
    }
  });

test('account PM settings and proposal confirmation from a phone',
  {skip:!process.env.KIANA_TEST_BIN||!process.env.KIANA_PLAYWRIGHT,timeout:120000},async t=>{
    const cloud=await setup(t,8);
    const owner=await cloud.browser();
    const a=await executor(t,cloud,owner);
    await a.call(['config','set','pm.location','cloud']);
    const running=await a.start('--project-description','gallery=相册');
    const {chromium}=await import(process.env.KIANA_PLAYWRIGHT);
    const browser=await chromium.launch(process.env.KIANA_CHROME
      ? {executablePath:process.env.KIANA_CHROME} : {channel:'chromium'});
    t.after(()=>browser.close());
    const ctx=await browser.newContext({viewport:{width:390,height:844},locale:'zh-CN',isMobile:true,hasTouch:true});
    const p=await ctx.newPage();
    p.setDefaultTimeout(14000);
    const errors=[];
    p.on('pageerror',e=>errors.push(e.message));
    await p.goto(cloud.origin+'/pm');
    await p.locator('#login').tap();
    await p.locator('#composer').waitFor();
    await p.locator('#settings').tap();
    assert.equal(await p.locator('#auto-read').inputValue(),'off');
    await p.locator('#planner').selectOption('sky-chat');
    await p.locator('#mode').filter({hasText:'sky-chat'}).waitFor({state:'attached'});
    await p.locator('#close').tap();
    await p.locator('#composer textarea').fill('看看相册');
    await p.locator('#send').tap();
    const assign=p.getByRole('button',{name:/派给 Builder/});
    await assign.tap();
    await p.locator('#decision').waitFor();
    const details=await p.locator('#review-body').textContent();
    for(const label of ['gallery','Builder','只读','项目登记与任务相符','README.md'])assert.ok(details.includes(label));
    assert.equal(a.model.workers,0);
    await p.locator('#review-body').evaluate(el=>el.scrollTop=el.scrollHeight);
    await p.locator('#confirm').tap();
    const snapshot=async()=>JSON.parse(await a.call(['work','pm','status','--json']));
    await waitFor(async()=> (await snapshot()).tickets[0].state==='accepted',30000);
    await p.locator('#settings').tap();
    await p.locator('#auto-read').selectOption('on');
    await waitFor(async()=> (await snapshot()).preferences.autoRead);
    assert.deepEqual(errors,[]);
    await a.call(['daemon','stop']);
    assert.equal(await running.done,0);
  });

test('a deployment default planner is shown and can be turned off from the settings dialog',
  {skip:!process.env.KIANA_TEST_BIN||!process.env.KIANA_PLAYWRIGHT,timeout:120000},async t=>{
    const cloud=await setup(t,8,{PM_DEFAULT_MODEL:'sky-chat'});
    const owner=await cloud.browser();
    const a=await executor(t,cloud,owner);
    await a.call(['config','set','pm.location','cloud']);
    const running=await a.start('--project-description','gallery=相册');
    const {chromium}=await import(process.env.KIANA_PLAYWRIGHT);
    const browser=await chromium.launch(process.env.KIANA_CHROME
      ? {executablePath:process.env.KIANA_CHROME} : {channel:'chromium'});
    t.after(()=>browser.close());
    const ctx=await browser.newContext({viewport:{width:390,height:844},locale:'zh-CN',isMobile:true,hasTouch:true});
    const p=await ctx.newPage();
    p.setDefaultTimeout(14000);
    await p.goto(cloud.origin+'/pm');
    await p.locator('#login').tap();
    await p.locator('#composer').waitFor();
    await p.locator('#mode').filter({hasText:'sky-chat'}).waitFor({state:'attached'});
    await p.locator('#settings').tap();
    await p.locator('#planner-off').tap();
    const snapshot=async()=>JSON.parse(await a.call(['work','pm','status','--json']));
    await waitFor(async()=> (await snapshot()).preferences.modelDisabled===true,30000);
    assert.equal((await snapshot()).preferences.model,null);
    await p.locator('#mode').filter({hasText:'任务由你授权的设备执行'}).waitFor({state:'attached'});
    await p.locator('#close').tap();
    await a.call(['daemon','stop']);
    assert.equal(await running.done,0);
  });
