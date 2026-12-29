import assert from 'node:assert/strict';
import {test} from 'node:test';
import {showQuotas} from '../web/usage-quota.js';

class Element {
  constructor(tag) {
    this.tagName=tag;
    this.children=[];
    this.attributes={};
    this.listeners={};
    this.dataset={};
    this.text='';
    this.value='';
    this.disabled=false;
  }
  set textContent(value) { this.text=String(value); this.children=[]; }
  get textContent() { return this.text+this.children.map(child=>child.textContent).join(''); }
  append(...children) { this.children.push(...children); }
  replaceChildren(...children) { this.text=''; this.children=[...children]; }
  setAttribute(name,value) { this.attributes[name]=String(value); }
  addEventListener(name,listener) { (this.listeners[name]??=[]).push(listener); }
  remove() { this.removed=true; }
  dispatch(name,event={}) { return (this.listeners[name]??[]).map(listener=>listener(event)).at(-1); }
}

function deferred() {
  let resolve, reject;
  const promise=new Promise((yes,no)=>{resolve=yes;reject=no;});
  return {promise,resolve,reject};
}

function quota(accountId,limit,windows=true) {
  return {accountId,unit:'requests',windows:Array.isArray(windows)?windows:windows?[{
    window:'weekly',used:10,remaining:limit-10,limit,hardLimit:200,startAt:1,resetAt:2
  }]:[]};
}

function setup() {
  globalThis.document={
    createElement:tag=>new Element(tag),
    createTextNode:text=>({textContent:String(text)}),
    documentElement:{lang:'zh-CN'}
  };
  globalThis.location={origin:'https://console.invalid',pathname:'/usage',search:'',hash:''};
  Object.defineProperty(globalThis,'navigator',{value:{onLine:true},configurable:true});
  globalThis.localStorage={getItem:()=>null,setItem:()=>{}};
  const reads=[];
  const saves=[];
  const pushes=[];
  const saveBodies=[];
  const saveMethods=[];
  const serverState={accountId:'account-a',unit:'requests',soft:{fiveHour:40,weekly:100,monthly:200}};
  globalThis.fetch=async (url,options={})=>{
    const path=new URL(url).pathname;
    if(path==='/api/usage/quota') return reads.shift().promise;
    if(path==='/api/usage/quota/soft') {
      const body=JSON.parse(options.body??'{}');
      saveBodies.push(body);
      saveMethods.push(options.method);
      if(options.method==='PATCH') {
        if(body.expectedAccountId!==serverState.accountId || body.expectedUnit!==serverState.unit) {
          return new Response(JSON.stringify({error:'quota_context_changed'}),{status:409});
        }
        for(const key of ['fiveHour','weekly','monthly']) {
          if(Object.hasOwn(body,key)) serverState.soft[key]=body[key];
        }
      } else {
        serverState.soft={fiveHour:body.fiveHour??null,weekly:body.weekly??null,monthly:body.monthly??null};
      }
      return saves.shift().promise;
    }
    if(path==='/api/usage/quota/push') return pushes.length?pushes.shift().promise:new Response(JSON.stringify({configured:false}));
    throw new Error(`Unexpected request: ${path}`);
  };
  return {reads,saves,pushes,saveBodies,saveMethods,serverState,host:new Element('section')};
}

function descendants(node,tag) {
  return [ ...(node.tagName===tag?[node]:[]), ...node.children.flatMap(child=>descendants(child,tag)) ];
}

const turn=()=>new Promise(resolve=>setImmediate(resolve));

test('save success prevents an older successful, failed, or empty quota read from repainting the page',async()=>{
  for(const stale of ['old-data','failure','empty']) {
    const {reads,saves,host}=setup();
    const pending=deferred();
    reads.push(pending);
    const oldRead=showQuotas(host);
    await turn();
    const save=deferred();
    saves.push(save);
    const current=deferred();
    reads.push(current);
    // Current settings are rendered before the stale request is released.
    const latest=showQuotas(host);
    current.resolve(new Response(JSON.stringify(quota('account-a',100))));
    await latest;
    const input=descendants(host,'input')[0];
    input.value='50';
    input.dispatch('input');
    const form=descendants(host,'form')[0];
    const saved= form.dispatch('submit',{preventDefault(){}});
    await turn();
    save.resolve(new Response(JSON.stringify(quota('account-a',50))));
    await saved;
    if(stale==='old-data') pending.resolve(new Response(JSON.stringify(quota('account-a',100))));
    else if(stale==='empty') pending.resolve(new Response(JSON.stringify(quota('account-a',100,false))));
    else pending.reject(new Error('old read failed'));
    await oldRead;
    await turn();
    assert.match(host.textContent,/已保存自设上限。/u,stale);
    assert.match(host.textContent,/40 剩余/u,stale);
    assert.equal(descendants(host,'input')[0].value,'50',stale);
  }
});

