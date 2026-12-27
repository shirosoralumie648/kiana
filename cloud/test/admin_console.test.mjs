import assert from 'node:assert/strict';
import {once} from 'node:events';
import {createServer} from 'node:http';
import {test} from 'node:test';
import {startCloud} from './fixture.mjs';

const routes=[
  ['GET','status'],['GET','config'],['PUT','config'],['POST','config/rollback'],
  ['GET','accounts'],['PUT','accounts'],['GET','audit'],['POST','models/probe']
];
test('the admin API hides all routes by default and from ordinary and device users',{timeout:120000},async t=>{
  const cloud=await startCloud(t,{ADMIN_GITHUB_IDS:'42'});
  const manager=await cloud.browser(42), ordinary=await cloud.browser(77);
  const device=await cloud.enroll(manager.cookie,'admin-owned synthetic device');
  for(const [method,path] of routes) {
    for(const auth of [ordinary, {token:device.token},{}]) {
      assert.equal((await cloud.send('/api/admin/'+path,{...auth,method})).status,404,path);
    }
  }
  assert.equal((await cloud.send('/api/admin/status',manager)).status,200);
  assert.equal((await cloud.send('/api/admin/config',{...manager,method:'PUT',data:{},
    headers:{origin:'https://untrusted.invalid'}})).status,404);
});

test('admin config uses compare-and-set, rollback, and active account limits',{timeout:120000},async t=>{
  const cloud=await startCloud(t,{ADMIN_GITHUB_IDS:'42,43'});
  const a=await cloud.browser(42), b=await cloud.browser(43);
  const writer=(auth,revision,config)=>cloud.send('/api/admin/config',{...auth,method:'PUT',data:{revision,config}});
  const invalid=await writer(a,0,{models:['unknown-model']});
  assert.equal(invalid.status,400);
  const changed=await writer(a,0,{dailyLimit:12,registration:'open'});
  assert.equal(changed.status,200);
  assert.equal((await changed.json()).revision,1);
  assert.equal((await writer(b,0,{dailyLimit:30})).status,409);
  assert.equal((await (await cloud.send('/api/usage',a)).json()).limit,12);
  assert.equal((await cloud.send('/api/admin/config/rollback',{...a,method:'POST',data:{revision:1}})).status,200);
  assert.equal((await (await cloud.send('/api/usage',a)).json()).limit,100);
  const audit=await (await cloud.send('/api/admin/audit?kind=config',a)).json();
  assert.equal(audit.events.length,2);
  assert.deepEqual(audit.events.map(row=>row.operation).sort(),['edit','rollback']);
});

test('account changes invalidate existing sessions and are audited',{timeout:120000},async t=>{
  const cloud=await startCloud(t,{ADMIN_GITHUB_IDS:'42'});
  const manager=await cloud.browser(42), other=await cloud.browser(87);
  const device=await cloud.enroll(other.cookie,'synthetic device');
  const users=await (await cloud.send('/api/admin/accounts',manager)).json();
  const victim=users.accounts.find(row=>row.githubId==='87');
  const save=(revision,disabled,dailyLimit)=>cloud.send('/api/admin/accounts',{...manager,method:'PUT',
    data:{accountId:victim.id,revision,disabled,dailyLimit}});
  assert.equal((await save(0,false,17)).status,200);
  assert.equal((await (await cloud.send('/api/usage',other)).json()).limit,17);
  assert.equal((await save(0,true,null)).status,409);
  const result=await (await cloud.send('/api/admin/accounts',manager)).json();
  const row=result.accounts.find(entry=>entry.id===victim.id);
  assert.equal((await save(row.revision,true,17)).status,200);
  assert.equal((await cloud.send('/api/auth/status',other)).status,401);
  assert.equal((await cloud.send('/api/auth/status',{token:device.token})).status,401);
});

test('admin role defaults to hidden even for a previously used fixture identity',{timeout:120000},async t=>{
  const cloud=await startCloud(t);
  const identity=await cloud.browser(42);
  for(const [method,path] of routes) {
    assert.equal((await cloud.send('/api/admin/'+path,{...identity,method})).status,404,path);
  }
});

