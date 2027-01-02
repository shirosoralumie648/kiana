import {test} from 'node:test';
import assert from 'node:assert/strict';
import {expectWork,waitFor} from './fixture.mjs';
import {pushFixture} from './push_fixture.mjs';

const readWork=(socket,taskId,type)=>waitFor(()=>{
  const index=socket.messages.findIndex(m=>m.type==='stream_chunk'&&m.taskId===taskId&&JSON.parse(m.content).type===type);
  if(index<0)return;
  return JSON.parse(socket.messages.splice(index,1)[0].content);
});

test('VAPID wake is scoped, payload-free, deduplicated and removed on revocation', {timeout:120000},async t=>{
  const f=await pushFixture(t);
  const owner=await f.browser();
  const device=await f.enroll(owner.cookie,'Site');
  const path='/api/pm/push';
  const get=async (auth=owner)=>await (await f.send(path,auth)).json();
  assert.equal((await get()).enabled,false);
  assert.equal((await get()).publicKey,f.publicKey);
  const subscribe=endpoint=>f.send(path,{...owner,data:{endpoint}});
  assert.equal((await f.send(path,{token:device.token})).status,403);
  assert.equal((await subscribe('http://127.0.0.1:1/nope')).status,403);
  assert.equal((await subscribe('https://fcm.googleapis.com.invalid/subscription')).status,403);
  assert.equal((await subscribe(f.endpoint)).status,200);
  assert.equal((await subscribe(f.endpoint)).status,200);
  assert.equal((await get()).enabled,true);
  assert.equal((await get(await f.browser())).enabled,false);
  assert.equal((await get(await f.browser(99))).enabled,false);
  await f.send('/api/devices/self/executor',{token:device.token,method:'PUT',
    data:{projects:['docs'],capabilities:['filesystem'],allowWrite:false,allowNetwork:false}});
  const socket=await f.connect(device);
  const command=async id=>{
    const res=await f.send('/api/pm',{...owner,data:{id,action:{type:'message',text:'@docs 核对 readme'}}});
    assert.equal(res.status,200);return (await socket.read('task_dispatch')).taskId;
  };
  const id=await command('one');
  const approval={type:'stream_chunk',taskId:id,content:JSON.stringify({
    type:'approval_request',workId:1,ticketId:'ticket-1',requestId:'ask-1',runId:'run-1',
    tool:'read',project:'docs',summary:'check readme',reason:'read',allowOnce:true,allowTicket:false,expiresAt:Date.now()+60000
  })};
  socket.send(approval);
  await waitFor(()=>f.messages.length===1 || f.errors.length);
  assert.deepEqual(f.errors,[]);
  assert.equal((await get()).event,'approval');
  socket.send(approval);
  socket.send({type:'task_terminal',taskId:id,status:'failed',errorMessage:'permission_ceiling'});
  await socket.read('stream_chunk');
  await waitFor(()=>f.messages.length===2);
  assert.equal((await get()).event,'review');
  assert.deepEqual(f.messages,['/device-phone','/device-phone']);
  f.bridge.status=410;
  socket.send({type:'task_terminal',taskId:await command('two'),status:'failed',errorMessage:'project_busy'});
  await waitFor(async()=>!(await get()).enabled);
  assert.equal((await subscribe(f.endpoint)).status,200);
  assert.equal((await subscribe(null)).status,200);
  assert.equal((await get()).enabled,false);
  assert.equal((await subscribe(f.endpoint)).status,200);
  assert.equal((await f.send('/api/auth/logout',{...owner,data:{}})).status,204);
  assert.equal((await f.send(path,owner)).status,401);
  assert.equal((await get(await f.browser())).enabled,false);
});

