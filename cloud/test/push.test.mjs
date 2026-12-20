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
