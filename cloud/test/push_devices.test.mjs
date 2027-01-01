import {test} from 'node:test';
import assert from 'node:assert/strict';
import {expectWork,waitFor} from './fixture.mjs';
import {pushFixture} from './push_fixture.mjs';

test('trusted push device survives expired login and stops on revoke', {timeout:120000}, async t=>{
  const f=await pushFixture(t);
  const path='/api/pm/push';
  const owner=await f.browser();
  const post=(auth,data)=>f.send(path,{...auth,data});
  const trusted=await post(owner,{endpoint:f.endpoint,trust:true,name:'常用手机',platform:'ios'});
  assert.equal(trusted.status,200,await trusted.clone().text());
  const trustedBody=await trusted.json();
  assert.equal(trustedBody.enabled,true);
  assert.equal(trustedBody.trusted,true);
  assert.equal(trustedBody.publicKey,f.publicKey);
  const set=trusted.headers.getSetCookie().find(v=>v.startsWith('kiana_push='));
  assert.ok(set,'trust must set kiana_push cookie');
  assert.match(set,/Path=\/; Max-Age=7776000; HttpOnly; SameSite=Lax/);
  const pushCookie=set.split(';')[0];
  const token=pushCookie.slice('kiana_push='.length);
  assert.equal(trustedBody.devices.length,1);
  const listed=trustedBody.devices[0];
  assert.equal(listed.name,'常用手机');
  assert.equal(listed.platform,'ios');
  assert.equal(listed.current,true);
  assert.equal(listed.lastDeliveredAt,null);
  assert.equal(trustedBody.filters.approval,true);
  assert.equal(trustedBody.filters.quietEnabled,false);
  assert.ok(!JSON.stringify(trustedBody).includes(f.endpoint));
  assert.ok(!JSON.stringify(trustedBody).includes(token));
  // 设备令牌只能读取状态，不能改动设置或发送测试通知。
  assert.equal((await f.send(path,{cookie:pushCookie,data:{test:true}})).status,401);

  // 浏览器登录失效后，常用设备凭自己的 cookie 仍可读取唤醒内容。
  const out=await f.send('/api/auth/logout',{...owner,data:{}});
  assert.equal(out.status,204);
  assert.equal((await f.send(path,owner)).status,401);
  const statusRes=await f.send(path,{cookie:pushCookie});
  assert.equal(statusRes.status,200);
  const status=await statusRes.json();
  assert.equal(status.enabled,true);
  assert.equal(status.trusted,true);
  assert.equal(status.publicKey,f.publicKey);
  assert.equal(status.filters.approval,true);
  assert.equal(status.devices.length,1);
  assert.equal(status.devices[0].current,true);
  assert.ok(statusRes.headers.getSetCookie()
    .some(v=>v.startsWith('kiana_push=')&&v.includes('Max-Age=7776000')));

  // 重新登录的浏览器可以向常用设备发一条测试通知。
  const browser=await f.browser();
  // 常用设备也能开关额度提醒，不再说它没订阅。
  const both={cookie:browser.cookie+'; '+pushCookie};
  const quota='/api/usage/quota/push';
  assert.equal((await (await f.send(quota,both)).json()).enabled,false);
  const opted=await f.send(quota,{...both,method:'PUT',data:{enabled:true}});
  assert.equal(opted.status,200,await opted.clone().text());
  assert.equal((await opted.json()).enabled,true);
  assert.equal((await (await f.send(quota,both)).json()).enabled,true);
  // 没订阅过的浏览器仍要先开通知。
  assert.equal((await f.send(quota,{cookie:browser.cookie,method:'PUT',data:{enabled:true}})).status,409);
  const testRes=await post({cookie:browser.cookie+'; '+pushCookie},{test:true});
  assert.equal(testRes.status,200,await testRes.clone().text());
  const testBody=await testRes.json();
  assert.equal(testBody.test,false);
  assert.ok(testBody.lastDeliveredAt>0);
  await waitFor(()=>f.messages.length===1||f.errors.length);
  assert.deepEqual(f.messages,['/device-phone']);
  assert.deepEqual(f.errors,[]);
  const wakeRes=await f.send(path+'?wake=2',{cookie:pushCookie});
  assert.equal(wakeRes.status,200);
  const wake=await wakeRes.json();
  assert.equal(wake.test,true);
  // Trust belongs to the device status. The worker receives only the wake claim.
  assert.equal(wake.trusted,undefined);
  assert.equal(wake.enabled,true);
  assert.equal(wake.wakeClaimed,true);
  assert.match(wake.claimId,/^[a-zA-Z0-9_-]{43}$/u);
  assert.match(wake.claimVersion,/^[a-zA-Z0-9_-]{43}$/u);
  assert.equal(wake.items.length,0);
  assert.equal(wake.filters,undefined);
  assert.equal(wake.devices,undefined);
  // A concurrent/repeated read cannot consume the same claim twice.
  const expectNoClaim=async()=>{
    const response=await f.send(path+'?wake=2',{cookie:pushCookie});
    assert.equal(response.status,200);
    const body=await response.json();
    assert.equal(body.enabled,true);
    assert.equal(body.wakeClaimed,false);
    assert.equal(body.claimId,undefined);
    assert.equal(body.claimVersion,undefined);
    assert.equal(body.test,undefined);
  };
  await expectNoClaim();
  const ack={cookie:pushCookie,data:{ackClaim:wake.claimId,ackVersion:wake.claimVersion}};
  assert.equal((await f.send(path+'?ack=1',ack)).status,200);
  assert.equal((await f.send(path+'?ack=1',ack)).status,409);
  await expectNoClaim();

  // 在电脑上撤销这台手机后，令牌立即失效并记入账号安全事件。
  const revokeRes=await post(browser,{revoke:listed.id});
  assert.equal(revokeRes.status,200,await revokeRes.clone().text());
  const revoked=await revokeRes.json();
  assert.equal(revoked.enabled,false);
  assert.equal(revoked.trusted,false);
  assert.equal(revoked.devices.length,0);
  assert.equal((await f.send(path,{cookie:pushCookie})).status,401);
  const security=await (await f.send('/api/account/security',{cookie:browser.cookie})).json();
  assert.ok(security.events.some(event=>event.kind==='push_revoked'&&event.object===listed.id));

  // 撤销后的下一条审批不再发送；重新订阅后才恢复送达。
  const executor=await f.enroll(browser.cookie,'Runner');
  await f.send('/api/devices/self/executor',{token:executor.token,method:'PUT',
    data:{projects:['docs'],capabilities:['filesystem'],allowWrite:false,allowNetwork:false}});
  const socket=await f.connect(executor);
  const approve=async(id,ticket,request)=>{
    const res=await f.send('/api/pm',{...browser,data:{id,action:{type:'message',text:'@docs 请检查 README.md 是否存在'}}});
    assert.equal(res.status,200);
    const taskId=(await socket.read('task_dispatch')).taskId;
    socket.send({type:'stream_chunk',taskId,content:JSON.stringify({
      type:'approval_request',workId:1,ticketId:ticket,requestId:request,runId:'run-'+id,
      tool:'read',project:'docs',summary:'check readme',reason:'read',allowOnce:true,allowTicket:false,
      expiresAt:Date.now()+60000
    })});
    await expectWork(socket,taskId,{type:'approval_capability_probe_v2'});
  };
  await approve('revoked','ticket-revoked','ask-revoked');
  await new Promise(resolve=>setTimeout(resolve,800));
  assert.equal(f.messages.length,1);
  const resub=await post(browser,{endpoint:f.endpoint});
  assert.equal(resub.status,200,await resub.clone().text());
  assert.equal((await resub.json()).trusted,false);
  await approve('after','ticket-after','ask-after');
  await waitFor(()=>f.messages.length===2||f.errors.length);
  await new Promise(resolve=>setTimeout(resolve,800));
  assert.equal(f.messages.length,2);
  assert.deepEqual(f.errors,[]);
});