test('delivery digest has a fixed deadline, preserves approvals and drops unsubscribed batches',
  {timeout:120000},async t=>{
  const f=await pushFixture(t);
  const owner=await f.browser(), other=await f.browser();
  const device=await f.enroll(owner.cookie,'Builder');
  const path='/api/pm/push';
  const send=async(auth,data)=>{
    const res=await f.send(path,{...auth,data});
    assert.equal(res.status,200,await res.clone().text());
    return res.json();
  };
  const get=()=>send(owner);
  const count=key=>f.messages.filter(name=>name===key).length;
  const phone=()=>count('/device-phone'), desktop=()=>count('/device-phone-desktop');
  assert.equal((await send(owner,{endpoint:f.endpoint})).combine,false);
  await send(other,{endpoint:f.endpoint+'-desktop'});
  assert.equal((await send(owner,{preference:'digest'})).combine,true);
  assert.equal((await send(other)).combine,false);
  await f.send('/api/devices/self/executor',{token:device.token,method:'PUT',
    data:{projects:['docs'],capabilities:['filesystem'],allowWrite:false,allowNetwork:false}});
  const socket=await f.connect(device);
  const start=async id=>{
    const res=await f.send('/api/pm',{...owner,data:{id,action:{type:'message',text:'@docs 请检查 README.md 是否存在'}}});
    assert.equal(res.status,200);
    return (await socket.read('task_dispatch')).taskId;
  };
  const complete=async(id,repeat=false)=>{
    const taskId=await start(id);
    const result={type:'task_terminal',taskId,status:'completed',output:{
      state:'accepted',ticketId:'work-'+id,receipt:{workId:1,runId:'run-'+id,checks:'passed',
        checkResults:[{family:'file_exists',status:'passed'}]}}};
    for(let n=0;n<(repeat?2:1);n++){
      socket.send(result);
      await expectWork(socket,taskId,{type:'task_ack'});
    }
  };
  const began=Date.now();
  await complete('first',true);
  await waitFor(()=>desktop()===1);
  assert.equal(phone(),0);
  const ask=await start('question');
  socket.send({type:'stream_chunk',taskId:ask,content:JSON.stringify({
    type:'approval_request',workId:1,ticketId:'task-ask',requestId:'ask-1',runId:'run-ask',
    tool:'read',project:'docs',summary:'readme',reason:'read',allowOnce:true,allowTicket:false,expiresAt:Date.now()+60000
  })});
  await expectWork(socket,ask,{type:'approval_capability_probe_v2'});
  await waitFor(()=>phone()===1&&desktop()===2);
  assert.equal((await get()).event,'approval');
  await complete('second');
  for(const id of ['a','b','c'])await complete('more-'+id);
  await waitFor(()=>desktop()===6);
  assert.equal((await get()).event,'approval');
  await waitFor(()=>phone()===2);
  const elapsed=Date.now()-began;
  const status=await get();
  assert.equal(status.event,'accepted');
  assert.equal(status.deliveryCount,5);
  assert.equal(status.urgent,'approval');
  assert.ok(elapsed>=2900&&elapsed<8000,'fixed digest deadline '+elapsed);
  socket.send({type:'task_terminal',taskId:ask,status:'failed',errorMessage:'permission_ceiling'});
  await expectWork(socket,ask,{type:'task_ack'});
  await waitFor(()=>phone()===3&&desktop()===7);
  assert.equal((await get()).event,'review');
  t.diagnostic(JSON.stringify({immediate:desktop(),combined:phone(),missedApprovals:0,elapsed,explicitPreferenceChanges:1}));
  assert.ok((await send(owner,{preference:'later'})).holdUntil>Date.now());
  await complete('third');
  await waitFor(()=>desktop()===8);
  assert.equal((await send(owner,{endpoint:null})).enabled,false);
  assert.equal((await f.send(path,{...owner,data:{preference:'digest'}})).status,404);
  await new Promise(resolve=>setTimeout(resolve,15500));
  assert.equal(phone(),3);
  assert.equal((await get()).enabled,false);
  assert.deepEqual(f.errors,[]);
});

