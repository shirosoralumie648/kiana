import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync,readdirSync,existsSync,writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {startCloud, waitFor} from './fixture.mjs';
import {executor} from './executor.mjs';

test('real executor binds the project, relays approval and replays only receipts',
    {skip:!process.env.KIANA_TEST_BIN,timeout:200000},async t=>{
  const cloud=await startCloud(t);
  const owner=await cloud.browser();
  const a=await executor(t,cloud,owner);
  const b=await cloud.enroll(owner.cookie,'Controller');
  let pm=await cloud.connect(b);
  const dispatch=(taskId,operation='read',payload={})=>{
    const frame={type:'task_dispatch',taskId,deviceId:a.device.id,expiresAt:Date.now()+120000,
      ephemeral:false,capability:'filesystem',requiredCapabilities:['filesystem'],operation,
      summary:'Check delivery',payload:{project:'gallery',objective:'核对说明文件 '+taskId,
        acceptanceCriteria:['file:README.md exists'],...payload}};
    pm.send(frame);
    return frame;
  };
  const read=async(id,type,stream)=>waitFor(()=>{
    const at=pm.messages.findIndex(m=>m.type===type&&m.taskId===id&&(!stream||JSON.parse(m.content).type===stream));
    if(at<0)return;
    const [frame]=pm.messages.splice(at,1);
    return stream?JSON.parse(frame.content):frame;
  },25000);
  const receipt=id=>read(id,'task_terminal');
  const state=async id=>(await a.status()).tasks.find(t=>t.taskId===id);

  for(const flags of [['--offline'],['--no-config'],['--ephemeral']]){
    const disabled=a.run([...flags,'daemon','--executor','--allow-root',a.cwd]);
    assert.notEqual(await disabled.done,0);
  }
  const bad=a.run(['daemon','--executor','--allow-root',a.dir]);
  assert.notEqual(await bad.done,0);
  const first=await a.start();
  assert.equal((await a.status()).online,true);
  const duplicate=a.run(['daemon','--executor','--allow-root',a.cwd]);
  assert.notEqual(await duplicate.done,0);
  dispatch('unbound','read',{project:'unknown'});
  assert.match((await receipt('unbound')).errorMessage,/not_registered/);
  dispatch('readonly','write');
  assert.equal((await receipt('readonly')).errorMessage,'permission_ceiling');
  await a.call(['daemon','pause']);
  dispatch('paused');
  assert.equal((await receipt('paused')).errorMessage,'executor_paused');
  assert.equal(a.model.calls.length,0);
  await waitFor(async()=>!(await a.deviceView()).ceiling.projects.length);
  await a.call(['daemon','resume']);
  await waitFor(async()=>(await a.deviceView()).ceiling.projects.length);

  let release;
  a.model.hold=new Promise(resolve=>{release=resolve;});
  const readFrame=dispatch('inspect');
  assert.equal((await read('inspect','stream_chunk','task_status')).state,'running');
  await waitFor(()=>a.model.workers===1,20000);
  // Displace the live receiver mid-run, and keep the controlling peer
  // offline through completion so the outbox must survive a full restart.
  const replacement=await cloud.connect(a.device);
  await waitFor(async()=>!(await a.status()).online);
  pm.ws.terminate();
  await pm.closed;
  release();
  await waitFor(async()=>(await a.status()).online);
  replacement.ws.terminate();
  await waitFor(async()=> (await state('inspect'))?.pending,25000);
  assert.equal(a.model.workers,1);
  assert.equal(a.model.calls.some(tools=>tools.some(n=>['write','edit','bash'].includes(n))),false);
  await a.call(['daemon','stop']);
  assert.equal(await first.done,0);
  assert.equal((await a.status()).online,false);
  pm=await cloud.connect(b);
  const second=await a.start('--allow-write');
  const inspect=await receipt('inspect');
  assert.equal(inspect.output?.state,'accepted',JSON.stringify(inspect));
  assert.equal(inspect.output.receipt.checks,'passed');
  assert.equal(inspect.output.receipt.toolCalls,1);
  assert.doesNotMatch(JSON.stringify(inspect),/PRIVATE_|fixture-key|README|核对说明/);
  await waitFor(async()=>(await state('inspect')).acknowledged);
  pm.send(readFrame);
  assert.equal((await pm.read('control_error')).code,'task_exists');
  assert.equal(a.model.workers,1);
  assert.equal(pm.messages.filter(m=>m.taskId==='inspect'&&m.type==='task_terminal').length,0);

  // Even a direct file tool selected by the worker is confined to the site.
  writeFileSync(join(a.home,'outside.txt'),'EXTERNAL_TEST_DATA');
  a.model.args={path:'../outside.txt'};
  dispatch('outside');
  const outside=await receipt('outside');
  assert.equal(a.model.workers,2,JSON.stringify(outside));
  assert.doesNotMatch(JSON.stringify(a.model.results),/EXTERNAL_TEST_DATA/);
  const history=readdirSync(a.dir,{recursive:true}).filter(f=>f.endsWith('.jsonl'))
    .map(f=>readFileSync(join(a.dir,f),'utf8')).join('\n');
  assert.match(history,/permission denied for .read.: Permission denied: path leaves/i);
  assert.doesNotMatch(history,/EXTERNAL_TEST_DATA/);
  assert.equal(outside.output?.state,'needs_review',JSON.stringify(outside));
  delete a.model.args;
  a.model.action='write';
  dispatch('review','write',{acceptanceCriteria:['file:reviewed.md exists']});
  const card=await read('review','stream_chunk','approval_request');
  assert.equal(card.tool,'write');
  assert.equal(card.project,'gallery');
  assert.equal(card.allowOnce,true,JSON.stringify(card));
  assert.equal(existsSync(join(a.cwd,'reviewed.md')),false);
  const decide=requestId=>pm.send({type:'stream_chunk',taskId:'review',
    content:JSON.stringify({type:'approval_decision',decision:'once',requestId})});
  decide('wrong');
  await waitFor(async()=>(await a.status()).lastError==='approval_not_pending');
  assert.equal(existsSync(join(a.cwd,'reviewed.md')),false);
  decide(card.requestId);
  const delivery=await receipt('review');
  assert.equal(delivery.output?.ticketId,card.ticketId);
  assert.equal(delivery.output?.state,'accepted',JSON.stringify(delivery));
  assert.equal(readFileSync(join(a.cwd,'reviewed.md'),'utf8'),'approved');
  await waitFor(async()=>(await state('review')).acknowledged);
  assert.equal(a.model.workers,3);
  a.model.args={path:'denied.md',content:'not approved'};
  dispatch('refuse','write',{acceptanceCriteria:['file:denied.md exists']});
  const denyCard=await read('refuse','stream_chunk','approval_request');
  pm.send({type:'stream_chunk',taskId:'refuse',
    content:JSON.stringify({type:'approval_decision',requestId:denyCard.requestId,decision:'deny',reason:'declined locally'})});
  const denied=await receipt('refuse');
  assert.equal(denied.output?.state,'needs_review');
  assert.equal(existsSync(join(a.cwd,'denied.md')),false);
  await a.call(['daemon','stop']);
  assert.equal(await second.done,0);
  assert.equal((await a.deviceView()).ceiling.projects.length,0);
  const journal=readFileSync(join(a.dir,'executor','state.json'),'utf8');
  assert.doesNotMatch(journal,/PRIVATE_|fixture-key|README|核对说明/);
  assert.ok(!(journal+second.out+second.err).includes(a.device.token));
});
