import assert from 'node:assert/strict';
import {test} from 'node:test';
import {startCloud, waitFor} from './fixture.mjs';
import {setup} from './model_fixture.mjs';

test('device console history, rename, permissions and revoke are account-bound', {timeout:120000}, async t => {
  const f = await startCloud(t);
  const owner = await f.browser(), other = await f.browser(99);
  const device = await f.enroll(owner.cookie,'Console test laptop');
  const allowed=await f.send('/api/devices/self/executor',{token:device.token,method:'PUT',data:{
    projects:['docs'], descriptions:{docs:'Documentation'},capabilities:['filesystem'],allowWrite:false,allowNetwork:false
  }});
  assert.equal(allowed.status,200);
  const ws = await f.connect(device);
  ws.send({type:'heartbeat'});
  await ws.read('heartbeat_ack');
  const endpoint = '/api/devices/' + device.id;
  assert.equal((await f.send(endpoint, other)).status,404);
  assert.equal((await f.send(endpoint,{...other,method:'PATCH',data:{name:'Unowned'}})).status,404);
  assert.equal((await f.send(endpoint,{...owner,method:'PATCH',headers:{origin:'https://other.invalid'},data:{name:'Cross site'}})).status,403);
  assert.equal((await f.send(endpoint,{...owner,method:'PATCH',data:{name:'Renamed laptop',ceiling:{}}})).status,400);
  assert.equal((await f.send(endpoint,{...owner,method:'PATCH',data:{name:'Renamed laptop'}})).status,200);
  const ticketState=await (await f.send('/api/pm',{...owner,data:{id:'console-dispatch',
    action:{type:'message',text:'@docs 请检查 README.md 是否存在'}}})).json();
  assert.equal(ticketState.devices.find(row => row.id === device.id)?.name, 'Renamed laptop');
  const ticket=ticketState.tickets[0];
  assert.equal((await ws.read('task_dispatch')).taskId,ticket.taskId);
  const detail = await (await f.send(endpoint,owner)).json();
  assert.equal(detail.device.name,'Renamed laptop');
  assert.equal(detail.device.online,true);
  assert.equal(detail.device.canAccept,true);
  assert.equal(detail.jobs[0].taskId,ticket.taskId);
  assert.ok(detail.device.lastSeenAt >= detail.device.enrolledAt);
  await new Promise(resolve => setTimeout(resolve, 50));
  ws.send({type:'heartbeat'});
  const ack = await ws.read('heartbeat_ack');
  assert.ok(ack.at > detail.device.lastSeenAt);
  const throttled = await (await f.send(endpoint, owner)).json();
  assert.equal(throttled.device.lastSeenAt, detail.device.lastSeenAt);
  assert.equal((await (await f.send('/api/devices',{token:device.token})).json()).devices[0].name,'Renamed laptop');
  assert.equal((await f.send(endpoint,{...other,method:'DELETE'})).status,404);
  assert.equal((await f.send(endpoint,{...owner,method:'DELETE'})).status,204);
  const closed = await Promise.race([ws.closed,new Promise(resolve=>setTimeout(()=>resolve('timeout'),5000))]);
  assert.equal(closed,4003);
  assert.equal((await f.send('/api/auth/status',{token:device.token})).status,401);
  const history = await (await f.send('/api/devices?history=1',owner)).json();
  assert.equal(history.devices[0].status,'revoked');
  assert.equal(history.devices[0].online,false);
  const settled=await (await f.send('/api/pm',owner)).json();
  assert.equal(settled.tickets.find(row=>row.taskId===ticket.taskId).state,'needs_review');
  assert.equal(settled.tickets.find(row=>row.taskId===ticket.taskId).attention,'设备已撤销，远端执行结果尚未核实。');
  assert.equal((await (await f.send('/api/devices',owner)).json()).devices.length,0);
});