test('an unsaved edit survives a later read and remains editable when save fails',async()=>{
  const {reads,saves,host}=setup();
  const initial=deferred();
  reads.push(initial);
  const first=showQuotas(host);
  initial.resolve(new Response(JSON.stringify(quota('account-a',100))));
  await first;
  let input=descendants(host,'input')[0];
  input.value='50';
  input.dispatch('input');
  assert.match(host.textContent,/有尚未保存/u);

  const refresh=deferred();
  reads.push(refresh);
  const pendingRead=showQuotas(host);
  refresh.resolve(new Response(JSON.stringify(quota('account-a',100))));
  await pendingRead;
  input=descendants(host,'input')[0];
  assert.equal(input.value,'50');

  const failure=deferred();
  saves.push(failure);
  const saving=descendants(host,'form')[0].dispatch('submit',{preventDefault(){}});
  await turn();
  failure.resolve(new Response(JSON.stringify({error:'conflict'}),{status:409}));
  await saving;
  input=descendants(host,'input')[0];
  assert.equal(input.value,'50');
  assert.equal(input.disabled,false);
  assert.match(host.textContent,/有尚未保存/u);
  assert.match(host.textContent,/当前数据已变化/u);
});

test('only the latest refresh paints after reversed completion and account switching',async()=>{
  const {reads,host}=setup();
  const oldAccount=deferred(), newAccount=deferred();
  reads.push(oldAccount,newAccount);
  const oldRead=showQuotas(host);
  const newRead=showQuotas(host);
  newAccount.resolve(new Response(JSON.stringify(quota('account-b',70))));
  await newRead;
  oldAccount.resolve(new Response(JSON.stringify(quota('account-a',100))));
  await oldRead;
  assert.match(host.textContent,/60 剩余/u);
  assert.equal(descendants(host,'input')[0].value,'70');

  const empty=deferred(), later=deferred();
  reads.push(empty,later);
  const staleEmpty=showQuotas(host);
  const newest=showQuotas(host);
  later.resolve(new Response(JSON.stringify(quota('account-b',80))));
  await newest;
  empty.resolve(new Response(JSON.stringify(quota('account-b',0,false))));
  await staleEmpty;
  assert.match(host.textContent,/70 剩余/u);
  assert.equal(descendants(host,'input')[0].value,'80');
});

test('an accepted empty response clears the current account and account changes discard its draft',async()=>{
  const {reads,host}=setup();
  const initial=deferred();
  reads.push(initial);
  const first=showQuotas(host);
  initial.resolve(new Response(JSON.stringify(quota('account-a',100))));
  await first;
  const input=descendants(host,'input')[0];
  input.value='50';
  input.dispatch('input');

  const switched=deferred();
  reads.push(switched);
  const switchRead=showQuotas(host);
  switched.resolve(new Response(JSON.stringify(quota('account-b',70))));
  await switchRead;
  assert.equal(descendants(host,'input')[0].value,'70');
  assert.doesNotMatch(host.textContent,/尚未保存/u);

  const empty=deferred();
  reads.push(empty);
  const emptyRead=showQuotas(host);
  empty.resolve(new Response(JSON.stringify(quota('account-b',0,false))));
  await emptyRead;
  assert.equal(host.children.length,0);
});

test('an empty window list hides the form without losing the same account draft',async()=>{
  const {reads,host}=setup();
  const initial=deferred();
  reads.push(initial);
  const first=showQuotas(host);
  initial.resolve(new Response(JSON.stringify(quota('account-a',100))));
  await first;
  const input=descendants(host,'input')[0];
  input.value='50';
  input.dispatch('input');

  const empty=deferred();
  reads.push(empty);
  const cleared=showQuotas(host);
  empty.resolve(new Response(JSON.stringify(quota('account-a',0,false))));
  await cleared;
  assert.equal(host.children.length,0);

  const restored=deferred();
  reads.push(restored);
  const returned=showQuotas(host);
  restored.resolve(new Response(JSON.stringify(quota('account-a',100))));
  await returned;
  assert.equal(descendants(host,'input')[0].value,'50');
  assert.match(host.textContent,/有尚未保存/u);
});

