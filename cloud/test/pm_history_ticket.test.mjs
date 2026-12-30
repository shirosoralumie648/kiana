import {test} from 'node:test';
import assert from 'node:assert/strict';
import {expectWork,startCloud,waitFor} from './fixture.mjs';
import {setup} from './model_fixture.mjs';
import {execFileSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';

test('persistent account history paginates, filters, exports and clears without dropping tickets', {timeout:150000},async t=>{
  const f=await startCloud(t);
  const owner=await f.browser(), other=await f.browser(99);
  const command=async(id,text)=>{
    const reply=await f.send('/api/pm',{...owner,data:{id,action:{type:'message',text}}});
    assert.equal(reply.status,200,await reply.clone().text());
    return reply.json();
  };
  // Safe no-device prompts exercise real planner/application storage.
  for(let index=0;index<36;index++){
    await command('archive-'+index,index===0?'查找历史测试哨兵':'有哪些项目');
  }
  const first=await (await f.send('/api/pm/history',owner)).json();
  assert.equal(first.version,1);
  assert.equal(first.messages.length,30);
  assert.ok(first.before);
  const second=await (await f.send('/api/pm/history?before='+first.before,owner)).json();
  assert.ok(second.messages.every(message=>message.seq<first.before));
  const searched=await (await f.send('/api/pm/history?q='+encodeURIComponent('历史测试哨兵'),owner)).json();
  assert.ok(searched.messages.some(message=>message.text.includes('历史测试哨兵')));
  const exported=await f.send('/api/pm/history/export',owner);
  assert.match(exported.headers.get('content-disposition'),/attachment/);
  assert.ok((await exported.json()).messages.length>64);
  assert.equal((await (await f.send('/api/pm/history',other)).json()).messages.length,0);
  assert.equal((await f.send('/api/pm/history',{...owner,headers:{origin:'https://outside.invalid'}})).status,403);
  const clear=body=>f.send('/api/pm/history/clear',{...owner,method:'POST',data:body});
  assert.equal((await clear({confirmed:false})).status,400);
  assert.equal((await clear({confirmed:true})).status,200);
  assert.equal((await (await f.send('/api/pm/history',owner)).json()).messages.length,0);
});

test('stopped planning cannot dispatch; stale confirmation fails; staged retry links original ticket', {timeout:150000},async t=>{
  const f=await startCloud(t);
  const owner=await f.browser(), other=await f.browser(99);
  const runner=await f.enroll(owner.cookie,'History device');
  const managed=await f.send('/api/devices/self/executor',{token:runner.token,method:'PUT',data:{
    projects:['docs'],capabilities:['filesystem'],allowWrite:false,allowNetwork:false
  }});
  assert.equal(managed.status,200);
  const ws=await f.connect(runner);
  const command=(id,action,revision)=>f.send('/api/pm',{...owner,data:{id,action},
    ...(revision===undefined?{}:{headers:{'X-Kiana-Pm-Revision':String(revision)}})});
  const stop=await f.send('/api/pm/plan/stop',{...owner,data:{id:'stopped'}});
  assert.equal(stop.status,200);
  const action={type:'message',text:'@docs 请检查 README.md 是否存在'};
  assert.equal((await command('stopped',action)).status,409);
  assert.equal(ws.messages.length,0);
  const actual=await command('dispatch',action);
  assert.equal(actual.status,200);
  const result=await actual.json();
  const ticket=result.tickets[0];
  assert.equal((await ws.read('task_dispatch')).taskId,ticket.taskId);
  const path='/api/pm/tickets/'+ticket.taskId;
  assert.equal((await f.send(path,other)).status,404);
  let detail=await (await f.send(path,owner)).json();
  assert.equal(detail.timeline[0].kind,'created');
  assert.equal((await command('stale',{type:'cancel',taskId:ticket.taskId},detail.revision-1)).status,409);
  ws.send({type:'stream_chunk',taskId:ticket.taskId,content:JSON.stringify({
    type:'approval_request',requestId:'approval-1',instanceId:'fixture-instance',ticketId:'local-ticket',project:'docs',
    workId:1,runId:'device-run',tool:'exec',summary:'read-only summary marker',reason:'Confirm fixture step',
    expiresAt:Date.now()+60_000,allowOnce:false,allowTicket:false
  })});
  // The legacy executor receives the probe but does not advertise v2 support.
  await expectWork(ws,ticket.taskId,{type:'approval_capability_probe_v2'});
  detail=await waitFor(async()=>{
    const current=await (await f.send(path,owner)).json();
    return current.ticket.approvals.length===1&&current;
  });
  assert.ok(detail.timeline.some(event=>event.kind==='execution_acknowledged'));
  assert.equal((await command('decide',{type:'decide',taskId:ticket.taskId,requestId:'approval-1',instanceId:'fixture-instance',
    decision:'deny',reason:'这次只留草稿',confirmed:true},detail.revision)).status,200);
  await expectWork(ws,ticket.taskId,{type:'approval_decision',requestId:'approval-1',
    decision:'deny',reason:'这次只留草稿'});
  detail=await (await f.send(path,owner)).json();
  assert.deepEqual(detail.approvalHistory.map(({actorKind,executorDevice,tool,outcome})=>({actorKind,executorDevice,tool,outcome})),
    [{actorKind:'browser',executorDevice:runner.id,tool:'exec',outcome:'deny'}]);
  assert.doesNotMatch(JSON.stringify(detail.approvalHistory),/read-only summary marker|Confirm fixture step/u);
  // The unresolved decision requires a new probe on the replacement connection.
  ws.ws.terminate();
  await ws.closed;
  const resumed=await f.connect(runner);
  await expectWork(resumed,ticket.taskId,{type:'approval_capability_probe_v2'});
  const cancelled=await command('cancel',{type:'cancel',taskId:ticket.taskId},detail.revision);
  assert.equal(cancelled.status,200);
  await waitFor(()=>resumed.messages.length,6000);
  assert.deepEqual(resumed.messages.shift(),{type:'task_cancel',taskId:ticket.taskId});
  detail=await (await f.send(path,owner)).json();
  assert.equal(detail.ticket.state,'cancelled');
  assert.ok(detail.timeline.some(event=>event.kind==='state_changed'&&event.detail==='cancelled'));
  const newRun=await command('rerun',{
    type:'redispatch',taskId:ticket.taskId,objective:ticket.objective,project:'docs',
    acceptanceCriteria:ticket.acceptanceCriteria,access:'read',network:false,confirmed:true
  },detail.revision);
  assert.equal(newRun.status,200,await newRun.clone().text());
  const next=await (await f.send('/api/pm/tickets/pm-rerun-0',owner)).json();
  assert.equal(next.ticket.state,'queued');
  assert.equal(next.ticket.device,null);
  assert.equal(next.redispatchedFrom.taskId,ticket.taskId);
  assert.equal((await (await f.send(path,owner)).json()).ticket.state,'cancelled');

  const revision=(await (await f.send('/api/pm',owner)).json()).revision;
  const bulk=(account,ids,expectedRevision)=>f.send('/api/pm/tickets/cancel-queued',{...account,data:{
    taskIds:ids,expectedRevision,confirmed:true
  }});
  assert.equal((await bulk(other,['pm-rerun-0'],revision)).status,409);
  assert.equal((await bulk(owner,['pm-rerun-0',ticket.taskId],revision)).status,409);
  assert.equal((await bulk(owner,['pm-rerun-0'],revision-1)).status,409);
  assert.equal((await (await f.send('/api/pm/tickets/pm-rerun-0',owner)).json()).ticket.state,'queued');
  assert.equal((await bulk(owner,['pm-rerun-0'],revision)).status,200);
  assert.equal((await (await f.send('/api/pm/tickets/pm-rerun-0',owner)).json()).ticket.state,'cancelled');
});

test('real local D1 serves bounded history pages on ten thousand archived rows', {timeout:150000},async t=>{
  const f=await startCloud(t);
  const owner=await f.browser(), other=await f.browser(99);
  const stored=await f.send('/api/pm',{...owner,data:{id:'archive-seed',action:{type:'message',text:'有哪些项目'}}});
  assert.equal(stored.status,200,await stored.clone().text());
  // No test-only Worker endpoint. Fill the dedicated local database using
  // Wrangler, then exercise the normal authenticated production route.
  const sql=`WITH RECURSIVE numbers(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM numbers WHERE n<10000)
   INSERT INTO pm_console_messages(desk,revision,position,at,role,text)
   SELECT desk,0,n,${Date.now()},'user',printf('synthetic archive row %05d',n)
   FROM (SELECT desk FROM pm_console_snapshots_v3 LIMIT 1),numbers ORDER BY n`;
  const cwd=fileURLToPath(new URL('..',import.meta.url));
  const wrangler=fileURLToPath(new URL('../node_modules/wrangler/bin/wrangler.js',import.meta.url));
  const env={...process.env,WRANGLER_SEND_METRICS:'false',CLOUDFLARE_LOAD_DEV_VARS_FROM_DOT_ENV:'false'};
  for(const key of ['CLOUDFLARE_API_TOKEN','CLOUDFLARE_ACCOUNT_ID','CLOUDFLARE_API_KEY','CLOUDFLARE_EMAIL'])delete env[key];
  execFileSync(process.execPath,[wrangler,'d1','execute','DB','--local','--persist-to',f.state,'--config',f.config,'--command',sql],
    {cwd,env,timeout:60000,stdio:['ignore','pipe','pipe']});
  const first=await (await f.send('/api/pm/history',owner)).json();
  assert.equal(first.messages.length,30);
  assert.match(first.messages[0].text,/10000/u);
  const paged=await (await f.send('/api/pm/history?before='+first.before,owner)).json();
  assert.equal(paged.messages.length,30);
  assert.ok(paged.messages.every(message=>message.seq<first.before));
  const lookup=await (await f.send('/api/pm/history?q=synthetic%20archive%20row%2000001',owner)).json();
  assert.equal(lookup.messages.length,1);
  const unrelated=await (await f.send('/api/pm/history',other)).json();
  assert.deepEqual(unrelated.messages,[]);
});

test('stopping a pending real model response prevents dispatch and duplicate inference', {timeout:150000},async t=>{
  let started=false;
  let release;
  const barrier=new Promise(resolve=>{release=resolve;});
  const f=await setup(t,10,{},async query=>{
    if(query.includes('PM_PLAN')){
      started=true;
      await barrier;
    }
  });
  t.after(()=>release());
  const owner=await f.browser();
  const runner=await f.enroll(owner.cookie,'Planning fixture');
  await f.send('/api/devices/self/executor',{token:runner.token,method:'PUT',data:{
    projects:['docs'],capabilities:['filesystem'],allowWrite:false,allowNetwork:false
  }});
  const socket=await f.connect(runner);
  const command=(id,action)=>f.send('/api/pm',{...owner,data:{id,action}});
  assert.equal((await command('model',{type:'model',model:'sky-chat'})).status,200);
  const action={type:'message',project:'docs',text:'PM_PLAN 检查 README.md'};
  const task=command('slow-plan',action);
  await waitFor(()=>started);
  assert.equal((await command('slow-plan',action)).status,409);
  assert.equal((await f.send('/api/pm/plan/stop',{...owner,data:{id:'slow-plan'}})).status,200);
  release();
  assert.equal((await task).status,409);
  const result=await (await f.send('/api/pm',owner)).json();
  assert.ok(!result.tickets.some(ticket=>ticket.taskId.startsWith('pm-slow-plan-')));
  assert.equal(socket.messages.length,0);
  assert.equal(f.calls.filter(call=>JSON.stringify(call.body).includes('PM_PLAN')).length,1);
});

test('browser expiry clears visible conversation and restores only the owner tab draft', {
  skip:!process.env.KIANA_PLAYWRIGHT,timeout:120000
},async t=>{
  const f=await startCloud(t);
  const owner=await f.browser(), other=await f.browser(99);
  const response=await f.send('/api/pm',{...owner,data:{id:'browser-history',action:{type:'message',text:'有哪些项目'}}});
  assert.equal(response.status,200);
  const engine=process.env.KIANA_WEB_ENGINE||'chromium';
  const playwright=await import(process.env.KIANA_PLAYWRIGHT);
  const browser=await playwright[engine].launch(process.env.KIANA_CHROME?{executablePath:process.env.KIANA_CHROME}:{});
  t.after(()=>browser.close());
  const context=await browser.newContext({viewport:{width:360,height:740}});
  const page=await context.newPage();
  const install=async account=>{
    const [name,value]=account.cookie.split('=');
    await context.addCookies([{name,value,url:f.origin}]);
  };
  await install(owner);
  await page.goto(f.origin+'/pm');
  const editor=page.locator('#composer textarea');
  await editor.waitFor();
  await editor.fill('这是一条还没发出去的草稿');
  await page.reload();
  await editor.waitFor();
  assert.equal(await editor.inputValue(),'这是一条还没发出去的草稿');
  assert.match(await page.locator('#messages').textContent(),/有哪些项目/u);

  // Invalidate the same real session, then let the browser discover expiration.
  assert.equal((await f.send('/api/auth/logout',{...owner,method:'POST'})).status,204);
  await page.reload();
  await page.locator('#access').waitFor({state:'visible'});
  assert.equal(await page.locator('#messages').textContent(),'');
  assert.equal(await editor.inputValue(),'');
  await install(other);
  await page.reload();
  await editor.waitFor();
  assert.equal(await editor.inputValue(),'');
  const returned=await f.browser();
  await install(returned);
  await page.reload();
  await editor.waitFor();
  assert.equal(await editor.inputValue(),'这是一条还没发出去的草稿');
  await page.locator('#pm-draft').uncheck();
  await page.reload();
  await editor.waitFor();
  assert.equal(await editor.inputValue(),'');
  assert.equal(await page.locator('#pm-draft').isChecked(),false);
  assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth),true);
});