test('push filters gate categories and projects and quiet hours defer approvals',
  {timeout:120000}, async t=>{
  const f=await pushFixture(t);
  const path='/api/pm/push';
  const owner=await f.browser();
  const send=async data=>{
    const res=await f.send(path,{...owner,data});
    assert.equal(res.status,200,await res.clone().text());
    return res.json();
  };
  const get=async()=>await (await f.send(path,owner)).json();
  assert.equal((await send({endpoint:f.endpoint})).enabled,true);
  const filtered=await send({filters:{accepted:false,projects:['docs']}});
  assert.equal(filtered.filters.approval,true);
  assert.equal(filtered.filters.accepted,false);
  assert.equal(filtered.filters.review,true);
  assert.deepEqual(filtered.filters.projects,['docs']);
  assert.equal(filtered.filters.quietEnabled,false);
  assert.equal(filtered.filters.urgentExempt,true);
  assert.deepEqual((await get()).filters,filtered.filters);
  for(const bad of [{quietEnabled:true},{projects:['../escape']},{quietStart:1440},
    {quietStart:600,quietEnd:600}]){
    const res=await f.send(path,{...owner,data:{filters:bad}});
    assert.equal(res.status,400,JSON.stringify(bad));
  }

  const device=await f.enroll(owner.cookie,'Builder');
  await f.send('/api/devices/self/executor',{token:device.token,method:'PUT',
    data:{projects:['docs'],capabilities:['filesystem'],allowWrite:false,allowNetwork:false}});
  const socket=await f.connect(device);
  const start=async id=>{
    const res=await f.send('/api/pm',{...owner,data:{id,action:{type:'message',text:'@docs 请检查 README.md 是否存在'}}});
    assert.equal(res.status,200);
    return (await socket.read('task_dispatch')).taskId;
  };
  const complete=async id=>{
    const taskId=await start(id);
    socket.send({type:'task_terminal',taskId,status:'completed',output:{
      state:'accepted',ticketId:'work-'+id,receipt:{workId:1,runId:'run-'+id,checks:'passed',
        checkResults:[{family:'file_exists',status:'passed'}]}}});
    assert.equal(JSON.parse((await socket.read('stream_chunk')).content).type,'task_ack');
  };

  // 类别关闭时完成不唤醒；重新开启后只唤醒一次。
  await complete('hidden');
  await send({filters:{accepted:true,projects:['docs']}});
  await complete('shown');
  await waitFor(()=>f.messages.length===1||f.errors.length);
  await new Promise(resolve=>setTimeout(resolve,800));
  assert.equal(f.messages.length,1);

  // 项目白名单只放行列出的项目。
  await send({filters:{projects:['other']}});
  await complete('other-project');
  await send({filters:{projects:['docs']}});
  await complete('docs-project');
  await waitFor(()=>f.messages.length===2||f.errors.length);
  await new Promise(resolve=>setTimeout(resolve,800));
  assert.equal(f.messages.length,2);

  // 免打扰时段内普通审批先暂存；开启紧急审批例外后立即送达。
  const minute=Math.floor(Date.now()/60000)%1440;
  const quietStart=(minute+1430)%1440;
  const quietEnd=(minute+10)%1440;
  const quiet=await send({filters:{projects:[],accepted:true,approval:true,review:true,
    quietEnabled:true,quietStart,quietEnd,quietOffset:0,urgentExempt:false}});
  assert.equal(quiet.filters.quietEnabled,true);
  assert.equal(quiet.filters.quietStart,quietStart);
  assert.equal(quiet.filters.quietEnd,quietEnd);
  assert.equal(quiet.filters.urgentExempt,false);
  const before=await get();
  const quietTask=await start('quiet');
  socket.send({type:'stream_chunk',taskId:quietTask,content:JSON.stringify({
    type:'approval_request',workId:1,ticketId:'quiet-ticket',requestId:'ask-quiet',runId:'run-quiet',
    tool:'read',project:'docs',summary:'check readme',reason:'read',allowOnce:true,allowTicket:false,
    expiresAt:Date.now()+60000
  })});
  const deferred=await waitFor(async()=>{
    const current=await get();
    return current.event==='approval'&&current.revision>before.revision?current:undefined;
  });
  assert.equal(deferred.urgent,null);
  assert.equal(deferred.deliveryCount,0);
  await new Promise(resolve=>setTimeout(resolve,800));
  assert.equal(f.messages.length,2);
  await send({filters:{urgentExempt:true}});
  const exemptTask=await start('quiet-exempt');
  socket.send({type:'stream_chunk',taskId:exemptTask,content:JSON.stringify({
    type:'approval_request',workId:1,ticketId:'exempt-ticket',requestId:'ask-exempt',runId:'run-exempt',
    tool:'read',project:'docs',summary:'check readme',reason:'read',allowOnce:true,allowTicket:false,
    expiresAt:Date.now()+60000
  })});
  await waitFor(()=>f.messages.length===3||f.errors.length);
  const urgent=await get();
  assert.equal(urgent.event,'approval');
  assert.equal(urgent.urgent,'approval');
  assert.ok(urgent.items.some(item=>item.kind==='approval'&&item.ticketId===exemptTask));
  const cleared=await send({filters:{quietEnabled:false}});
  assert.equal(cleared.filters.quietEnabled,false);
  assert.equal(cleared.filters.quietStart,null);
  assert.equal(cleared.filters.quietEnd,null);
  assert.deepEqual(f.errors,[]);
});

