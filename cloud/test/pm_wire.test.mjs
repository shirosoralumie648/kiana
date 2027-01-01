import {once} from 'node:events';
import WebSocket from 'ws';
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {startCloud} from './fixture.mjs';

test('account PM isolates state, prompts for ambiguous devices, binds and consumes host proofs', {timeout:120000},async t=>{
  const f=await startCloud(t);
  const owner=await f.browser();
  const a=await f.enroll(owner.cookie,'Laptop'),b=await f.enroll(owner.cookie,'Desktop');
  for(const {token} of [a,b]){
    const r=await f.send('/api/devices/self/executor',{token,method:'PUT',
      data:{projects:['docs'],capabilities:['filesystem'],allowWrite:false,allowNetwork:false}});
    assert.equal(r.status,200);
  }
  const x=await f.connect(a),y=await f.connect(b);
  const command={id:'read',action:{type:'message',text:'@docs 请检查 README.md 是否存在'}};
  const call=async data=>{
    const res=await f.send('/api/pm',{...owner,data});
    assert.equal(res.status,200);
    return await res.json();
  };
  for(const forged of [{...command,proposal:{revision:0}},{id:'x',action:{type:'exec',cmd:'noop'}}]){
    assert.equal((await f.send('/api/pm',{...owner,data:forged})).status,400);
  }
  const s=await call(command);
  assert.equal(s.tickets.length,1);
  const task=s.tickets[0];
  assert.equal(task.attention,'choose_device');
  assert.equal(task.choices.length,2);
  assert.deepEqual(s.tools,['list_projects','dispatch_project','check_progress','verify_submission','ask_user']);
  assert.equal((await call(command)).revision,s.revision);
  assert.equal((await call({id:'pick',action:{type:'choose',taskId:task.taskId,project:'docs',device:b.id}}))
    .tickets[0].device,b.id);
  const frame=await y.read('task_dispatch');
  assert.equal(frame.payload.project,'docs');
  assert.equal(x.messages.length,0);
  const receipt={type:'task_terminal',taskId:task.taskId,status:'completed',
    output:{state:'accepted',ticketId:'handoff-1',receipt:{workId:1,runId:'run-1',checks:'passed',checkResults:[{family:'file_exists',status:'passed'}]}}};
  x.send(receipt);
  assert.equal((await x.read('control_error')).code,'invalid_direction');
  y.send(receipt);
  assert.equal(JSON.parse((await y.read('stream_chunk')).content).type,'task_ack');
  const fresh=await (await f.send('/api/pm',{token:a.token})).json();
  assert.equal(fresh.tickets[0].state,'accepted');
  assert.equal(fresh.tickets[0].receiptReceivedAt,undefined);
  const historyResponse=await f.send('/api/pm',{token:a.token,headers:{'X-Kiana-Pm-History-Version':'1'}});
  assert.equal(historyResponse.status,200);
  const history=await historyResponse.json();
  assert.equal(history.version,1);
  assert.equal(history.outcomes.length,1);
  assert.equal(history.outcomes[0].passed,true);
  assert.deepEqual(history.retainedManualAcceptances,[]);
  assert.equal((await f.send('/api/pm',{token:a.token,headers:{'X-Kiana-Pm-History-Version':'2'}})).status,400);
  assert.equal(fresh.conversation[0].text,command.action.text);
  const stranger=await f.browser(99);
  assert.equal((await (await f.send('/api/pm',stranger)).json()).tickets.length,0);
  const challenge='a'.repeat(64);
  const grant=await (await f.send('/api/pm/grant',{token:a.token,data:{challenge,deviceId:b.id}})).json();
  assert.equal(grant.grant.length,43);
  const redeem=(token,challenge)=>f.send('/api/pm/redeem',{token,data:{...grant,challenge}});
  assert.equal((await redeem(a.token,challenge)).status,403);
  assert.equal((await redeem(b.token,'b'.repeat(64))).status,403);
  assert.equal((await redeem(b.token,challenge)).status,200);
  assert.equal((await redeem(b.token,challenge)).status,410);
});

