import assert from 'node:assert/strict';
import { test } from 'node:test';
import { randomBytes, createCipheriv } from 'node:crypto';
import { startCloud } from './fixture.mjs';

const dispatch=(to,id='task-1')=>({
  type:'task_dispatch',taskId:id,deviceId:to,expiresAt:Date.now()+60000,ephemeral:false,
  capability:'filesystem', requiredCapabilities:['filesystem'], operation:'read',
  summary:'read',payload:{path:'readme'}
});

test('OAuth honors a local bookmarked destination and rejects external redirects',{timeout:150000},async t=>{
  const {browser}=await startCloud(t);
  for(const [input,expected] of [
    ['/usage?from=2026-01-01#history','/usage?from=2026-01-01#history'],
    ['/pm#needs','/pm#needs'],
    ['//external.invalid','/pm'],
    ['/\\external.invalid','/pm'],
    ['https://external.invalid','/pm'],
    ['/%2fexternal.invalid','/pm']
  ]) assert.equal((await browser(42,input)).location,expected);
});

test('GitHub login, browser consent, live Mesh, isolation and revocation',{timeout:150000},async t=>{
  const {send,browser,enroll,connect,log}=await startCloud(t);
  const owner=await browser(), other=await browser(99);
  assert.equal((await fetch(owner.callback,{headers:{cookie:owner.state},redirect:'manual'})).status,403);
  assert.equal((await send('/api/auth/device/decision',{cookie:owner.cookie,headers:{origin:'https://other.invalid'},data:{}})).status,403);
  const a=await enroll(owner.cookie,'Laptop');
  const b=await enroll((await browser()).cookie,'Workstation');
  const c=await enroll(other.cookie,'Other account');
  assert.equal(a.account,b.account);
  assert.notEqual(c.account,a.account);
  assert.equal((await send('/api/auth/device/poll',{data:{device_code:a.challenge.device_code}})).status,410);
  assert.equal((await send('/api/devices/self/executor',{token:b.token,method:'PUT',
    data:{projects:['/private'],capabilities:[],allowWrite:false,allowNetwork:false}})).status,400);
  const publish={projects:['client'],capabilities:['filesystem'],allowWrite:false,allowNetwork:false};
  assert.equal((await send('/api/devices/self/executor',{token:b.token,method:'PUT',data:publish})).status,200);
  const x=await connect(a),y=await connect(b),z=await connect(c);
  x.send({type:'heartbeat'});
  assert.ok((await x.read('heartbeat_ack')).at);
  const listed=await (await send('/api/devices',owner)).json();
  assert.equal(listed.devices?.length,2,JSON.stringify(listed));
  assert.ok(listed.devices.every(d=>d.online));
  assert.deepEqual(listed.devices.find(d=>d.id===b.id).ceiling,publish);
  z.send(dispatch(b.id,'cross-account'));
  assert.equal((await z.read('control_error')).code,'device_offline');
  x.send(dispatch(b.id));
  const task=await y.read('task_dispatch');
  assert.equal(task.taskId,'task-1');
  x.send(dispatch(b.id));
  assert.equal((await x.read('control_error')).code,'task_exists');
  const result={type:'task_terminal',taskId:task.taskId,output:{value:'response'},status:'completed'};
  x.send(result);
  assert.equal((await x.read('control_error')).code,'invalid_direction');
  y.send(result);
  assert.deepEqual(await x.read('task_terminal'),result);
  const hidden='private-payload-'+randomBytes(8).toString('hex');
  const encrypted=dispatch(b.id,'encrypted');
  delete encrypted.payload;
  const nonce=randomBytes(12);
  const cipher=createCipheriv('chacha20-poly1305',randomBytes(32),nonce);
  const ciphertext=Buffer.concat([cipher.update(hidden),cipher.final(),cipher.getAuthTag()]);
  const envelope={algorithm:'x25519-chacha20poly1305-v1',ephemeral_pub_b64:randomBytes(32).toString('base64'),
    nonce_b64:nonce.toString('base64'),ciphertext_b64:ciphertext.toString('base64'),aad_seq:1};
  encrypted.envelope=envelope;
  x.send(encrypted);
  assert.deepEqual(await y.read('task_dispatch'),encrypted);
  y.send({type:'stream_chunk',taskId:'encrypted',content:'no downgrade'});
  assert.equal((await y.read('control_error')).code,'invalid_direction');
  y.send({type:'encrypted_payload',taskId:'encrypted',envelope});
  assert.deepEqual((await x.read('encrypted_payload')).envelope,envelope);
  for(const sensitive of [a.token,a.challenge.device_code,hidden,envelope.ciphertext_b64]){
    assert.equal(log().includes(sensitive),false);
  }
  assert.equal((await send('/api/devices/'+b.id,{...other,method:'DELETE'})).status,404);
  assert.equal((await send('/api/devices/'+b.id,{...owner,method:'DELETE'})).status,204);
  assert.equal(await y.closed,4003);
  await assert.rejects(()=>connect(b),/401/);
  assert.equal((await send('/api/devices',{token:b.token})).status,401);
  assert.equal((await send('/api/auth/logout',{...owner,method:'POST'})).status,204);
  assert.equal((await send('/api/auth/status',owner)).status,401);
  const events={version:1,events:[{event:'tool',count:1}]};
  const report=data=>send('/v1/telemetry/product',{data});
  assert.equal((await report(events)).status,204);
  assert.equal((await report({...events,prompt:'not allowed'})).status,400);
  assert.equal((await report({...events,events:[{event:'tool',count:1,path:'private'}]})).status,400);
});

test('console appearance and setup visibility persist only in the current account',
  {timeout:150000},async t=>{
  const {send,browser}=await startCloud(t);
  const owner=await browser(51);
  const other=await browser(52);
  const endpoint='/api/account/preferences';
  assert.equal((await send(endpoint)).status,401);
  const change=body=>send(endpoint,{cookie:owner.cookie,method:'PUT',data:body});
  assert.equal((await change({theme:'dark',language:'en',setupHidden:true})).status,200);
  assert.equal((await change({theme:'inline-css'})).status,400);
  assert.equal((await send(endpoint,{cookie:owner.cookie,method:'PUT',data:{theme:'light'},
    headers:{origin:'https://external.invalid'}})).status,403);
  const reopened=await browser(51);
  assert.deepEqual(await (await send(endpoint,reopened)).json(),
    {theme:'dark',language:'en',setupHidden:1,webSearchDisabled:0});
  assert.deepEqual(await (await send(endpoint,other)).json(),
    {theme:null,language:null,setupHidden:0,webSearchDisabled:0});
  assert.equal((await change({setupHidden:false})).status,200);
  assert.deepEqual(await (await send(endpoint,reopened)).json(),
    {theme:'dark',language:'en',setupHidden:0,webSearchDisabled:0});
  assert.equal((await change({webSearchDisabled:'yes'})).status,400);
  assert.equal((await change({webSearchDisabled:true})).status,200);
  assert.deepEqual(await (await send(endpoint,reopened)).json(),
    {theme:'dark',language:'en',setupHidden:0,webSearchDisabled:1});
  assert.deepEqual(await (await send(endpoint,other)).json(),
    {theme:null,language:null,setupHidden:0,webSearchDisabled:0});
  assert.equal((await change({webSearchDisabled:false})).status,200);
  assert.deepEqual(await (await send(endpoint,reopened)).json(),
    {theme:'dark',language:'en',setupHidden:0,webSearchDisabled:0});
});