test('rich text displays unsafe tags, protocols and remote images as text', {
  skip:!process.env.KIANA_PLAYWRIGHT,timeout:120000
},async t=>{
  const f=await startCloud(t);
  const engine=process.env.KIANA_WEB_ENGINE||'chromium';
  const playwright=await import(process.env.KIANA_PLAYWRIGHT);
  const browser=await playwright[engine].launch(process.env.KIANA_CHROME?{executablePath:process.env.KIANA_CHROME}:{});
  t.after(()=>browser.close());
  const page=await browser.newPage({viewport:{width:360,height:740}});
  await page.goto(f.origin+'/pm');
  const result=await page.evaluate(()=>{
    const text=['# Heading','<img src=none onerror=bad()>','<script>bad()</script>',
      '![avatar](https://example.invalid/image.png)','[bad](javascript:alert(1))',
      '[good](/pm)','```sh','printf hello','```','- first','- second',
      '| Column | Status |','| --- | --- |','| Value | done |','x'.repeat(500)].join('\n');
    const articles=document.createElement('section');
    articles.append(window.pmMarkdown(text));
    return {text:articles.textContent,scripts:articles.querySelectorAll('script,img,[onerror]').length,
      links:[...articles.querySelectorAll('a')].map(link=>link.getAttribute('href')),
      code:articles.querySelector('pre code')?.textContent,lists:articles.querySelectorAll('ul li').length,
      tables:articles.querySelectorAll('table').length};
  });
  assert.equal(result.scripts,0);
  assert.deepEqual(result.links,['/pm']);
  assert.equal(result.code,'printf hello');
  assert.equal(result.lists,2);
  assert.equal(result.tables,1);
  assert.match(result.text,/<script>bad\(\)<\/script>/u);
  assert.match(result.text,/https:\/\/example.invalid\/image.png/u);
});