test('closing quiet hours keeps the old batch while new work wakes once',
  {timeout:120000},async t=>{
  const f=await pushFixture(t);
  const owner=await f.browser(), other=await f.browser();
  const device=await f.enroll(owner.cookie,'Builder');
  const path='/api/pm/push';
  const send=async(auth,data)=>{
    const res=await f.send(path,{...auth,data});
    assert.equal(res.status,200,await res.clone().text());
    return res.json();
  };
  await send(owner,{endpoint:f.endpoint});
  await send(other,{endpoint:f.endpoint+'-desktop'});
  await f.send('/api/devices/self/executor',{token:device.token,method:'PUT',
    data:{projects:['docs'],capabilities:['filesystem'],allowWrite:false,allowNetwork:false}});
  const socket=await f.connect(device);
  const complete=async id=>{
    const response=await f.send('/api/pm',{...owner,data:{id,action:{type:'message',text:'@docs 核对 README'}}});
    assert.equal(response.status,200);
    const taskId=(await socket.read('task_dispatch')).taskId;
    socket.send({type:'task_terminal',taskId,status:'completed',output:{
      state:'accepted',ticketId:'work-'+id,receipt:{workId:1,runId:'run-'+id,checks:'passed',
        checkResults:[{family:'file_exists',status:'passed'}]}}});
    await expectWork(socket,taskId,{type:'task_ack'});
    return taskId;
  };
  // Keep enough time to enqueue A before the next minute boundary.
  const inMinute=Date.now()%60000;
  if(inMinute>40000)await new Promise(resolve=>setTimeout(resolve,60000-inMinute+100));
  const minuteIndex=Math.floor(Date.now()/60000);
  const minute=minuteIndex%1440;
  const dueAt=(minuteIndex+1)*60000;
  await send(owner,{filters:{quietEnabled:true,quietStart:(minute+1439)%1440,
    quietEnd:(minute+1)%1440,quietOffset:0}});
  const before=await send(owner);
  const a=await complete('quiet-a');
  await waitFor(async()=>(await send(owner)).revision>before.revision);
  assert.equal(f.messages.length,0);
  // An unclaimed B wakes both browsers again after 30s. Issue it inside
  // the last 20s before A's deadline so that retry cannot stand in for A.
  await waitFor(()=>Date.now()>=dueAt-20000,45000);
  await send(owner,{filters:{quietEnabled:false}});
  const b=await complete('quiet-b');
  await waitFor(()=>f.messages.length===2);
  const endpoints=['/device-phone','/device-phone-desktop'];
  assert.deepEqual([...f.messages].sort(),endpoints);
  for(const auth of [owner,other]){
    // Status reads do not claim B. Verify each immediate delivery independently.
    const status=await waitFor(async()=>{
      const current=await send(auth);
      return current.lastDeliveredAt&&current;
    });
    assert.ok(status.lastDeliveredAt<dueAt);
    assert.deepEqual(status.items.map(item=>item.ticketId),[b]);
    assert.deepEqual(status.digestBatches,[]);
  }
  // Defer reading B until after A's scheduled wake, then race the two wake reads.
  await waitFor(()=>f.messages.length===4,70000);
  assert.deepEqual(f.messages.slice(2).sort(),endpoints);
  for(const auth of [owner,other]){
    const status=await waitFor(async()=>{
      const current=await send(auth);
      return current.lastDeliveredAt>=dueAt&&current.digestBatches[0]?.providerResult==='accepted'&&current;
    });
    assert.deepEqual(status.items.map(item=>item.ticketId),[a,b]);
    const [batch]=status.digestBatches;
    assert.equal(batch.dueAt,dueAt);
    assert.equal(batch.attempt,1);
    assert.deepEqual(Object.values(batch.scope),[a]);
  }
  assert.equal(f.messages.length,4);
  for(const auth of [owner,other]){
    const responses=await Promise.all([f.send(path+'?wake=2&partial=1',auth),f.send(path+'?wake=2&partial=1',auth)]);
    const bodies=await Promise.all(responses.map(r=>r.json()));
    assert.equal(bodies.filter(body=>body.wakeClaimed).length,1);
    const claimed=bodies.find(body=>body.wakeClaimed);
    assert.deepEqual(claimed.items.map(item=>item.ticketId).sort(),[a,b].sort());
    const retry=claimed.items.find(item=>item.ticketId===a);
    const ack={partialClaim:claimed.claimId,partialVersion:claimed.claimVersion,retryItems:[retry]};
    assert.equal((await f.send(path+'?ack=1',{...auth,data:ack})).status,200);
    assert.equal((await f.send(path+'?ack=1',{...auth,data:ack})).status,409);
  }
  // A is still failing, but a later C must wake and join its retry. B is
  // already acknowledged, and an old acknowledgement cannot clear C.
  const c=await complete('quiet-c');
  await waitFor(()=>f.messages.length>=6);
  for(const auth of [owner,other]){
    let retry;
    await waitFor(async()=>{
      const response=await f.send(path+'?wake=2&partial=1',auth);
      const body=await response.json();
      if(body.wakeClaimed)retry=body;
      return !!retry;
    });
    assert.deepEqual(retry.items.map(item=>item.ticketId).sort(),[a,c].sort());
    assert.equal((await f.send(path+'?ack=1',{...auth,data:{ackClaim:retry.claimId,ackVersion:retry.claimVersion}})).status,200);
    assert.equal((await (await f.send(path+'?wake=2&partial=1',auth)).json()).wakeClaimed,false);
  }
  assert.deepEqual(f.errors,[]);
});

