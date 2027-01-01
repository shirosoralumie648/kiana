import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import vm from 'node:vm';

const source=readFileSync(new URL('../web/pm-handoff.js',import.meta.url),'utf8');
const language=readFileSync(new URL('../web/pm-language.js',import.meta.url),'utf8');
function page() {
  const nodes=new Map(), storage=new Map(), calls=[];
  function node(id='') {
    return {id,value:'',hidden:false,textContent:'',children:[],onclick:null,
      get options(){return this.children;},get selectedOptions(){return this.children.filter(c=>c.value===this.value);},
      append(...v){this.children.push(...v);if(this.id==='pm-handoff-target'&&!this.value)this.value=v[0].value;},
      replaceChildren(...v){this.children=v;if(this.id==='pm-handoff-target')this.value=v[0]?.value||'';}};
  }
  function get(id){if(!nodes.has(id))nodes.set(id,node(id));return nodes.get(id);}
  const initial={sessions:[{id:'phone',browser:'Phone',os:'OS',lastUsedAt:1}],handoffs:[]};
  const ctx=vm.createContext({document:{getElementById:get,createElement:()=>node()},sessionStorage:{getItem:k=>storage.get(k)??null,setItem:(k,v)=>storage.set(k,String(v)),removeItem:k=>storage.delete(k)},
    fetch:async (_url,opts)=>{const body=opts.method==='POST'?JSON.parse(opts.body):null;if(body)calls.push(body);return {ok:true,json:async()=>body?{}:initial};},
    AbortSignal,Date,JSON,confirm:()=>true,account:'alice',input:{value:'',addEventListener(name,fn){this[name]=fn;}},busy:false,draftPending:false,usable:()=>true,
    accountHeaders:()=>({}),options:{},fresh:()=>({}),clearTime:()=>{},draftReview:null,saveDraft:()=>{},scopeLabel:()=>{},draftReviewNotice:()=>{},controls:()=>{}});
  const listeners=new Map();
  ctx.window=ctx;
  ctx.document.documentElement={lang:'zh-CN'};
  ctx.document.addEventListener=(name,fn)=>listeners.set(name,fn);
  const descendants=n=>[n,...n.children.flatMap(descendants)];
  get('pm-handoff').querySelectorAll=()=>[...nodes.values()].flatMap(descendants);
  get('pm-handoff').open=true;
  vm.runInContext(language,ctx);
  vm.runInContext(source,ctx);
  return {ctx,get,storage,calls,initial,run:s=>vm.runInContext(s,ctx),
    switchLanguage(lang){ctx.document.documentElement.lang=lang;listeners.get('console-preferences')?.();}};
}
const tick=()=>new Promise(resolve=>setImmediate(resolve));

test('offer keeps exact source text and blocks an unconfirmed send',async()=>{
  const p=page();p.run('pmHandoff.refreshSoon()');await tick();
  p.ctx.input.value='line_  \nend ';
  await p.get('pm-handoff-offer').onclick();assert.equal(p.calls.length,0);
  p.get('pm-handoff-target').value='phone';
  p.ctx.draftPending=true;await p.get('pm-handoff-offer').onclick();assert.equal(p.calls.length,0);
  p.ctx.draftPending=false;await p.get('pm-handoff-offer').onclick();
  assert.equal(p.calls[0].op,'offer');assert.equal(p.calls[0].text,'line_  \nend ');assert.equal(p.ctx.input.value,'line_  \nend ');
});