test('PM cancellation survives an offline executor and keeps its late result',
    {timeout:120000},async t=>{
  const f=await startCloud(t);
  const owner=await f.browser();
  const runner=await f.enroll(owner.cookie,'Runner');
  const backup=await f.enroll(owner.cookie,'Backup');
  await f.send('/api/devices/self/executor',{token:runner.token,method:'PUT',
    data:{projects:['docs'],capabilities:['filesystem'],allowWrite:false,allowNetwork:false}});
  await f.send('/api/devices/self/executor',{token:backup.token,method:'PUT',
    data:{projects:['docs'],capabilities:['filesystem'],allowWrite:false,allowNetwork:false}});
  const online=await f.connect(runner);
  const standby=await f.connect(backup);
  const call=async data=>{
    const response=await f.send('/api/pm',{...owner,data});
    assert.equal(response.status,200);
    return response.json();
  };
  const planned=await call({id:'start',action:{type:'message',text:'@docs 请检查 README.md 是否存在'}});
  const pending=planned.tickets[0];
  assert.equal(pending.attention,'choose_device');
  const assigned=await call({id:'choose',action:{type:'choose',taskId:pending.taskId,
    project:'docs',device:runner.id}});
  const task=assigned.tickets.find(ticket=>ticket.taskId===pending.taskId);
  assert.equal(task.device,runner.id);
  assert.equal((await online.read('task_dispatch')).taskId,task.taskId);

  online.ws.terminate();
  await online.closed;
  const cancelled=await call({id:'cancel',action:{type:'cancel',taskId:task.taskId}});
  const pendingStop=cancelled.tickets.find(ticket=>ticket.taskId===task.taskId);
  assert.equal(pendingStop.state,'cancelled');
  assert.ok(pendingStop.cancellationRequestedAt>0);
  assert.match(cancelled.conversation.at(-1).text,/执行端尚未确认/);

  const reconnected=await f.connect(runner);
  assert.equal((await reconnected.read('task_cancel')).taskId,task.taskId);
  const terminal={type:'task_terminal',taskId:task.taskId,status:'completed',
    output:{state:'accepted',ticketId:'late-runner-ticket',receipt:{workId:1,runId:'late-run',
      checks:'passed',checkResults:[{family:'file_exists',status:'passed'}]}}};
  for(let attempt=0;attempt<2;attempt++){
    reconnected.send(terminal);
    assert.equal(JSON.parse((await reconnected.read('stream_chunk')).content).type,'task_ack');
  }

  const response=await f.send('/api/pm',owner);
  assert.equal(response.status,200);
  const observed=await response.json();
  const late=observed.tickets.find(ticket=>ticket.taskId===task.taskId);
  assert.equal(late.state,'cancelled');
  assert.equal(late.lateResult.status,'completed');
  assert.equal(late.lateResult.ticketId,'late-runner-ticket');
  assert.equal(late.receipt,null);
  assert.equal(observed.conversation.filter(m=>m.text.includes('派工取消后收到执行端完成回执')).length,1);
  standby.ws.terminate();
});

test('browser updates are read-only, origin checked and bound to one session',{timeout:90000},async t=>{
  const f=await startCloud(t);
  const owner=await f.browser();
  const other=await f.browser(99);
  const path='/api/pm/watch';
  const open=origin=>new WebSocket('ws'+f.origin.slice(4)+path,{origin,headers:{cookie:owner.cookie}});
  const invalid=open('https://other.invalid');
  assert.equal((await once(invalid,'unexpected-response'))[1].statusCode,403);
  invalid.on('error',()=>{});invalid.terminate();
  const wrong=await f.send('/api/pm',{...other,data:{id:'bad',action:{type:'message',text:'wrong browser'}},
    headers:{'X-Kiana-Account':(await (await f.send('/api/auth/status',owner)).json()).accountId}});
  assert.equal(wrong.status,403);
  const x=open(f.origin);await once(x,'open');
  const closed=once(x,'close');
  x.send(JSON.stringify({type:'heartbeat'}));
  assert.equal((await closed)[0],4003);
  const y=open(f.origin);await once(y,'open');
  const loggedOut=once(y,'close');
  assert.equal((await f.send('/api/auth/logout',{...owner,data:{}})).status,204);
  assert.equal((await loggedOut)[0],4003);
});