test('push retry preserves approval instance through upgrade, concurrent ACK and withdrawal',
  {timeout:120000},async t=>{
  const f=await pushFixture(t);
  const phone=await f.browser(), computer=await f.browser();
  const device=await f.enroll(phone.cookie,'Builder');
  const path='/api/pm/push';
  assert.equal((await f.send(path,{...phone,data:{endpoint:f.endpoint}})).status,200);
  const trusted=await f.send(path,{...computer,data:{endpoint:f.endpoint+'-desktop',trust:true,name:'fixture'}});
  assert.equal(trusted.status,200);
  const pushCookie=trusted.headers.getSetCookie().find(v=>v.startsWith('kiana_push='));
  assert.ok(pushCookie);
  const readers=[phone,{cookie:pushCookie.split(';')[0]}];
  assert.equal((await f.send('/api/devices/self/executor',{token:device.token,method:'PUT',
    data:{projects:['docs'],capabilities:['filesystem'],allowWrite:false,allowNetwork:false}})).status,200);
  const socket=await f.connect(device);
  const request=async letter=>{
    const response=await f.send('/api/pm',{...phone,data:{id:'retry-'+letter,
      action:{type:'message',text:'@docs 检查 README'}}});
    assert.equal(response.status,200);
    const taskId=(await socket.read('task_dispatch')).taskId;
    const card={type:'approval_request',workId:1,ticketId:'retry-'+letter,requestId:'ask-'+letter,
      runId:'run-'+letter,tool:'read',project:'docs',summary:'readme',reason:'read',allowOnce:true,
      allowTicket:false,expiresAt:Date.now()+60000};
    const send=value=>socket.send({type:'stream_chunk',taskId,content:JSON.stringify(value)});
    send(card);
    return {taskId,upgrade:()=>send({...card,instanceId:'instance-'+letter})};
  };
  const wake=async browser=>await (await f.send(path+'?wake=2&partial=1',browser)).json();
  const ack=(browser,data)=>f.send(path+'?ack=1',{...browser,data});
  const a=await request('a');
  await waitFor(()=>f.messages.length===2);
  await request('b');
  await waitFor(()=>f.messages.length===4);
  const claims=[];
  for(const browser of readers){
    const batch=await Promise.all([wake(browser),wake(browser)]);
    assert.equal(batch.filter(v=>v.wakeClaimed).length,1);
    const claim=batch.find(v=>v.wakeClaimed);
    assert.equal(claim.trusted,undefined);
    assert.equal(claim.digestBatchIds,undefined);
    assert.equal(claim.partialAck,true);
    assert.deepEqual(claim.items.map(item=>item.requestId),['ask-b','ask-a']);
    claims.push({partialClaim:claim.claimId,partialVersion:claim.claimVersion,
      retryItems:[claim.items[1]]});
  }
  await readWork(socket,a.taskId,'approval_capability_probe_v2');
  socket.send({type:'stream_chunk',taskId:a.taskId,content:'{"type":"approval_capability_v2"}'});
  a.upgrade();
  // Read without claiming. The upgraded card is queued while each browser
  // still holds the legacy claim, so an immediate wake would be wasted.
  for(const browser of readers){
    await waitFor(async()=>{
      const status=await (await f.send(path,browser)).json();
      return status.items.some(item=>item.requestId==='ask-a'&&item.instanceId==='instance-a');
    });
    assert.equal((await wake(browser)).wakeClaimed,false);
  }
  // Repeating the running status and the same upgraded card must not
  // produce another approval. A progress query advances the Desk revision.
  socket.send({type:'stream_chunk',taskId:a.taskId,content:JSON.stringify({
    type:'task_status',state:'running',ticketId:'retry-a',project:'docs'
  })});
  a.upgrade();
  const revision=(await (await f.send('/api/pm',phone)).json()).revision;
  const update=await f.send('/api/pm',{...phone,data:{id:'retry-progress',
    action:{type:'message',text:'查看进度'}}});
  assert.equal(update.status,200);
  const desk=await update.json();
  assert.ok(desk.revision>revision);
  assert.deepEqual(desk.tickets.find(t=>t.taskId===a.taskId).approvals.map(c=>c.instanceId),['instance-a']);
  assert.equal(f.messages.length,4);
  for(const [i,browser] of readers.entries()){
    const invalid={...claims[i],retryItems:[{...claims[i].retryItems[0],instanceId:'instance-a'}]};
    assert.equal((await ack(browser,invalid)).status,400);
    const both=await Promise.all([ack(browser,claims[i]),ack(browser,claims[i])]);
    assert.deepEqual(both.map(response=>response.status).sort(),[200,409]);
    await waitFor(()=>f.messages.length>=5+i);
    assert.deepEqual(f.messages.slice(4),['/device-phone','/device-phone-desktop'].slice(0,i+1));
    const current=await wake(browser);
    assert.deepEqual(current.items.map(item=>[item.requestId,item.instanceId]),[['ask-a','instance-a']]);
    assert.ok(current.resolved.some(item=>item.requestId==='ask-a'&&item.instanceId===undefined));
    claims[i]={partialClaim:current.claimId,partialVersion:current.claimVersion,retryItems:current.items};
  }
  socket.send({type:'task_terminal',taskId:a.taskId,status:'cancelled'});
  await readWork(socket,a.taskId,'task_ack');
  // A is no longer pending, although both browsers still hold its current claim.
  for(const [i,browser] of readers.entries()){
    assert.equal((await ack(browser,claims[i])).status,200);
    assert.equal((await wake(browser)).wakeClaimed,false);
  }
  await request('c');
  await waitFor(()=>f.messages.length>=8);
  assert.deepEqual(f.messages.slice(6).sort(),['/device-phone','/device-phone-desktop']);
  for(const [i,browser] of readers.entries()){
    assert.equal((await ack(browser,claims[i])).status,409);
    const fresh=i===0?await (await f.send(path+'?wake=1',browser)).json():await wake(browser);
    assert.equal(fresh.wakeClaimed,true);
    assert.deepEqual(fresh.items.map(item=>item.requestId),['ask-c']);
    if(i===0){
      assert.equal(fresh.claimId,undefined);
      assert.equal(fresh.partialAck,undefined);
    }else{
      assert.equal((await ack(browser,{partialClaim:fresh.claimId,partialVersion:fresh.claimVersion,retryItems:[]})).status,200);
    }
    assert.equal((await wake(browser)).wakeClaimed,false);
  }
});