test('claim preserves existing local text and binds the resulting request',async()=>{
  const p=page();p.ctx.input.value='local original';
  p.initial.handoffs=[{id:'transfer',direction:'incoming',state:'offered',text:'new_ \nend ',createdAt:1,expiresAt:100}];
  p.run('pmHandoff.refreshSoon()');await tick();
  const row=p.get('pm-handoff-list').children[0];
  await row.children.find(x=>x.textContent==='接着写').onclick();
  assert.equal(p.ctx.input.value,'new_ \nend ');
  assert.equal(p.run('pmHandoff.requestHeader()'),'transfer');
  assert.equal(p.storage.get('kiana.pm.handoff.alice.backup'),'local original');
  p.run("pmHandoff.submitted('r1')");await tick();
  assert.equal(p.run('pmHandoff.requestHeader()'),'');
  assert.ok(p.calls.some(c=>c.op==='ack_submission'&&c.request==='r1'));
  assert.equal(p.storage.get('kiana.pm.handoff.alice.backup'),'local original');
});

test('switching accounts removes previous preview before refresh returns',async()=>{
  const p=page();p.initial.handoffs=[{id:'h',direction:'incoming',state:'offered',text:'private',createdAt:1,expiresAt:100}];
  p.run('pmHandoff.refreshSoon()');await tick();assert.equal(p.get('pm-handoff-list').children.length,1);
  p.ctx.account='bob';p.run('pmHandoff.refreshSoon()');assert.equal(p.get('pm-handoff-list').children.length,0);
});

test('typing during a delayed claim is preserved before the composer changes',async()=>{
  const p=page();p.ctx.input.value='local';
  p.initial.handoffs=[{id:'h',direction:'incoming',state:'offered',text:'handoff',createdAt:1,expiresAt:100}];
  let release;
  p.ctx.fetch=async (_url,opts)=>{
    if(opts.method==='POST'){
      const body=JSON.parse(opts.body);p.calls.push(body);
      if(body.op==='claim')await new Promise(resolve=>{release=resolve;});
      return {ok:true,json:async()=>({})};
    }
    return {ok:true,json:async()=>p.initial};
  };
  p.run('pmHandoff.refreshSoon()');await tick();
  const row=p.get('pm-handoff-list').children[0];
  const taking=row.children.find(x=>x.textContent==='接着写').onclick();
  await tick();p.ctx.input.value='local with new typing';release();await taking;
  assert.equal(p.storage.get('kiana.pm.handoff.alice.backup'),'local with new typing');
  assert.equal(p.ctx.input.value,'handoff');
});

test('failed backup after a delayed claim leaves the live composer intact',async()=>{
  const p=page();p.ctx.input.value='local';
  p.initial.handoffs=[{id:'h',direction:'incoming',state:'offered',text:'handoff',createdAt:1,expiresAt:100}];
  let release;
  p.ctx.fetch=async (_url,opts)=>{
    if(opts.method==='POST'){
      const body=JSON.parse(opts.body);
      if(body.op==='claim')await new Promise(resolve=>{release=resolve;});
      return {ok:true,json:async()=>({})};
    }
    return {ok:true,json:async()=>p.initial};
  };
  p.run('pmHandoff.refreshSoon()');await tick();
  const taking=p.get('pm-handoff-list').children[0].children.find(x=>x.textContent==='接着写').onclick();
  await tick();p.ctx.input.value='new input';
  const original=p.ctx.sessionStorage.setItem;
  p.ctx.sessionStorage.setItem=(key,value)=>{if(key.endsWith('.backup'))throw Error('full');original(key,value);};
  release();await taking;
  assert.equal(p.ctx.input.value,'new input');
  assert.equal(JSON.parse(p.storage.get('kiana.pm.handoff.alice.active')).claimed,false);
  assert.equal(p.run('pmHandoff.requestHeader()'),'');
  assert.equal(p.run('pmHandoff.busy()'),true);
  // Exercise the actual composer send entry: an ambiguous claim must not
  // mark a new submission pending or call refresh with the local original.
  const pm=readFileSync(new URL('../web/pm.js',import.meta.url),'utf8');
  p.ctx.ready=true;p.ctx.markDraftPending=()=>{throw Error('must not submit');};
  p.ctx.refresh=()=>{throw Error('must not request');};
  vm.runInContext(pm.slice(pm.indexOf('function actionKey(value){'),pm.indexOf('function currentTask(){')),p.ctx);
  assert.equal(await p.run("send({type:'message',text:'new input'})"),false);
  let decisions=0;p.ctx.retry=null;p.ctx.planning=null;p.ctx.crypto={randomUUID:()=> 'decision-id'};
  p.ctx.refresh=async()=>{decisions++;return {ok:false,status:409};};
  p.ctx.reportDecisionFailure=()=>{};
  assert.equal(await p.run("send({type:'decide'})"),false);
  assert.equal(decisions,1);
});

