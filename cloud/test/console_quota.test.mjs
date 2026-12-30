import assert from 'node:assert/strict';
import {test} from 'node:test';
import {setup} from './model_fixture.mjs';
import {waitFor} from './fixture.mjs';
import {pushFixture} from "./push_fixture.mjs";

function hosted(f,token,content='quota fixture') {
  return f.send('/v1/chat/completions',{token,data:{
    model:'sky-chat',messages:[{role:'user',content}]
  }});
}

test('100 simultaneous calls respect the same quota window, and notices are claimed once', {timeout:150000},async t=>{
  const f=await setup(t,200,{MODEL_QUOTA_WINDOWS:JSON.stringify({unit:'requests',fiveHour:4,weekly:100,monthly:100})});
  const owner=await f.browser(), other=await f.browser(99);
  const device=await f.enroll(owner.cookie,'Quota fixture');
  assert.equal((await f.send('/api/usage/quota/soft',{...owner,method:'PUT',headers:{origin:'https://outside.invalid'},data:{fiveHour:2}})).status,403);
  assert.equal((await f.send('/api/usage/quota/soft',{...owner,method:'PUT',data:{fiveHour:5}})).status,400);
  const beforeWave=Date.now();
  const wave=await Promise.all(Array.from({length:100},()=>hosted(f,device.token)));
  const afterWave=Date.now();
  const allowed=wave.filter(response=>response.status===200);
  assert.equal(allowed.length,4);
  assert.equal(wave.filter(response=>response.status===429).length,96);
  const resets=new Set(wave.filter(response=>response.status===429).map(response=>{
    assert.equal(response.headers.get('x-kiana-quota-notice'),'five_hour');
    assert.match(response.headers.get('x-kiana-request-id'),/^[A-Za-z0-9_-]{43}$/);
    const resetAt=Number(response.headers.get('x-kiana-quota-reset-at'));
    const retryAfter=Number(response.headers.get('retry-after'));
    assert.ok(retryAfter>=Math.ceil((resetAt-afterWave)/1000));
    assert.ok(retryAfter<=Math.ceil((resetAt-beforeWave)/1000));
    return resetAt;
  }));
  assert.equal(resets.size,1);
  const callsBeforeRetry=f.calls.length;
  const deniedAgain=await hosted(f,device.token);
  assert.equal(deniedAgain.status,429);
  assert.equal(f.calls.length,callsBeforeRetry);
  await Promise.all(wave.map(response=>response.text()));
  const notices=allowed.flatMap(response=>(response.headers.get('x-kiana-quota-notice')??'').split(',')).filter(Boolean).sort();
  assert.deepEqual(notices,['five_hour-75','five_hour-90']);
  const ownerQuota=await (await f.send('/api/usage/quota',owner)).json();
  const deviceQuota=await (await f.send('/api/usage/quota',{token:device.token})).json();
  assert.deepEqual(deviceQuota,ownerQuota);
  const five=ownerQuota.windows.find(window=>window.window==='five_hour');
  assert.equal(five.used,4);
  assert.equal(five.remaining,0);
  assert.equal(five.resetAt-five.startAt,5*3_600_000);
  assert.equal(five.resetAt,[...resets][0]);
  const unrelated=await (await f.send('/api/usage/quota',other)).json();
  assert.ok(unrelated.windows.every(window=>window.used===0));
  assert.equal(unrelated.windows[0].resetAt,null);
  const updated=await (await f.send('/api/usage/quota/soft',{...owner,method:'PUT',data:{fiveHour:2}})).json();
  assert.equal(updated.windows[0].limit,2);
  assert.equal(updated.windows[0].hardLimit,4);
});

test('cost mode adjusts completed usage and estimates missing usage', {timeout:150000},async t=>{
  const f=await setup(t,10,{MODEL_QUOTA_WINDOWS:JSON.stringify({unit:'cost_micros',weekly:34+Math.ceil(98304*1.2+4096*3.5)})});
  const owner=await f.browser();
  const {token}=await f.enroll(owner.cookie,'Cost fixture');
  const first=await hosted(f,token);
  assert.equal(first.status,200);
  await first.text();
  const amount=async()=> (await (await f.send('/api/usage/quota',owner)).json()).windows[0].used;
  await waitFor(async()=>await amount()===34);
  const missing=await hosted(f,token,'MISSING_USAGE_FIXTURE');
  assert.equal(missing.status,200);
  await missing.text();
  await waitFor(async()=>await amount()===93);
  const used=await amount();
  assert.equal(used,34+59);
  const blocked=await hosted(f,token);
  assert.equal(blocked.status,429);
  assert.equal(blocked.headers.get('x-kiana-quota-notice'),'weekly');
  assert.equal((await blocked.json()).error.window,'weekly');
});