test('pausing one browser preserves the other and resumes one filtered backlog',
  {timeout:120000},async t=>{
  const f=await pushFixture(t);
  const phone=await f.browser(), computer=await f.browser();
  const device=await f.enroll(phone.cookie,'Builder');
  const path='/api/pm/push';
  const send=async(auth,data)=>{
    const response=await f.send(path,{...auth,data});
    assert.equal(response.status,200,await response.clone().text());
    return response.json();
  };
  await send(phone,{endpoint:f.endpoint});
  await send(computer,{endpoint:f.endpoint+'-desktop'});
  const pause=Date.now()+6000;
  await send(computer,{pauseUntil:pause});
  await f.send('/api/devices/self/executor',{token:device.token,method:'PUT',
    data:{projects:['docs'],capabilities:['filesystem'],allowWrite:false,allowNetwork:false}});
  const socket=await f.connect(device);
  const start=async id=>{
    const response=await f.send('/api/pm',{...phone,data:{id,action:{type:'message',text:'@docs 检查 README'}}});
    assert.equal(response.status,200);
    return (await socket.read('task_dispatch')).taskId;
  };
  const complete=async id=>{
    const taskId=await start(id);
    socket.send({type:'task_terminal',taskId,status:'completed',output:{state:'accepted',ticketId:'work-'+id,
      receipt:{workId:1,runId:'run-'+id,checks:'passed',checkResults:[{family:'file_exists',status:'passed'}]}}});
    await socket.read('stream_chunk');
  };
  await complete('pause-first');
  await complete('pause-second');
  const taskId=await start('pause-approval');
  socket.send({type:'stream_chunk',taskId,content:JSON.stringify({
    type:'approval_request',workId:1,ticketId:'approval-ticket',requestId:'expired-request',runId:'run-expired',
    tool:'read',project:'docs',summary:'readme',reason:'read',allowOnce:true,allowTicket:false,expiresAt:Date.now()+1000
  })});
  await waitFor(()=>f.messages.filter(x=>x==='/device-phone').length>=3);
  assert.equal(f.messages.filter(x=>x==='/device-phone-desktop').length,0);
  await waitFor(()=>f.messages.filter(x=>x==='/device-phone-desktop').length===1);
  const status=await (await f.send(path+'?wake=2',computer)).json();
  assert.ok(!status.items?.some(item=>item.requestId==='expired-request'));
  assert.equal(status.pauseSummaryCount,2);
  assert.equal((await f.send(path+'?ack=1',{...computer,data:{ackClaim:status.claimId,ackVersion:status.claimVersion}})).status,200);
  assert.equal(f.messages.filter(x=>x==='/device-phone-desktop').length,1);

  // An early cancel wakes the still-live approval once, including after a status reconnect.
  await send(computer,{pauseUntil:Date.now()+30000});
  const live=await start('pause-live');
  socket.send({type:'stream_chunk',taskId:live,content:JSON.stringify({
    type:'approval_request',workId:2,ticketId:'live-ticket',requestId:'live-request',runId:'run-live',
    tool:'read',project:'docs',summary:'readme',reason:'read',allowOnce:true,allowTicket:false,expiresAt:Date.now()+60000
  })});
  await waitFor(()=>f.messages.filter(x=>x==='/device-phone').length>=4);
  assert.equal(f.messages.filter(x=>x==='/device-phone-desktop').length,1);
  assert.ok((await (await f.send(path,computer)).json()).pauseUntil>Date.now());
  await send(computer,{pauseUntil:0});
  await waitFor(()=>f.messages.filter(x=>x==='/device-phone-desktop').length===2);
  const resumed=await (await f.send(path+'?wake=2',computer)).json();
  assert.ok(resumed.items?.some(item=>item.requestId==='live-request'));
  assert.equal((await f.send(path+'?ack=1',{...computer,data:{ackClaim:resumed.claimId,ackVersion:resumed.claimVersion}})).status,200);

  // A decision on the phone must remove the paused computer's approval.
  await send(computer,{pauseUntil:Date.now()+30000});
  const handled=await start('pause-handled');
  socket.send({type:'stream_chunk',taskId:handled,content:JSON.stringify({
    type:'approval_request',workId:3,ticketId:'handled-ticket',requestId:'handled-request',instanceId:'handled-instance',runId:'run-handled',
    tool:'read',project:'docs',summary:'readme',reason:'read',allowOnce:true,allowTicket:false,expiresAt:Date.now()+60000
  })});
  await waitFor(()=>f.messages.filter(x=>x==='/device-phone').length>=5);
  await readWork(socket,handled,'approval_capability_probe_v2');
  socket.send({type:'stream_chunk',taskId:handled,content:'{"type":"approval_capability_v2"}'});
  const detail=await (await f.send('/api/pm/tickets/'+handled,phone)).json();
  const decided=await f.send('/api/pm',{...phone,headers:{'X-Kiana-Pm-Revision':String(detail.revision)},
    data:{id:'decide-handled',action:{type:'decide',taskId:handled,requestId:'handled-request',instanceId:'handled-instance',decision:'deny',reason:'仅模拟拒绝',confirmed:true}}});
  assert.equal(decided.status,200);
  const submitted=await readWork(socket,handled,'approval_decision_v2');
  assert.equal(submitted.instanceId,'handled-instance');
  const pending=await (await f.send('/api/pm/tickets/'+handled,phone)).json();
  assert.ok(pending.ticket.pendingApprovals.some(p=>p.instanceId==='handled-instance'));
  await send(computer,{pauseUntil:0});
  await new Promise(resolve=>setTimeout(resolve,1500));
  assert.equal(f.messages.filter(x=>x==='/device-phone-desktop').length,2);

  // Ending the per-browser pause must not shorten Later or the desk quiet period.
  const minute=Math.floor(Date.now()/60000)%1440;
  await send(phone,{filters:{quietEnabled:true,quietStart:(minute+1439)%1440,
    quietEnd:(minute+1)%1440,quietOffset:0,urgentExempt:false}});
  const later=(await send(computer,{preference:'later'})).holdUntil;
  await send(computer,{pauseUntil:Date.now()+30000});
  const before=f.messages.length;
  await complete('pause-quiet');
  await send(computer,{pauseUntil:0});
  await new Promise(resolve=>setTimeout(resolve,1500));
  const after=await (await f.send(path,computer)).json();
  assert.equal(after.holdUntil,later);
  assert.equal(after.filters.urgentExempt,false);
  assert.equal(f.messages.length,before);
  assert.deepEqual(f.errors,[]);
});