test('handoff is admitted by the public API route gate',()=>{
  const routing=readFileSync(new URL('../src/service/capabilities.rs',import.meta.url),'utf8');
  assert.match(routing,/\| "\/api\/pm\/handoff"/u);
});


test('damaged local handoff state can be recovered without sending or losing text',async()=>{
  const p=page();p.ctx.input.value='do not lose';
  p.storage.set('kiana.pm.handoff.alice.active','{broken');
  p.run('pmHandoff.refreshSoon()');await tick();
  assert.equal(p.run('pmHandoff.busy()'),true);
  assert.equal(p.get('pm-handoff-detach').hidden,false);
  p.get('pm-handoff-detach').onclick();
  assert.equal(p.ctx.input.value,'');
  assert.equal(p.storage.get('kiana.pm.handoff.alice.received'),'do not lose');
  assert.equal(p.run('pmHandoff.busy()'),false);
  p.get('pm-handoff-restore-received').onclick();
  assert.equal(p.get('pm-handoff-list').children.at(-1).textContent,'do not lose');
});


test('damaged state recovery stays available if backup storage fails',async()=>{
  const p=page();p.ctx.input.value='keep me';
  p.storage.set('kiana.pm.handoff.alice.active','broken');
  p.run('pmHandoff.refreshSoon()');await tick();
  const set=p.ctx.sessionStorage.setItem;
  p.ctx.sessionStorage.setItem=(key,value)=>{if(key.endsWith('.received'))throw Error('full');set(key,value);};
  p.get('pm-handoff-detach').onclick();
  assert.equal(p.ctx.input.value,'keep me');
  assert.equal(p.get('pm-handoff-detach').hidden,false);
  assert.equal(p.run('pmHandoff.busy()'),true);
  p.ctx.sessionStorage.setItem=set;p.get('pm-handoff-detach').onclick();
  assert.equal(p.storage.get('kiana.pm.handoff.alice.received'),'keep me');
  assert.equal(p.run('pmHandoff.busy()'),false);
});