test('request diagnostics, timing, pricing and totals are scoped and omit upstream data', {timeout:120000}, async t => {
  const f = await setup(t,6);
  const owner = await f.browser(), other = await f.browser(99);
  const device = await f.enroll(owner.cookie,'Requester');
  const path = '/v1/chat/completions';
  const model = 'sky-chat';
  const cases = [
    ['SLOW_FIRST_FIXTURE',200,'completed',null,true],
    ['FAIL_KEY',502,'upstream_error','upstream_auth',false],
    ['RATE_LIMIT_FIXTURE',429,'upstream_error','upstream_rate_limit',false],
    ['UPSTREAM_ERROR_FIXTURE',502,'upstream_error','upstream_server',false],
    ['MISSING_USAGE_FIXTURE',200,'completed',null,false],
    ['INTERRUPTED_STREAM_FIXTURE',200,'upstream_error','upstream_interrupted',true],
    ['ONE_TOO_MANY',429,'rejected','daily_limit',false]
  ];
  for (const [text,http,finish,error,stream] of cases) {
    const res = await f.send(path,{token:device.token,data:{model,stream,messages:[{role:'user',content:text}]}});
    assert.equal(res.status,http,text);
    const id = res.headers.get('x-kiana-request-id');
    assert.match(id,/^[A-Za-z0-9_-]{43}$/);
    if (text === 'INTERRUPTED_STREAM_FIXTURE') await res.text().catch(()=>{});
    else await res.text();
    const detail = await waitFor(async()=>{
      const result = await (await f.send('/api/requests/'+id,owner)).json();
      return result.finish && result.finish !== 'pending' && result;
    });
    assert.equal(detail.finish,finish,text);
    assert.equal(detail.errorClass,error,text);
    assert.equal(detail.deviceId,device.id);
    assert.equal(detail.source,'terminal');
    assert.equal(detail.searchRequested,0);
    assert.equal(detail.searchUses,0);
    assert.equal(detail.searchCostMicros,0);
    assert.equal(detail.costEstimated,text==='MISSING_USAGE_FIXTURE'||text==='INTERRUPTED_STREAM_FIXTURE'?1:0,text);
    assert.equal((await f.send('/api/requests/'+id,other)).status,404);
    assert.equal((await f.send('/api/requests/'+id,{...owner,headers:{origin:'https://other.invalid'}})).status,403);
    assert.doesNotMatch(JSON.stringify(detail),/operator-key|fixture reply|SLOW_FIRST_FIXTURE|UPSTREAM_ERROR_FIXTURE|https?:\/\//i);
    if (text === 'MISSING_USAGE_FIXTURE') {
      assert.equal(detail.inputTokens,29);
      assert.equal(detail.outputTokens,8);
      assert.equal(detail.costMicros,63);
    }
    if (text === 'INTERRUPTED_STREAM_FIXTURE') {
      assert.equal(detail.inputTokens,40);
      assert.equal(detail.outputTokens,8);
      assert.equal(detail.costMicros,76);
    }
    if (['FAIL_KEY','RATE_LIMIT_FIXTURE','UPSTREAM_ERROR_FIXTURE','ONE_TOO_MANY'].includes(text)) {
      assert.equal(detail.costMicros,0);
    }
    if (text === 'SLOW_FIRST_FIXTURE') {
      assert.ok(detail.firstOutputMs >= 90);
      assert.ok(detail.elapsedMs >= detail.firstOutputMs);
      assert.equal(detail.inputTokens,7);
      assert.equal(detail.cacheReadTokens,4);
      assert.equal(detail.outputTokens,5);
      assert.equal(detail.reasoningTokens,2);
      assert.equal(detail.costMicros,26);
      assert.equal(detail.cacheWrite5mTokens,null);
      assert.equal(detail.cacheWrite1hTokens,null);
      assert.ok(detail.priceVersion);
    }
  }
  const own = await (await f.send('/api/requests?model='+model,owner)).json();
  assert.equal(own.rows.length,cases.length);
  assert.equal((await (await f.send('/api/requests',other)).json()).rows.length,0);
  const usage = await (await f.send('/api/usage/history',owner)).json();
  for (const field of ['requests','succeeded','unknownCost','costMicros','inputTokens','outputTokens',
      'searchUses','searchCostMicros','unknownSearch']) {
    assert.equal(usage.totals[field],usage.rows.reduce((sum,row)=>sum+row[field],0),field);
  }
  assert.equal(usage.totals.requests,6);
  assert.equal(usage.totals.succeeded,2);
  assert.equal(usage.totals.unknownCost,0);
  assert.equal(usage.totals.costMicros,165);
  assert.equal(usage.totals.searchUses,0);
  assert.equal(usage.totals.searchCostMicros,0);
  assert.equal(usage.totals.unknownSearch,0);
  assert.ok(usage.rows.every(row=>row.apiKey===''));
  const csv = await f.send('/api/usage/export',owner);
  assert.match(csv.headers.get('content-type'),/^text\/csv/);
  const csvText = await csv.text();
  assert.match(csvText,/^day,model,device,requests,succeeded,inputTokens,outputTokens,cacheReadTokens,cacheWriteTokens,reasoningTokens,costMicros,unknownCost,searchUses,searchCostMicros,unknownSearch,key\r?\n/);
  assert.match(csvText,/sky-chat/);
});