test('resume keeps an older Later deadline separate from new paused delivery',
  {timeout:120000},async t=>{
  const f=await pushFixture(t);
  const phone=await f.browser(), computer=await f.browser();
  const device=await f.enroll(phone.cookie,'Builder');
  const path='/api/pm/push';
  const send=async(auth,data)=>{
    const response=await f.send(path,{...auth,data});
    assert.equal(response.status,200,await response.clone().text());
    return response.json();
  };
  await send(phone,{endpoint:f.endpoint});
  await send(computer,{endpoint:f.endpoint+'-desktop'});
  await f.send('/api/devices/self/executor',{token:device.token,method:'PUT',
    data:{projects:['docs'],capabilities:['filesystem'],allowWrite:false,allowNetwork:false}});
  const socket=await f.connect(device);
  const complete=async id=>{
    const res=await f.send('/api/pm',{...phone,data:{id,action:{type:'message',text:'@docs 检查 README'}}});
    assert.equal(res.status,200);
    const taskId=(await socket.read('task_dispatch')).taskId;
    socket.send({type:'task_terminal',taskId,status:'completed',output:{state:'accepted',ticketId:'work-'+id,
      receipt:{workId:1,runId:'run-'+id,checks:'passed',checkResults:[{family:'file_exists',status:'passed'}]}}});
    await socket.read('stream_chunk');
  };
  const hold=(await send(computer,{preference:'later'})).holdUntil;
  await complete('old-later');
  await send(computer,{preference:'immediate'});
  await send(computer,{pauseUntil:Date.now()+30000});
  await complete('new-paused');
  await send(computer,{pauseUntil:0});
  await waitFor(()=>f.messages.filter(x=>x==='/device-phone-desktop').length===1);
  assert.ok(Date.now()<hold,'new delivery must not wait for the old Later batch');
  const first=await (await f.send(path+'?wake=2',computer)).json();
  assert.equal(first.pauseSummaryCount,1);
  assert.equal((await f.send(path+'?ack=1',{...computer,data:{ackClaim:first.claimId,ackVersion:first.claimVersion}})).status,200);
  await waitFor(()=>f.messages.filter(x=>x==='/device-phone-desktop').length===2,25000);
  assert.ok(Date.now()>=hold,'old delivery must keep its original deadline');
  const second=await (await f.send(path+'?wake=2',computer)).json();
  assert.equal(second.pauseSummaryCount,1);
  assert.deepEqual(f.errors,[]);
});

