import {test} from 'node:test';
import assert from 'node:assert/strict';
import {startCloud,waitFor} from './fixture.mjs';

test('account keeps decision identity through duplicate and reordered executor receipts', {timeout:120000}, async t=>{
  const f=await startCloud(t);
  const owner=await f.browser();
  const runner=await f.enroll(owner.cookie,'Approval fixture');
  assert.equal((await f.send('/api/devices/self/executor',{token:runner.token,method:'PUT',data:{
    projects:['docs'],capabilities:['filesystem'],allowWrite:false,allowNetwork:false
  }})).status,200);
  let ws=await f.connect(runner);
  const cmd=(id,action)=>f.send('/api/pm',{...owner,data:{id,action}});
  const start=await cmd('start',{type:'message',text:'@docs 请检查 README.md 是否存在'});
  assert.equal(start.status,200);
  const task=(await start.json()).tickets[0].taskId;
  await ws.read('task_dispatch');
  const send=message=>ws.send({type:'stream_chunk',taskId:task,content:JSON.stringify(message)});
  const read=async type=>waitFor(()=>{
    const i=ws.messages.findIndex(m=>m.type==='stream_chunk'&&m.taskId===task&&JSON.parse(m.content).type===type);
    if(i<0)return; return JSON.parse(ws.messages.splice(i,1)[0].content);
  },10000);
  const card=(requestId,instanceId)=>({type:'approval_request',requestId,instanceId,ticketId:'local',project:'docs',
    workId:1,runId:'run',tool:'read',summary:'fixture',reason:'申请原因',expiresAt:Date.now()+60000,allowOnce:true,allowTicket:false});
  const snapshotEarly=async()=> (await (await f.send('/api/pm',owner)).json()).tickets.find(t=>t.taskId===task);
  const first=card('a','instance-a'); first.instanceId=undefined; send(first);
  await read('approval_capability_probe_v2');
  send({type:'approval_capability_v2'});
  await waitFor(async()=> (await snapshotEarly()).approvals.length===1);
  send({...first,instanceId:'instance-a'});
  send(card('b','instance-b'));
  const snapshot=async()=> (await (await f.send('/api/pm',owner)).json()).tickets.find(t=>t.taskId===task);
  await waitFor(async()=> {const state=await snapshot();return state.approvals.length===2 && state.approvals.some(c=>c.instanceId==='instance-a');});
  const decision={type:'decide',taskId:task,requestId:'a',instanceId:'instance-a',decision:'deny',reason:'这次只留草稿',confirmed:true};
  const stale={...decision}; delete stale.instanceId;
  assert.equal((await cmd('stale-instance',stale)).status,409);
  assert.equal((await cmd('decision-a',decision)).status,200);
  const frame=await read('approval_decision_v2');
  assert.equal(frame.decisionId,'decision-a');
  assert.equal(frame.instanceId,'instance-a');
  assert.equal(frame.reason,'这次只留草稿');
  const opposite={...decision,decision:'once'}; delete opposite.reason;
  assert.equal((await cmd('opposite',opposite)).status,409);
  send({type:'approval_result_v2',requestId:'a',decisionId:'wrong',outcome:'applied'});
  // A bounded observation only: asynchronous handlers may interleave.
  ws.send({type:'heartbeat'});
  await ws.read('heartbeat_ack');
  const afterWrong=await snapshot();
  assert.equal(afterWrong.pendingApprovals.length,1);
  assert.equal(ws.messages.some(m=>m.type==='stream_chunk' && JSON.parse(m.content).type==='approval_receipt_ack_v2' && JSON.parse(m.content).decisionId==='wrong'),false);
  send({type:'approval_result_v2',requestId:'a',decisionId:'decision-a',outcome:'unknown'});
  const firstAck=await read('approval_receipt_ack_v2');
  assert.equal(firstAck.requestId,'a');
  assert.equal(firstAck.decisionId,'decision-a');
  let pending=await snapshot();
  assert.equal(pending.pendingApprovals.length,1);
  assert.equal(pending.approvals.some(c=>c.requestId==='b'),true);
  ws.ws.terminate();
  await ws.closed;
  ws=await f.connect(runner);
  await read('approval_capability_probe_v2');
  send({type:'approval_capability_v2'});
  send({type:'approval_result_v2',requestId:'a',decisionId:'decision-a',outcome:'applied'});
  // Deliberately ignore the first ACK, then resend as an outbox would.
  await read('approval_receipt_ack_v2');
  send({type:'approval_result_v2',requestId:'a',decisionId:'decision-a',outcome:'applied'});
  await read('approval_receipt_ack_v2');
  pending=await waitFor(async()=>{const state=await snapshot();return !state.pendingApprovals?.length&&state;});
  assert.equal(pending.approvals.some(c=>c.requestId==='a'),false);
  assert.equal(pending.approvals.some(c=>c.requestId==='b'),true);
  send(card('a','instance-a'));
  await waitFor(async()=>{const state=await snapshot();return state.approvalReceipts?.some(r=>r.requestId==='a')&&state;});
  assert.equal((await snapshot()).approvals.some(c=>c.requestId==='a'),false);
  // An already expired request cannot be admitted or revived.
  const expired=card('expired','instance-expired'); expired.expiresAt=Date.now()-1;
  send(expired);
  const error=await ws.read('control_error');
  assert.ok(error.code);
  assert.equal((await snapshot()).approvals.some(c=>c.requestId==='expired'),false);
});