test('an unconfirmed handoff submission retries the same request and handoff after recovery',async()=>{
  const p=page();const sent=[];let count=0;
  p.storage.set('kiana.pm.handoff.alice.active',JSON.stringify({id:'handoff-1',claimed:true,text:'draft'}));
  Object.assign(p.ctx,{
    ready:true,view:{tickets:[]},sequence:0,timer:null,expiry:null,deadline:0,reading:false,dirty:false,
    retry:null,planning:null,submissionAbort:null,socket:null,document:{...p.ctx.document,hidden:true},
    setTimeout:()=>1,clearTimeout:()=>{},AbortController,crypto:{randomUUID:()=> 'request-1'},
    warn:()=>{},clearDecision:()=>{},connection:()=>{},chatLatest:()=>{},pmText:zh=>zh,
    startPlanning:(id,text,isRetry)=>{p.ctx.planning={id,text,isRetry};},
    endPlanning:()=>{p.ctx.planning=null;},
    draftOwner:'alice',pendingRetry:null,retrySelected:false,draftPendingNotice:()=>{},draftEnabled:()=>true,draftPendingKey:()=> 'kiana.pm.draft.alice.pending',
    retain:next=>{p.ctx.view=next;p.ctx.ready=true;},showTab:()=>{},waiting:()=>false,
    reportDecisionFailure:()=>{},showDelivery:()=>{},
    fetch:async (url,opts)=>{
      if(url!=='/api/pm')return {ok:true,json:async()=>({sessions:[],handoffs:[]})};
      sent.push({header:opts.headers['X-Kiana-Draft-Handoff'],request:JSON.parse(opts.body)});
      if(++count===1)throw Error('lost response');
      return {ok:true,status:200,json:async()=>({tickets:[]}),headers:{get:key=>key==='X-Kiana-Account'?'alice':key==='X-Kiana-Expires'?String(Date.now()+600000):null}};
    },
  });
  p.ctx.input.value='draft';
  const conversation=readFileSync(new URL('../web/pm-conversation.js',import.meta.url),'utf8');
  vm.runInContext(conversation.slice(conversation.indexOf('function markDraftPending('),conversation.indexOf('function draftPendingNotice()')),p.ctx);
  const pm=readFileSync(new URL('../web/pm.js',import.meta.url),'utf8');
  vm.runInContext(pm.slice(pm.indexOf('async function refresh(request=null){'),pm.indexOf('function currentTask(){')),p.ctx);
  assert.equal(await p.run("send({type:'message',text:'draft',access:'read'})"),false);
  assert.equal(p.ctx.pendingRetry.id,'request-1');
  assert.equal(JSON.parse(p.storage.get('kiana.pm.draft.alice.pending')).id,'request-1');
  assert.equal(p.run('pmHandoff.requestHeader()'),'handoff-1');
  // #715 restores the pending id and canonical key only after user review.
  p.ctx.retry=JSON.parse(p.storage.get('kiana.pm.draft.alice.pending'));p.ctx.ready=true;p.ctx.planning=null;
  assert.equal(await p.run("send({access:'read',text:'draft',type:'message'})"),true);
  assert.deepEqual(sent.map(x=>x.request.id),['request-1','request-1']);
  assert.deepEqual(sent.map(x=>x.header),['handoff-1','handoff-1']);
  assert.equal(p.ctx.pendingRetry,null);
  assert.equal(p.storage.has('kiana.pm.draft.alice.pending'),false);
  assert.equal(p.run('pmHandoff.requestHeader()'),'');
});

test('a late claim response cannot replace a different account’s composer',async()=>{
  const p=page();
  p.initial.handoffs=[{id:'h',direction:'incoming',state:'offered',text:'private'}];
  p.run('pmHandoff.refreshSoon()');await tick();
  let finish;
  p.ctx.fetch=async()=>({ok:true,json:()=>new Promise(resolve=>{finish=resolve;})});
  const taking=p.get('pm-handoff-list').children[0].children.find(x=>x.textContent==='接着写').onclick();
  await tick();p.ctx.account='bob';p.ctx.input.value='bob draft';p.run('pmHandoff.reset()');
  finish({claimed:true});await taking;
  assert.equal(p.ctx.input.value,'bob draft');
  assert.equal(p.run('pmHandoff.requestHeader()'),'');
  assert.equal(p.storage.has('kiana.pm.handoff.bob.active'),false);
});

test('pending submission, declined replacement and repeated claim never send or overwrite',async()=>{
  const p=page();
  p.initial.handoffs=[{id:'h',direction:'incoming',state:'offered',text:'exact_  \n '}];
  p.ctx.input.value='local';p.run('pmHandoff.refreshSoon()');await tick();
  const take=p.get('pm-handoff-list').children[0].children.find(x=>x.textContent==='接着写').onclick;
  p.ctx.draftPending=true;await take();
  p.ctx.draftPending=false;p.ctx.confirm=()=>false;await take();
  assert.equal(p.ctx.input.value,'local');assert.equal(p.calls.length,0);
  p.ctx.confirm=()=>true;p.initial.handoffs[0].state='claimed';await take();
  assert.equal(p.ctx.input.value,'exact_  \n ');assert.equal(p.ctx.draftReview.legacy,true);
  p.ctx.input.value='edited';await take();
  assert.equal(p.ctx.input.value,'edited');assert.deepEqual(p.calls.map(x=>x.op),['claim']);
  assert.equal(p.storage.get('kiana.pm.handoff.alice.backup'),'local');
  p.initial.handoffs=[];p.get('pm-handoff-refresh').onclick();await tick();
  assert.equal(p.run('pmHandoff.busy()'),true);
  p.get('pm-handoff-detach').onclick();p.get('pm-handoff-restore').onclick();
  assert.equal(p.ctx.input.value,'local');assert.equal(p.storage.get('kiana.pm.handoff.alice.received'),'edited');
});