test('admin web search switches, per-model caps and validation take effect immediately',{timeout:120000},async t=>{
  const catalog=[
    {id:'searchable',name:'Searchable',api:'openai-completions',contextWindow:100,maxTokens:20,
      cost:{input:1,output:2},webSearch:true,searchCostPer1000:12.5,
      endpoint:'http://127.0.0.1:9/v1/chat/completions',secret:'MODEL_KEY_TEST'},
    {id:'plain',name:'Plain',api:'openai-completions',contextWindow:100,maxTokens:20,
      cost:{input:1,output:2},
      endpoint:'http://127.0.0.1:9/v1/chat/completions',secret:'MODEL_KEY_TEST'}
  ];
  const cloud=await startCloud(t,{ADMIN_GITHUB_IDS:'42',MODEL_CATALOG:JSON.stringify(catalog)});
  const manager=await cloud.browser(42);
  const initial=await (await cloud.send('/api/admin/config',manager)).json();
  assert.equal(initial.revision,0);
  assert.deepEqual(initial.config.webSearch,{disabled:false,maxUses:null,models:{}});
  assert.deepEqual(initial.availableModels.map(m=>[m.id,m.webSearch,m.searchCostPer1000]),
    [['searchable',true,12.5],['plain',false,null]]);
  const base={models:null,dailyLimit:null,registration:'open',allowlist:[]};
  const put=(revision,webSearch)=>cloud.send('/api/admin/config',{...manager,method:'PUT',
    data:{revision,config:{...base,webSearch}}});
  for(const bad of [
    {maxUses:0},
    {maxUses:101},
    {models:{ghost:{enabled:true}}},
    {models:{plain:{enabled:true}}},
    {models:{searchable:{enabled:true,maxUses:0}}},
    {models:{searchable:{enabled:true,maxUses:101}}}
  ]) assert.equal((await put(0,bad)).status,400,JSON.stringify(bad));
  assert.equal((await put(0,{disabled:false,maxUses:3,
    models:{searchable:{enabled:true,maxUses:2},plain:{enabled:false}}})).status,200);
  const saved=await (await cloud.send('/api/admin/config',manager)).json();
  assert.equal(saved.revision,1);
  assert.deepEqual(saved.config.webSearch,{disabled:false,maxUses:3,
    models:{plain:{enabled:false,maxUses:null},searchable:{enabled:true,maxUses:2}}});
  assert.equal((await cloud.send('/api/admin/config/rollback',{...manager,method:'POST',
    data:{revision:1}})).status,200);
  const restored=await (await cloud.send('/api/admin/config',manager)).json();
  assert.equal(restored.revision,2);
  assert.deepEqual(restored.config.webSearch,{disabled:false,maxUses:null,models:{}});
});

