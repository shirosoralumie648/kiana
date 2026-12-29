import {test} from 'node:test';
import assert from 'node:assert/strict';
import {waitFor} from './fixture.mjs';
import {pushFixture} from './push_fixture.mjs';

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
      assert.equal(JSON.parse((await socket.read('stream_chunk')).content).type,'task_ack');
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
  await socket.read('stream_chunk');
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
    await socket.read('stream_chunk');
    return taskId;
  };
  // Keep enough time to enqueue A before the next minute boundary.
  const inMinute=Date.now()%60000;
  if(inMinute>40000)await new Promise(resolve=>setTimeout(resolve,60000-inMinute+100));
  const minute=Math.floor(Date.now()/60000)%1440;
  await send(owner,{filters:{quietEnabled:true,quietStart:(minute+1439)%1440,
    quietEnd:(minute+1)%1440,quietOffset:0}});
  const before=await send(owner);
  const a=await complete('quiet-a');
  await waitFor(async()=>(await send(owner)).revision>before.revision);
  assert.equal(f.messages.length,0);
  await send(owner,{filters:{quietEnabled:false}});
  const b=await complete('quiet-b');
  await waitFor(()=>f.messages.length===2);
  // Defer reading B until after A's scheduled wake, then race the two wake reads.
  await waitFor(()=>f.messages.length===4,70000);
  for(const auth of [owner,other]){
    const responses=await Promise.all([f.send(path+'?wake=1',auth),f.send(path+'?wake=1',auth)]);
    const bodies=await Promise.all(responses.map(r=>r.json()));
    assert.equal(bodies.filter(body=>body.wakeClaimed).length,1);
    const items=bodies.flatMap(body=>body.items);
    assert.deepEqual(items.map(item=>item.ticketId).sort(),[a,b].sort());
  }
  assert.deepEqual(f.errors,[]);
});