test('an unconfigured response without an account id preserves drafts until identity is known',async()=>{
  const {reads,host}=setup();
  const initial=deferred();
  reads.push(initial);
  const first=showQuotas(host);
  initial.resolve(new Response(JSON.stringify(quota('account-a',100))));
  await first;
  const input=descendants(host,'input')[0];
  input.value='50';
  input.dispatch('input');

  const unconfigured=deferred();
  reads.push(unconfigured);
  const empty=showQuotas(host);
  unconfigured.resolve(new Response(JSON.stringify({unit:null,windows:[],timezone:'UTC'})));
  await empty;
  assert.equal(host.children.length,0);

  const restored=deferred();
  reads.push(restored);
  const back=showQuotas(host);
  restored.resolve(new Response(JSON.stringify(quota('account-a',100))));
  await back;
  assert.equal(descendants(host,'input')[0].value,'50');
  assert.match(host.textContent,/有尚未保存/u);
});

test('a nonempty response without account identity cannot expose or save another account draft',async()=>{
  const {reads,saveBodies,host}=setup();
  const initial=deferred();
  reads.push(initial);
  const first=showQuotas(host);
  initial.resolve(new Response(JSON.stringify(quota('account-a',100))));
  await first;
  const oldForm=descendants(host,'form')[0];
  const input=descendants(host,'input')[0];
  input.value='50';
  input.dispatch('input');

  const unknown=quota('account-b',70);
  delete unknown.accountId;
  const malformed=deferred();
  reads.push(malformed);
  const invalidRead=showQuotas(host);
  malformed.resolve(new Response(JSON.stringify(unknown)));
  await invalidRead;
  assert.equal(descendants(host,'input').length,0);
  assert.match(host.textContent,/服务暂不可用/u);
  await oldForm.dispatch('submit',{preventDefault(){}});
  assert.equal(saveBodies.length,0);

  const restored=deferred();
  reads.push(restored);
  const recovered=showQuotas(host);
  restored.resolve(new Response(JSON.stringify(quota('account-b',70))));
  await recovered;
  assert.equal(descendants(host,'input')[0].value,'70');
  assert.doesNotMatch(host.textContent,/尚未保存/u);
});

test('a same-account unit change clears drafts before values can be rescaled or submitted',async()=>{
  const {reads,saveBodies,host}=setup();
  const initial=deferred();
  reads.push(initial);
  const first=showQuotas(host);
  initial.resolve(new Response(JSON.stringify(quota('account-a',100))));
  await first;
  const input=descendants(host,'input')[0];
  input.value='50';
  input.dispatch('input');

  const changed=deferred();
  reads.push(changed);
  const refresh=showQuotas(host);
  changed.resolve(new Response(JSON.stringify({
    accountId:'account-a',unit:'cost_micros',timezone:'UTC',
    windows:[{window:'weekly',used:1_000_000,remaining:9_000_000,limit:10_000_000,hardLimit:100_000_000,startAt:1,resetAt:2}]
  })));
  await refresh;
  assert.equal(descendants(host,'input')[0].value,'10');
  assert.match(host.textContent,/额度单位已改变/u);
  await descendants(host,'form')[0].dispatch('submit',{preventDefault(){}});
  assert.equal(saveBodies.length,0);
});

test('a PATCH rejects the old account or unit context before applying its edited amount',async()=>{
  for (const changed of ['account','unit']) {
    const {reads,saveBodies,serverState,host}=setup();
    const initial=deferred();
    reads.push(initial);
    const first=showQuotas(host);
    initial.resolve(new Response(JSON.stringify(quota('account-a',100))));
    await first;
    const input=descendants(host,'input')[0];
    input.value='50';
    input.dispatch('input');
    if (changed==='account') serverState.accountId='account-b';
    else serverState.unit='cost_micros';

    await descendants(host,'form')[0].dispatch('submit',{preventDefault(){}});
    assert.equal(serverState.soft.weekly,100,changed);
    assert.equal(saveBodies.length,1,changed);
    assert.equal(saveBodies[0].expectedAccountId,'account-a',changed);
    assert.equal(saveBodies[0].expectedUnit,'requests',changed);
    assert.equal(descendants(host,'input')[0].value,'50',changed);
    assert.match(host.textContent,/当前数据已变化/u,changed);
  }
});