test('admin hosted models join the catalog without a deploy and never expose secret values',{timeout:120000},async t=>{
  const envModel={id:'env-model',name:'Env Model',api:'openai-completions',contextWindow:100,maxTokens:20,
    cost:{input:1,output:2},endpoint:'http://127.0.0.1:9/v1/chat/completions',secret:'MODEL_KEY_TEST'};
  const cloud=await startCloud(t,{ADMIN_GITHUB_IDS:'42',MODEL_CATALOG:JSON.stringify([envModel]),
    MODEL_KEY_HOSTED:'sk-hosted-secret-value'});
  const manager=await cloud.browser(42);
  const initial=await (await cloud.send('/api/admin/config',manager)).json();
  assert.deepEqual(initial.availableModels.map(m=>[m.id,m.hosted]),[['env-model',false]]);
  const model={id:'hosted-planner',name:'Hosted Planner',api:'openai-completions',contextWindow:1000,
    maxTokens:100,structuredOutput:true,cost:{input:1,output:2},
    endpoint:'http://127.0.0.1:9/v1/chat/completions',secret:'MODEL_KEY_HOSTED'};
  const chat={...model,id:'hosted-chat',name:'Hosted Chat',structuredOutput:false};
  const put=(revision,config)=>cloud.send('/api/admin/config',{...manager,method:'PUT',data:{revision,config}});
  for(const bad of [
    {...model,endpoint:'http://example.com/v1/chat/completions'},
    {...model,secret:'BAD'},
    {...model,extra:true}
  ]) assert.equal((await put(0,{hostedModels:[bad]})).status,400);
  assert.equal((await put(0,{hostedModels:[model,model]})).status,400);
  const added=await put(0,{hostedModels:[model,chat]});
  assert.equal(added.status,200);
  const data=await added.json();
  assert.equal(data.revision,1);
  assert.deepEqual(data.availableModels.map(m=>[m.id,m.hosted,m.keyConfigured]),
    [['env-model',false,false],['hosted-planner',true,true],['hosted-chat',true,true]]);
  assert.equal(JSON.stringify(data).includes('sk-hosted-secret-value'),false);
  const shown=data.config.hostedModels[0];
  assert.equal('endpoint' in shown,false);
  assert.equal('secret' in shown,false);
  assert.equal(shown.keyConfigured,true);
  assert.equal(JSON.stringify(data).includes('127.0.0.1:9'),false);
  assert.equal(JSON.stringify(data).includes('MODEL_KEY_HOSTED'),false);
  const audit=await (await cloud.send('/api/admin/audit?kind=config',manager)).json();
  assert.equal(audit.events.length,1);
  assert.equal(audit.events[0].operation,'edit');
  assert.equal(JSON.stringify(audit).includes('127.0.0.1:9'),false);
  assert.equal(JSON.stringify(audit).includes('MODEL_KEY_HOSTED'),false);
  const audited=JSON.parse(audit.events[0].afterValue);
  assert.equal(audited.hostedModels[0].keyConfigured,true);
  assert.equal('endpoint' in audited.hostedModels[0],false);
  assert.equal('secret' in audited.hostedModels[0],false);
  const feed=await (await cloud.send('/api/models/providers/kiana')).json();
  assert.deepEqual(feed.models.map(m=>m.id),['env-model','hosted-planner','hosted-chat']);
  const notPlanning=await cloud.send('/api/admin/models/probe',{...manager,method:'POST',data:{model:'hosted-chat'}});
  assert.equal(notPlanning.status,200);
  assert.deepEqual(await notPlanning.json(),{ok:false,model:'hosted-chat',reason:'not_planning'});
  assert.equal((await cloud.send('/api/admin/models/probe',{...manager,method:'POST',
    data:{model:'ghost'}})).status,409);
  const changed=await put(1,{hostedModels:[{...model,name:'Renamed'}],models:['hosted-planner']});
  assert.equal(changed.status,200);
  const renamed=await changed.json();
  assert.equal(renamed.revision,2);
  assert.equal(renamed.config.hostedModels[0].name,'Renamed');
  const filtered=await (await cloud.send('/api/models/providers/kiana')).json();
  assert.deepEqual(filtered.models.map(m=>m.id),['hosted-planner']);
  assert.equal((await cloud.send('/api/admin/config/rollback',{...manager,method:'POST',
    data:{revision:2}})).status,200);
  const restored=await (await cloud.send('/api/admin/config',manager)).json();
  assert.equal(restored.revision,3);
  assert.deepEqual(restored.config.hostedModels.map(m=>m.id),['hosted-planner','hosted-chat']);
  assert.equal((await put(3,{hostedModels:[]})).status,200);
  const removed=await (await cloud.send('/api/admin/config',manager)).json();
  assert.deepEqual(removed.availableModels.map(m=>m.id),['env-model']);
});

