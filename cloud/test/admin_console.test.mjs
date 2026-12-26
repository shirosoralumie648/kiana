import assert from 'node:assert/strict';
import {test} from 'node:test';
import {startCloud} from './fixture.mjs';

const routes=[
  ['GET','status'],['GET','config'],['PUT','config'],['POST','config/rollback'],
  ['GET','accounts'],['PUT','accounts'],['GET','audit']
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