test('reconnecting a trusted browser keeps its own pause and delivery preferences',
  {timeout:120000},async t=>{
  const f=await pushFixture(t);
  const browser=await f.browser();
  const path='/api/pm/push';
  const first=await f.send(path,{...browser,data:{endpoint:f.endpoint,trust:true,name:'演示电脑',platform:'desktop'}});
  assert.equal(first.status,200,await first.clone().text());
  const original=await first.json();
  const pushCookie=first.headers.getSetCookie().find(v=>v.startsWith('kiana_push=')).split(';')[0];
  const auth={cookie:browser.cookie+'; '+pushCookie};
  const post=async data=>{
    const response=await f.send(path,{...auth,data});
    assert.equal(response.status,200,await response.clone().text());
    return response.json();
  };
  const until=Date.now()+60000;
  await post({preference:'digest'});
  await post({pauseUntil:until});
  const reconnected=await post({endpoint:f.endpoint+'-reconnected',trust:true,name:'演示电脑',platform:'desktop'});
  assert.equal(reconnected.pauseUntil,until);
  assert.equal(reconnected.combine,true);
  assert.equal(reconnected.devices.find(device=>device.current).id,original.devices.find(device=>device.current).id);
  assert.ok(!JSON.stringify(reconnected).includes(f.endpoint));
  assert.equal((await post({pauseUntil:0})).pauseUntil,0);
  assert.deepEqual(f.messages,[]);
});