test('admin hosted model responses hide endpoint and secret name and page round-trips fill them back',{timeout:120000},async t=>{
  const cloud=await startCloud(t,{ADMIN_GITHUB_IDS:'42',MODEL_KEY_HOSTED:'sk-hosted-secret-value'});
  const manager=await cloud.browser(42);
  const model={id:'hosted-planner',name:'Hosted Planner',api:'openai-completions',contextWindow:1000,
    maxTokens:100,structuredOutput:true,cost:{input:1,output:2},
    endpoint:'http://127.0.0.1:9/v1/chat/completions',secret:'MODEL_KEY_HOSTED'};
  const put=(revision,config)=>cloud.send('/api/admin/config',{...manager,method:'PUT',data:{revision,config}});
  assert.equal((await put(0,{hostedModels:[model]})).status,200);
  const listed=await (await cloud.send('/api/admin/config',manager)).json();
  const shown=listed.config.hostedModels[0];
  assert.equal('endpoint' in shown,false);
  assert.equal('secret' in shown,false);
  assert.equal(shown.keyConfigured,true);
  assert.equal(JSON.stringify(listed).includes('127.0.0.1:9'),false);
  assert.equal(JSON.stringify(listed).includes('MODEL_KEY_HOSTED'),false);
  const page=listed.config.hostedModels.map(({keyConfigured,...rest})=>rest);
  const roundTrip=await put(listed.revision,{hostedModels:page});
  assert.equal(roundTrip.status,200);
  const reread=await roundTrip.json();
  assert.equal(reread.revision,2);
  assert.equal(reread.config.hostedModels[0].id,'hosted-planner');
  const cleared=await put(2,{hostedModels:[{...page[0],endpoint:'',secret:''}]});
  assert.equal(cleared.status,400);
  const refilled=await put(2,{hostedModels:[{...page[0],endpoint:model.endpoint,secret:model.secret}]});
  assert.equal(refilled.status,200);
  assert.equal((await refilled.json()).revision,3);
});

test('admin config accepts 128 hosted models and rejects a 129th with a readable error',{timeout:120000},async t=>{
  const cloud=await startCloud(t,{ADMIN_GITHUB_IDS:'42'});
  const manager=await cloud.browser(42);
  const model=i=>({id:'hosted-'+i,name:'Hosted '+i,api:'openai-completions',contextWindow:1000,
    maxTokens:100,structuredOutput:false,cost:{input:1,output:2},
    endpoint:'http://127.0.0.1:9/v1/chat/completions',secret:'MODEL_KEY_TEST'});
  const put=(revision,hostedModels)=>cloud.send('/api/admin/config',{...manager,method:'PUT',
    data:{revision,config:{hostedModels}}});
  const tooMany=await put(0,Array.from({length:129},(_,i)=>model(i)));
  assert.equal(tooMany.status,400);
  assert.equal((await tooMany.json()).error,'too_many_hosted_models');
  const allowed=await put(0,Array.from({length:128},(_,i)=>model(i)));
  assert.equal(allowed.status,200);
  const saved=await allowed.json();
  assert.equal(saved.revision,1);
  assert.equal(saved.availableModels.length,128);
  assert.equal((await put(1,Array.from({length:129},(_,i)=>model(i)))).status,400);
});

test('a probe whose upstream stalls after the response headers times out at the 15 second deadline',{timeout:120000},async t=>{
  const stalled=createServer((req,res)=>{
    res.writeHead(200,{'content-type':'application/json'});
    res.write('{"choices":[');
  });
  stalled.listen(0,'127.0.0.1');
  await once(stalled,'listening');
  t.after(()=>{stalled.closeAllConnections();stalled.close();});
  const endpoint='http://127.0.0.1:'+stalled.address().port+'/v1/chat/completions';
  const cloud=await startCloud(t,{ADMIN_GITHUB_IDS:'42',MODEL_KEY_TEST:'probe-secret'});
  const manager=await cloud.browser(42);
  const model={id:'stalled-planner',name:'Stalled Planner',api:'openai-completions',contextWindow:1000,
    maxTokens:100,structuredOutput:true,cost:{input:1,output:2},endpoint,secret:'MODEL_KEY_TEST'};
  assert.equal((await cloud.send('/api/admin/config',{...manager,method:'PUT',
    data:{revision:0,config:{hostedModels:[model]}}})).status,200);
  const started=Date.now();
  const result=await cloud.send('/api/admin/models/probe',{...manager,method:'POST',
    data:{model:'stalled-planner'}});
  const elapsed=Date.now()-started;
  assert.equal(result.status,200);
  assert.deepEqual(await result.json(),{ok:false,model:'stalled-planner',reason:'timeout'});
  assert.ok(elapsed>=15000,'probe should wait for the body deadline: '+elapsed);
  assert.ok(elapsed<30000,'probe should give up near the deadline: '+elapsed);
});