test('failed offer and a disappeared recipient keep the exact local draft',async()=>{
  const p=page();p.ctx.input.value='local_ \n  ';p.run('pmHandoff.refreshSoon()');await tick();
  p.get('pm-handoff-target').value='phone';
  const fetch=p.ctx.fetch;
  p.ctx.fetch=async()=>{throw Error('offline');};
  await p.get('pm-handoff-offer').onclick();
  assert.equal(p.ctx.input.value,'local_ \n  ');assert.match(p.get('pm-handoff-status').textContent,/未确认/u);
  p.ctx.fetch=fetch;p.initial.sessions=[{id:'different',browser:'Other'}];
  p.get('pm-handoff-refresh').onclick();await tick();
  assert.equal(p.get('pm-handoff-target').value,'');
  await p.get('pm-handoff-offer').onclick();assert.equal(p.calls.length,0);
});

test('disabled retention clears handoff text and never records subsequent input',async()=>{
  const p=page(), key='kiana.pm.handoff.alice.';
  p.storage.set(key+'active',JSON.stringify({id:'h',text:'private',claimed:true}));
  p.storage.set(key+'backup','local original');
  p.ctx.draftMode='enabled';p.ctx.draftOwner='alice';
  p.ctx.draftEnabled=()=>p.storage.get('enabled')!=='off';
  p.ctx.draftKey=()=> 'draft';p.ctx.draftScopeKey=()=> 'scope';p.ctx.draftPendingKey=()=> 'pending';
  const conversation=readFileSync(new URL('../web/pm-conversation.js',import.meta.url),'utf8');
  vm.runInContext(conversation.slice(conversation.indexOf("document.getElementById('pm-draft').onchange="),conversation.indexOf("document.getElementById('pm-history-form').onsubmit=")),p.ctx);
  const checkbox=p.get('pm-draft');
  p.ctx.confirm=()=>false;checkbox.onchange({target:checkbox});
  assert.equal(checkbox.checked,true);assert.equal(p.storage.get(key+'backup'),'local original');
  const write=p.ctx.sessionStorage.setItem;
  p.ctx.confirm=()=>true;let warning='';p.ctx.warn=text=>{warning=text;};
  for(const fail of [()=>{throw Error('storage full');},()=>{}]){
    p.ctx.sessionStorage.setItem=(key,value)=>key==='enabled'?fail():write(key,value);
    warning='';checkbox.checked=false;checkbox.onchange({target:checkbox});
    assert.equal(checkbox.checked,true);assert.match(warning,/未能确认/u);
    assert.equal(p.storage.get(key+'backup'),'local original');
    assert.equal(JSON.parse(p.storage.get(key+'active')).text,'private');
  }
  p.ctx.sessionStorage.setItem=write;checkbox.checked=false;checkbox.onchange({target:checkbox});
  p.ctx.input.value='new private input';p.ctx.input.input();
  assert.deepEqual(JSON.parse(p.storage.get(key+'active')),{id:'h',claimed:true});
  assert.equal(p.storage.has(key+'backup'),false);
  assert.equal(p.run('pmHandoff.requestHeader()'),'h');
});