test('legacy worker receives approval then one combined multi-item and anonymous summary',
  {timeout:120000},async t=>{
  const f=await pushFixture(t);
  const phone=await f.browser(), computer=await f.browser();
  const device=await f.enroll(phone.cookie,'Builder');
  const path='/api/pm/push';
  const post=async(auth,data)=>{
    const response=await f.send(path,{...auth,data});
    assert.equal(response.status,200,await response.clone().text());
    return response.json();
  };
  await post(phone,{endpoint:f.endpoint});
  await post(computer,{endpoint:f.endpoint+'-desktop'});
  await post(computer,{pauseUntil:Date.now()+30000});
  await f.send('/api/devices/self/executor',{token:device.token,method:'PUT',
    data:{projects:['docs'],capabilities:['filesystem'],allowWrite:false,allowNetwork:false}});
  const socket=await f.connect(device);
  const start=async id=>{
    const response=await f.send('/api/pm',{...phone,data:{id,action:{type:'message',text:'@docs 检查 README'}}});
    assert.equal(response.status,200);
    return (await socket.read('task_dispatch')).taskId;
  };
  const done=await start('old-sw-delivery');
  socket.send({type:'task_terminal',taskId:done,status:'completed',output:{state:'accepted',ticketId:'old-sw-result',
    receipt:{workId:1,runId:'old-sw-done',checks:'passed',checkResults:[{family:'file_exists',status:'passed'}]}}});
  await expectWork(socket,done,{type:'task_ack'});
  const done2=await start('old-sw-delivery-two');
  socket.send({type:'task_terminal',taskId:done2,status:'completed',output:{state:'accepted',ticketId:'old-sw-result-two',
    receipt:{workId:3,runId:'old-sw-done-two',checks:'passed',checkResults:[{family:'file_exists',status:'passed'}]}}});
  await expectWork(socket,done2,{type:'task_ack'});
  const asking=await start('old-sw-approval');
  socket.send({type:'stream_chunk',taskId:asking,content:JSON.stringify({
    type:'approval_request',workId:2,ticketId:'old-sw-approval',requestId:'old-sw-ask',runId:'old-sw-run',
    tool:'read',project:'docs',summary:'readme',reason:'read',allowOnce:true,allowTicket:false,expiresAt:Date.now()+60000
  })});
  // Both deliveries already woke the phone. Resume only after the approval is queued.
  await expectWork(socket,asking,{type:'approval_capability_probe_v2'});
  await waitFor(()=>f.messages.filter(x=>x==='/device-phone').length===3);
  assert.equal(f.messages.filter(x=>x==='/device-phone-desktop').length,0);
  await post(computer,{pauseUntil:0});
  await waitFor(()=>f.messages.filter(x=>x==='/device-phone-desktop').length===1);
  // Emulate an upgraded row containing an anonymous pre-migration accepted digest.
  f.d1("UPDATE pm_push SET pause_legacy_summary=1 WHERE endpoint LIKE '%/device-phone-desktop'");
  const wake=await (await f.send(path+'?wake=1',computer)).json();
  assert.ok(wake.items.some(item=>item.requestId==='old-sw-ask'));
  assert.equal(wake.items.filter(item=>item.kind==='accepted').length,0);
  assert.equal(wake.claimId,undefined);
  const summary=await (await f.send(path+'?wake=1',computer)).json();
  assert.equal(summary.event,'accepted');
  assert.equal(summary.deliveryCount,3);
  assert.deepEqual(summary.items,[]);
  assert.equal((await (await f.send(path+'?wake=1',computer)).json()).wakeClaimed,false);
});

test('digest transport retains a rejected batch and retries it once after 503', {timeout:120000},async t=>{
  const f=await pushFixture(t);
  const owner=await f.browser(), other=await f.browser(), device=await f.enroll(owner.cookie,'Builder');
  const path='/api/pm/push';
  const send=async data=>{
    const response=await f.send(path,{...owner,data});
    assert.equal(response.status,200,await response.clone().text());
    return response.json();
  };
  await send({endpoint:f.endpoint});
  await send({preference:'digest'});
  assert.equal((await f.send(path,{...other,data:{endpoint:f.endpoint+'-normal'}})).status,200);
  assert.equal((await f.send(path,{...other,data:{preference:'digest'}})).status,200);
  await f.send('/api/devices/self/executor',{token:device.token,method:'PUT',
    data:{projects:['docs'],capabilities:['filesystem'],allowWrite:false,allowNetwork:false}});
  const socket=await f.connect(device);
  const response=await f.send('/api/pm',{...owner,data:{id:'digest-503',action:{type:'message',text:'@docs 请检查 README.md 是否存在'}}});
  assert.equal(response.status,200);
  const taskId=(await socket.read('task_dispatch')).taskId;
  f.bridge.statusByPath={'/device-phone':503};
  // The normal provider delivers the wake before returning its first 201.
  // Browser confirmation must survive that late provider response.
  let normalId;
  const normalBatch=async()=> (await (await f.send(path,other)).json()).digestBatches[0];
  f.bridge.deliver=async()=>{
    const claim=await (await f.send(path+'?wake=2',other)).json();
    assert.equal(claim.wakeClaimed,true);
    assert.deepEqual(claim.items.map(item=>item.ticketId),[taskId]);
    const data={ackClaim:claim.claimId,ackVersion:claim.claimVersion};
    assert.equal((await f.send(path+'?ack=1',{...other,data})).status,200);
    const before=await normalBatch();
    assert.equal(before.state,'acknowledged');
    assert.equal(before.providerResult,'unknown');
    normalId=before.id;
    f.bridge.deliver=undefined;
  };
  socket.send({type:'task_terminal',taskId,status:'completed',output:{
    state:'accepted',ticketId:'digest-503-ticket',receipt:{workId:1,runId:'digest-503-run',checks:'passed',
      checkResults:[{family:'file_exists',status:'passed'}]}}});
  await expectWork(socket,taskId,{type:'task_ack'});
  await waitFor(()=>f.messages.filter(x=>x==='/device-phone').length===1 && f.messages.filter(x=>x==='/device-phone-normal').length===1,12000);
  let status;
  await waitFor(async()=>{
    status=await send();
    return status.digestBatches?.[0]?.state==='queued'&&status.digestBatches[0].attempt===1;
  });
  const original=status.digestBatches[0];
  assert.deepEqual(Object.values(original.scope),[taskId]);
  await waitFor(async()=>normalId&&(await normalBatch()).providerResult==='accepted');
  const normal=await normalBatch();
  assert.equal(normal.id,normalId);
  assert.equal(normal.state,'acknowledged');
  assert.equal(normal.attempt,1);
  assert.deepEqual(normal.remaining,{});
  f.bridge.statusByPath['/device-phone']=201;
  await waitFor(()=>f.messages.filter(x=>x==='/device-phone').length===2,45000);
  await waitFor(async()=>{
    status=await send();
    return status.digestBatches?.[0]?.state==='accepted';
  });
  assert.equal(status.digestBatches[0].id,original.id);
  assert.equal(status.digestBatches[0].attempt,2);
  assert.equal(status.digestBatches[0].providerResult,'accepted');
  assert.deepEqual(status.digestBatches[0].remaining,original.scope);
  await new Promise(resolve=>setTimeout(resolve,35000));
  assert.equal(f.messages.filter(x=>x==='/device-phone').length,2);
  assert.equal(f.messages.filter(x=>x==='/device-phone-normal').length,1);
});