test('quota soft partial updates preserve missing fields atomically while null clears and PUT still replaces', {timeout:150000},async t=>{
  const f=await setup(t,200,{MODEL_QUOTA_WINDOWS:JSON.stringify({unit:'requests',fiveHour:8,weekly:100,monthly:200})});
  const owner=await f.browser();
  const limits=async()=> (await (await f.send('/api/usage/quota',owner)).json()).windows;
  const accountId=(await (await f.send('/api/usage/quota',owner)).json()).accountId;
  const put=await f.send('/api/usage/quota/soft',{...owner,method:'PUT',data:{fiveHour:4,weekly:90,monthly:180}});
  assert.equal(put.status,200);

  const firstPatch=await f.send('/api/usage/quota/soft',{...owner,method:'PATCH',data:{expectedAccountId:accountId,expectedUnit:'requests',weekly:80}});
  assert.equal(firstPatch.status,200);
  let windows=await limits();
  assert.deepEqual(windows.map(window=>window.limit),[4,80,180]);

  const concurrent=await Promise.all([
    f.send('/api/usage/quota/soft',{...owner,method:'PATCH',data:{expectedAccountId:accountId,expectedUnit:'requests',weekly:70}}),
    f.send('/api/usage/quota/soft',{...owner,method:'PATCH',data:{expectedAccountId:accountId,expectedUnit:'requests',monthly:150}})
  ]);
  assert.deepEqual(concurrent.map(response=>response.status),[200,200]);
  windows=await limits();
  assert.deepEqual(windows.map(window=>window.limit),[4,70,150]);

  const clear=await f.send('/api/usage/quota/soft',{...owner,method:'PATCH',data:{expectedAccountId:accountId,expectedUnit:'requests',monthly:null}});
  assert.equal(clear.status,200);
  windows=await limits();
  assert.deepEqual(windows.map(window=>window.limit),[4,70,200]);

  const replace=await f.send('/api/usage/quota/soft',{...owner,method:'PUT',data:{fiveHour:null,weekly:60,monthly:null}});
  assert.equal(replace.status,200);
  windows=await limits();
  assert.deepEqual(windows.map(window=>window.limit),[8,60,200]);
});

test('quota soft patch rejects a changed account or quota unit before writing', {timeout:150000},async t=>{
  const f=await setup(t,200,{MODEL_QUOTA_WINDOWS:JSON.stringify({unit:'requests',fiveHour:8,weekly:100,monthly:200})});
  const owner=await f.browser(),other=await f.browser(101);
  const ownerStatus=await (await f.send('/api/usage/quota',owner)).json();
  const put=await f.send('/api/usage/quota/soft',{...owner,method:'PUT',data:{weekly:90}});
  assert.equal(put.status,200);

  const switchedAccount=await f.send('/api/usage/quota/soft',{...other,method:'PATCH',data:{expectedAccountId:ownerStatus.accountId,expectedUnit:'requests',weekly:50}});
  assert.equal(switchedAccount.status,409);
  const switchedUnit=await f.send('/api/usage/quota/soft',{...owner,method:'PATCH',data:{expectedAccountId:ownerStatus.accountId,expectedUnit:'cost_micros',weekly:50}});
  assert.equal(switchedUnit.status,409);
  const windows=(await (await f.send('/api/usage/quota',owner)).json()).windows;
  assert.equal(windows.find(window=>window.window==='weekly').limit,90);
});

test('quota status without optional windows still identifies the current account', {timeout:150000},async t=>{
  const f=await setup(t,200);
  const owner=await f.browser();
  const status=await (await f.send('/api/usage/quota',owner)).json();
  assert.equal(typeof status.accountId,'string');
  assert.equal(status.unit,null);
  assert.deepEqual(status.windows,[]);
});

test('quota notices use the existing subscription only after explicit opt-in', {timeout:150000},async t=>{
  const f=await pushFixture(t,vars=>setup(t,10,{
    ...vars,MODEL_QUOTA_WINDOWS:JSON.stringify({unit:'requests',fiveHour:4})
  }));
  const owner=await f.browser(), other=await f.browser(90);
  const {token}=await f.enroll(owner.cookie,'Push quota fixture');
  const push='/api/usage/quota/push';
  const alert='/api/usage/quota/alert';
  assert.equal((await f.send(push,{...owner,method:'PUT',data:{enabled:true}})).status,409);
  const subscription=await f.send('/api/pm/push',{...owner,data:{endpoint:f.endpoint}});
  assert.equal(subscription.status,200);
  assert.equal((await (await f.send(push,owner)).json()).enabled,false);
  for(let n=0;n<3;n++) await (await hosted(f,token)).text();
  assert.equal(f.messages.length,0);
  assert.equal((await f.send(push,{...owner,method:'PUT',data:{enabled:true}})).status,200);
  await (await hosted(f,token)).text();
  await waitFor(()=>f.messages.length===1);
  assert.equal((await f.send(alert,{...owner,method:'POST',headers:{origin:'https://offsite.invalid'}})).status,403);
  assert.equal((await (await f.send(alert,{...other,method:'POST'})).json()).notification,false);
  assert.equal((await (await f.send(alert,{...owner,method:'POST'})).json()).notification,true);
  assert.equal((await (await f.send(alert,{...owner,method:'POST'})).json()).notification,false);
  assert.equal((await (await f.send(push,{...owner,method:'PUT',data:{enabled:false}})).json()).enabled,false);
});