test('failed local restore or disabled persistence does not discard the only backup',()=>{
  const p=page(), key='kiana.pm.handoff.alice.backup';
  p.storage.set(key,'only draft');p.ctx.draftKey=()=> 'draft';
  p.ctx.draftEnabled=()=>false;
  p.get('pm-handoff-restore').onclick();
  assert.equal(p.ctx.input.value,'');assert.equal(p.storage.get(key),'only draft');
  p.ctx.draftEnabled=()=>true;
  p.get('pm-handoff-restore').onclick();
  assert.equal(p.ctx.input.value,'only draft');assert.equal(p.storage.get(key),'only draft');
  p.ctx.input.value='';p.ctx.saveDraft=()=>p.storage.set('draft',p.ctx.input.value);
  p.get('pm-handoff-restore').onclick();
  assert.equal(p.storage.get('draft'),'only draft');assert.equal(p.storage.has(key),false);
});

test('surviving browser must explicitly resolve a lost peer without submitting',async()=>{
  const p=page();p.ctx.input.value='source draft';
  const item={id:'h',state:'sending',direction:'outgoing',peerLive:0};
  p.initial.handoffs=[item];p.run('pmHandoff.refreshSoon()');await tick();
  assert.equal(p.run('pmHandoff.busy()'),true);
  const button=()=>p.get('pm-handoff-list').children[0].children.at(-1);
  p.ctx.confirm=()=>false;await button().onclick();assert.equal(p.calls.length,0);
  p.ctx.confirm=()=>true;await button().onclick();
  assert.equal(p.ctx.input.value,'source draft');
  item.state='sent';item.direction='incoming';
  p.get('pm-handoff-refresh').onclick();await tick();
  await button().onclick();
  assert.deepEqual(p.calls.map(x=>x.op),['abandon','acknowledge']);
});

test('English handoff consent describes storage and expiry before sending any text',async()=>{
  const p=page();p.switchLanguage('en');p.run('pmHandoff.refreshSoon()');await tick();
  const target=p.get('pm-handoff-target');
  target.value='phone';
  p.ctx.input.value='撤销交接\n  private ';
  let notice='';
  p.ctx.confirm=text=>{notice=text;return false;};
  await p.get('pm-handoff-offer').onclick();
  for(const phrase of ['Phone','plain text','cloud database','30 minutes','15 minutes','delayed','revoke'])
    assert.ok(notice.includes(phrase),phrase);
  assert.equal(p.calls.length,0);
  assert.equal(p.ctx.input.value,'撤销交接\n  private ');
  p.ctx.confirm=()=>true;
  await p.get('pm-handoff-offer').onclick();
  assert.deepEqual(p.calls,[{op:'offer',target:'phone',text:'撤销交接\n  private '}]);
  assert.match(p.get('pm-handoff-status').textContent,/original/);
  p.switchLanguage('zh-CN');
  assert.match(p.get('pm-handoff-status').textContent,/原稿/);
  assert.equal(target.value,'phone');
});

test('changing language updates live handoff controls without translating drafts or claiming them',async()=>{
  const p=page();
  p.initial.handoffs=[{id:'h',direction:'incoming',state:'offered',text:'等待领取',createdAt:1,expiresAt:100}];
  p.run('pmHandoff.refreshSoon()');await tick();
  const [label,preview,take,revoke]=p.get('pm-handoff-list').children[0].children;
  p.get('pm-handoff-target').value='phone';
  p.ctx.input.value='接着写';
  p.switchLanguage('en');
  assert.match(label.textContent,/From Browser .*Awaiting pickup.*Expires/);
  assert.equal(preview.textContent,'等待领取');
  assert.equal(p.ctx.input.value,'接着写');
  assert.equal(p.get('pm-handoff-target').value,'phone');
  assert.equal(take.textContent,'Continue writing');
  assert.equal(revoke.textContent,'Revoke handoff');
  assert.equal(p.calls.length,0);
  await take.onclick();
  assert.equal(p.ctx.input.value,'等待领取');
  assert.equal(p.storage.get('kiana.pm.handoff.alice.backup'),'接着写');
  assert.match(p.get('pm-handoff-status').textContent,/project, device and permissions/);
  p.run('pmHandoff.reset()');p.switchLanguage('zh-CN');
  assert.equal(p.get('pm-handoff-status').textContent,'');
});