test('saving visible windows preserves an absent draft until that window returns',async()=>{
  const {reads,saves,saveBodies,saveMethods,serverState,host}=setup();
  const windows=[
    {window:'weekly',used:10,remaining:90,limit:100,hardLimit:200,startAt:1,resetAt:2},
    {window:'monthly',used:20,remaining:180,limit:200,hardLimit:400,startAt:1,resetAt:3}
  ];
  const initial=deferred();
  reads.push(initial);
  const first=showQuotas(host);
  initial.resolve(new Response(JSON.stringify(quota('account-a',100,windows))));
  await first;
  const inputs=descendants(host,'input');
  inputs[1].value='150';
  inputs[1].dispatch('input');

  const partial=deferred();
  reads.push(partial);
  const missing=showQuotas(host);
  partial.resolve(new Response(JSON.stringify(quota('account-a',100,[windows[0]]))));
  await missing;
  assert.equal(descendants(host,'input').length,1);
  assert.match(host.textContent,/部分额度窗口暂不可用/u);
  assert.equal(descendants(host,'button')[0].disabled,false);
  await descendants(host,'form')[0].dispatch('submit',{preventDefault(){}});
  assert.equal(saveBodies.length,0);
  assert.match(host.textContent,/暂不能保存/u);
  serverState.soft.monthly=175; // Another tab changed this value after the page read.
  const weekly=descendants(host,'input')[0];
  weekly.value='80';
  weekly.dispatch('input');
  const save=deferred();
  saves.push(save);
  const saving=descendants(host,'form')[0].dispatch('submit',{preventDefault(){}});
  await turn();
  assert.deepEqual(saveBodies[0],{expectedAccountId:'account-a',expectedUnit:'requests',weekly:80});
  assert.equal(saveMethods[0],'PATCH');
  assert.equal(serverState.soft.monthly,175);
  save.resolve(new Response(JSON.stringify(quota('account-a',80,[{...windows[0],limit:80,remaining:70}]))));
  await saving;
  assert.match(host.textContent,/有尚未保存的自设上限；部分额度窗口暂不可用/u);

  const restored=deferred();
  reads.push(restored);
  const returned=showQuotas(host);
  restored.resolve(new Response(JSON.stringify(quota('account-a',100,windows))));
  await returned;
  assert.equal(descendants(host,'input')[1].value,'150');
  assert.match(host.textContent,/有尚未保存的自设上限/u);
  assert.doesNotMatch(host.textContent,/部分额度窗口暂不可用/u);
  assert.equal(descendants(host,'button')[0].disabled,false);
});

test('a partial save keeps the server value for a previously visible window',async()=>{
  const {reads,saves,saveBodies,serverState,host}=setup();
  const windows=[
    {window:'weekly',used:10,remaining:90,limit:100,hardLimit:200,startAt:1,resetAt:2},
    {window:'monthly',used:20,remaining:180,limit:200,hardLimit:400,startAt:1,resetAt:3}
  ];
  const initial=deferred();
  reads.push(initial);
  const first=showQuotas(host);
  initial.resolve(new Response(JSON.stringify(quota('account-a',100,windows))));
  await first;
  const weekly=descendants(host,'input')[0];
  weekly.value='80';
  weekly.dispatch('input');

  const partial=deferred();
  reads.push(partial);
  const missing=showQuotas(host);
  partial.resolve(new Response(JSON.stringify(quota('account-a',100,[windows[0]]))));
  await missing;
  assert.equal(descendants(host,'button')[0].disabled,false);
  const savedResponse=deferred();
  saves.push(savedResponse);
  const saving=descendants(host,'form')[0].dispatch('submit',{preventDefault(){}});
  await turn();
  assert.deepEqual(saveBodies[0],{expectedAccountId:'account-a',expectedUnit:'requests',weekly:80});
  assert.equal(serverState.soft.monthly,200);
  savedResponse.resolve(new Response(JSON.stringify(quota('account-a',80,[{...windows[0],limit:80,remaining:70}]))));
  await saving;
});

test('a multi-window save submits each window while displaying edited values independently',async()=>{
  const {reads,saves,saveBodies,host}=setup();
  const initial=deferred();
  reads.push(initial);
  const first=showQuotas(host);
  initial.resolve(new Response(JSON.stringify(quota('account-a',100,[
    {window:'weekly',used:10,remaining:90,limit:100,hardLimit:200,startAt:1,resetAt:2},
    {window:'monthly',used:20,remaining:180,limit:200,hardLimit:400,startAt:1,resetAt:3}
  ]))));
  await first;
  const [weekly,monthly]=descendants(host,'input');
  weekly.value='50';
  weekly.dispatch('input');
  assert.equal(monthly.value,'200');
  monthly.value='150';
  monthly.dispatch('input');
  const save=deferred();
  saves.push(save);
  const saving=descendants(host,'form')[0].dispatch('submit',{preventDefault(){}});
  await turn();
  assert.deepEqual(saveBodies[0],{expectedAccountId:'account-a',expectedUnit:'requests',weekly:50,monthly:150});
  save.resolve(new Response(JSON.stringify(quota('account-a',50,[
    {window:'weekly',used:10,remaining:40,limit:50,hardLimit:200,startAt:1,resetAt:2},
    {window:'monthly',used:20,remaining:130,limit:150,hardLimit:400,startAt:1,resetAt:3}
  ]))));
  await saving;
  assert.equal(descendants(host,'input')[0].value,'50');
  assert.equal(descendants(host,'input')[1].value,'150');
  assert.doesNotMatch(host.textContent,/尚未保存/u);
});