test('legacy upgrade does not silently erase a paused subscription',
  {timeout:120000},async t=>{
  const f=await pushFixture(t);
  const browser=await f.browser();
  const path='/api/pm/push';
  const send=data=>f.send(path,{...browser,data});
  assert.equal((await send({endpoint:f.endpoint})).status,200);
  const until=Date.now()+60000;
  assert.equal((await send({pauseUntil:until})).status,200);
  const rejected=await send({endpoint:f.endpoint,trust:true,name:'电脑',platform:'desktop'});
  assert.equal(rejected.status,409,await rejected.clone().text());
  assert.equal((await rejected.json()).error,'push_legacy_reset_required');
  const status=await (await f.send(path,browser)).json();
  assert.equal(status.pauseUntil,until);
  assert.equal(status.enabled,true);
  assert.equal(status.trusted,false);
  assert.equal((await send({pauseUntil:0})).status,200);
  assert.equal((await send({endpoint:null})).status,200);
  const upgraded=await send({endpoint:f.endpoint,trust:true,name:'电脑',platform:'desktop'});
  assert.equal(upgraded.status,200,await upgraded.clone().text());
  assert.equal((await upgraded.json()).trusted,true);
  assert.deepEqual(f.messages,[]);
});

test('legacy wake client consumes once without requiring an ACK',
  {timeout:120000},async t=>{
  const f=await pushFixture(t);
  const browser=await f.browser();
  const path='/api/pm/push';
  assert.equal((await f.send(path,{...browser,data:{endpoint:f.endpoint}})).status,200);
  assert.equal((await f.send(path,{...browser,data:{test:true}})).status,200);
  await waitFor(()=>f.messages.length===1);
  const first=await (await f.send(path+'?wake=1',browser)).json();
  assert.equal(first.test,true);
  assert.equal(first.claimId,undefined);
  const second=await (await f.send(path+'?wake=1',browser)).json();
  assert.equal(second.wakeClaimed,false);
  assert.deepEqual(f.messages,['/device-phone']);
});

test('a different browser cannot take an existing push endpoint',
  {timeout:120000},async t=>{
  const f=await pushFixture(t);
  const owner=await f.browser(), other=await f.browser(99);
  const path='/api/pm/push';
  assert.equal((await f.send(path,{...owner,data:{endpoint:f.endpoint}})).status,200);
  const until=Date.now()+60000;
  assert.equal((await f.send(path,{...owner,data:{pauseUntil:until}})).status,200);
  for(const data of [{endpoint:f.endpoint},{endpoint:f.endpoint,trust:true,name:'其他浏览器',platform:'desktop'}]){
    const response=await f.send(path,{...other,data});
    assert.equal(response.status,409,await response.clone().text());
    assert.equal((await response.json()).error,'push_endpoint_in_use');
  }
  const original=await (await f.send(path,owner)).json();
  assert.equal(original.enabled,true);
  assert.equal(original.pauseUntil,until);
  assert.deepEqual(f.messages,[]);
});