test('digest timeout stays unknown and an old browser ACK cannot clear the next batch', {timeout:120000},async t=>{
  const f=await pushFixture(t);
  const owner=await f.browser(), device=await f.enroll(owner.cookie,'Builder');
  const path='/api/pm/push';
  const send=async data=>{
    const response=await f.send(path,{...owner,data});
    assert.equal(response.status,200,await response.clone().text());
    return response.json();
  };
  await send({endpoint:f.endpoint});
  await send({preference:'digest'});
  await f.send('/api/devices/self/executor',{token:device.token,method:'PUT',
    data:{projects:['docs'],capabilities:['filesystem'],allowWrite:false,allowNetwork:false}});
  const socket=await f.connect(device);
  const complete=async id=>{
    const response=await f.send('/api/pm',{...owner,data:{id,action:{type:'message',text:'@docs 请检查 README.md 是否存在'}}});
    assert.equal(response.status,200);
    const taskId=(await socket.read('task_dispatch')).taskId;
    socket.send({type:'task_terminal',taskId,status:'completed',output:{state:'accepted',ticketId:'work-'+id,
      receipt:{workId:1,runId:'run-'+id,checks:'passed',checkResults:[{family:'file_exists',status:'passed'}]}}});
    await expectWork(socket,taskId,{type:'task_ack'});
    return taskId;
  };
  f.bridge.delayByPath={'/device-phone':8000};
  const first=await complete('unknown-first');
  await waitFor(()=>f.messages.length===1);
  let status;
  await waitFor(async()=>{
    status=await send();
    return status.digestBatches?.[0]?.state==='unknown';
  },12000);
  const old=status.digestBatches[0];
  assert.deepEqual(Object.values(old.scope),[first]);
  assert.equal(old.attempt,1);
  await new Promise(resolve=>setTimeout(resolve,35000));
  assert.equal(f.messages.length,1);
  status=await send();
  assert.equal(status.digestBatches.find(batch=>batch.id===old.id).state,'unknown');
  const claim=await (await f.send(path+'?wake=2',owner)).json();
  assert.equal(claim.wakeClaimed,true);
  assert.ok(claim.items.some(item=>item.ticketId===first));
  f.bridge.delayByPath['/device-phone']=0;
  const second=await complete('unknown-second');
  await waitFor(async()=>{
    status=await send();
    return status.digestBatches?.some(batch=>batch.id!==old.id);
  },12000);
  const newer=status.digestBatches.find(batch=>batch.id!==old.id);
  assert.deepEqual(Object.values(newer.scope),[second]);
  const ack={...owner,data:{ackClaim:claim.claimId,ackVersion:claim.claimVersion}};
  assert.equal((await f.send(path+'?ack=1',ack)).status,200);
  assert.equal((await f.send(path+'?ack=1',ack)).status,409);
  status=await send();
  assert.equal(status.digestBatches.find(batch=>batch.id===old.id).state,'acknowledged');
  assert.notEqual(status.digestBatches.find(batch=>batch.id===newer.id).state,'acknowledged');
  assert.ok(status.items.some(item=>item.ticketId===second));
  assert.equal(status.digestBatches.find(batch=>batch.id===old.id).attempt,1);
  assert.equal(status.digestBatches.find(batch=>batch.id===old.id).providerResult,'unknown');
  assert.deepEqual(status.digestBatches.find(batch=>batch.id===old.id).remaining,{});
  const next=await (await f.send(path+'?wake=2',owner)).json();
  assert.equal(next.wakeClaimed,true);
  assert.deepEqual(next.items.map(item=>item.ticketId),[second]);
  assert.equal((await f.send(path+'?ack=1',{...owner,data:{ackClaim:next.claimId,ackVersion:next.claimVersion}})).status,200);
  status=await send();
  assert.equal(status.digestBatches.find(batch=>batch.id===newer.id).state,'acknowledged');
});