test('a delayed refresh during a save cannot enable a second out-of-order PATCH',async()=>{
  const {reads,saves,saveBodies,serverState,host}=setup();
  const initial=deferred();
  reads.push(initial);
  const first=showQuotas(host);
  initial.resolve(new Response(JSON.stringify(quota('account-a',100))));
  await first;
  const input=descendants(host,'input')[0];
  input.value='50';
  input.dispatch('input');

  const write=deferred();
  saves.push(write);
  const form=descendants(host,'form')[0];
  const saving=form.dispatch('submit',{preventDefault(){}});
  await turn();
  await showQuotas(host);
  input.value='25';
  await form.dispatch('submit',{preventDefault(){}});
  assert.equal(saveBodies.length,1);
  assert.equal(serverState.soft.weekly,50);
  assert.equal(input.disabled,true);

  const deferredRefresh=deferred();
  reads.push(deferredRefresh);
  write.resolve(new Response(JSON.stringify(quota('account-a',50))));
  await saving;
  await turn();
  deferredRefresh.resolve(new Response(JSON.stringify(quota('account-a',50))));
  await turn();
  assert.equal(saveBodies.length,1);
  assert.match(host.textContent,/40 剩余/u);
  assert.equal(descendants(host,'input')[0].value,'50');
});

test('an empty response invalidates delayed push settings and old form submissions',async()=>{
  const {reads,pushes,saveBodies,host}=setup();
  const delayedPush=deferred();
  pushes.push(delayedPush);
  const initial=deferred();
  reads.push(initial);
  const first=showQuotas(host);
  initial.resolve(new Response(JSON.stringify(quota('account-a',100))));
  await first;
  const oldForm=descendants(host,'form')[0];

  const empty=deferred();
  reads.push(empty);
  const latest=showQuotas(host);
  empty.resolve(new Response(JSON.stringify(quota('account-a',0,false))));
  await latest;
  assert.equal(host.children.length,0);
  delayedPush.resolve(new Response(JSON.stringify({configured:true,enabled:false})));
  await turn();
  await oldForm.dispatch('submit',{preventDefault(){}});
  assert.equal(saveBodies.length,0);
  assert.equal(host.children.length,0);
});

test('a failed refresh invalidates old push controls and old form submissions',async()=>{
  const {reads,pushes,saveBodies,host}=setup();
  const delayedPush=deferred();
  pushes.push(delayedPush);
  const initial=deferred();
  reads.push(initial);
  const first=showQuotas(host);
  initial.resolve(new Response(JSON.stringify(quota('account-a',100))));
  await first;
  const oldForm=descendants(host,'form')[0];

  const failed=deferred();
  reads.push(failed);
  const refresh=showQuotas(host);
  failed.reject(new Error('offline'));
  await refresh;
  delayedPush.resolve(new Response(JSON.stringify({configured:true,enabled:false})));
  await turn();
  await oldForm.dispatch('submit',{preventDefault(){}});
  assert.equal(saveBodies.length,0);
  assert.match(host.textContent,/服务暂不可用/u);
});

test('a refresh requested during a save discovers the switched account after the save settles',async()=>{
  const {reads,saves,host}=setup();
  const initial=deferred();
  reads.push(initial);
  const first=showQuotas(host);
  initial.resolve(new Response(JSON.stringify(quota('account-a',100))));
  await first;
  const input=descendants(host,'input')[0];
  input.value='50';
  input.dispatch('input');

  const write=deferred();
  saves.push(write);
  const saving=descendants(host,'form')[0].dispatch('submit',{preventDefault(){}});
  await turn();
  await showQuotas(host);
  const switched=deferred();
  reads.push(switched);
  write.resolve(new Response(JSON.stringify(quota('account-a',50))));
  await saving;
  await turn();
  switched.resolve(new Response(JSON.stringify(quota('account-b',70))));
  await turn();
  assert.match(host.textContent,/60 剩余/u);
  assert.equal(descendants(host,'input')[0].value,'70');
});
