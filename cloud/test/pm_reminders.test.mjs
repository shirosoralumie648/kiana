import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import vm from 'node:vm';

const script=readFileSync(new URL('../web/pm-reminders.js',import.meta.url),'utf8');
const cards=readFileSync(new URL('../web/pm-cards.js',import.meta.url),'utf8');
const queue=cards.slice(cards.indexOf('function approvalQueue('),cards.indexOf('function activeApproval('));
function setup(result){
  const calls=[], notices=[], events={};
  const item={taskId:'task',requestId:'first',instanceId:'v1',revision:'0123456789abcdef0123456789abcdef',dueAt:10,expiresAt:Date.now()+60000};
  const container={append:row=>notices.push(row),replaceChildren(){}};
  const context=vm.createContext({Date,JSON,Number,Set,AbortSignal,performance,document:{hidden:false,querySelector:()=>container,addEventListener:(name,fn)=>{events[name]=fn;},createElement:()=>({setAttribute(){}})},
    node:(_tag,text)=>({text,children:[],append(...nodes){this.children.push(...nodes);},remove(){this.removed=true;}}),
    button:(text,onclick)=>({text,onclick}),fact:text=>({text}),pmText:zh=>zh,
    accountHeaders:()=>({}),renderCards(){},view:{tickets:[{taskId:'task',approvals:[{...item,summary:'核对材料'},{...item,requestId:'second',instanceId:'v2',summary:'核对材料'}]}]},account:'user',showTab(){},warn(){},
    clearTimeout(){},setTimeout(fn,ms){if(ms===1000)queueMicrotask(fn);return 1;},
    fetch:async (_url,options)=>{const request=JSON.parse(options.body);calls.push(request);
      const body=request.op==='list'?{reminders:[item]}:request.op==='start'?{status:'waiting',probeId:'probe'}:request.op==='claim'?(typeof result==='function'?await result():result):{ok:true};
      return {ok:true,json:async()=>body};}});
  vm.runInContext(queue+script,context);
  return {context,calls,notices,events};
}
test('pending claim sends the exact identity and displays a return action',async()=>{
  const {context,calls,notices}=setup({status:'pending',claimId:'lease',claimUntil:Date.now()+30000});
  await vm.runInContext('reminderCheck()',context);
  const claim=calls.find(call=>call.op==='claim');
  assert.deepEqual([claim.task_id,claim.request_id,claim.instance_id,claim.probe_id],['task','first','v1','probe']);
  assert.ok(notices[0].children.some(child=>child.text==='回到这条审批'));
});
test('unknown never presents an approval as pending',async()=>{
  const {context,notices}=setup({status:'unknown'});
  await vm.runInContext('reminderCheck()',context);
  assert.match(notices[0].children[0].text,/无法核实/);
  assert.ok(!notices[0].children.some(child=>child.text==='回到这条审批'));
});

test('a claim completed while hidden is released and checked again on return',async()=>{
  let resolveClaim;
  const gate=new Promise(resolve=>{resolveClaim=resolve;});
  const {context,calls,notices,events}=setup(()=>gate);
  const checking=vm.runInContext('reminderCheck()',context);
  while(!calls.some(call=>call.op==='claim'))await new Promise(resolve=>setImmediate(resolve));
  context.document.hidden=true;
  resolveClaim({status:'pending',claimId:'lease',claimUntil:Date.now()+30000});
  await checking;
  assert.equal(notices.length,0);
  assert.ok(!calls.some(call=>call.op==='ack'));
  assert.ok(calls.some(call=>call.op==='release'&&call.claim_id==='lease'));
  context.document.hidden=false;events.visibilitychange();
  await new Promise(resolve=>setImmediate(resolve));
  assert.ok(calls.filter(call=>call.op==='start').length>=2);
});
test('late save cannot clear the next account draft',async()=>{
  let finish;
  const gate=new Promise(resolve=>{finish=resolve;});
  const {context}=setup({status:'unknown'});
  context.fetch=async()=>{await gate;return {ok:true,json:async()=>({ok:true})};};
  context.fact=text=>({text});
  context.document.createElement=()=>({value:'',setAttribute(){}});
  const controls=vm.runInContext("reminderControls({taskId:'task'},{requestId:'first',instanceId:'v1',expiresAt:Date.now()+3600000})",context);
  const input=controls.children.find(child=>'oninput' in child);
  const future=new Date(Date.now()+600000);
  input.value=new Date(future.getTime()-future.getTimezoneOffset()*60000).toISOString().slice(0,19);input.oninput();
  const save=controls.children.find(child=>child.text==='提醒我再看');
  const pending=save.onclick();
  vm.runInContext("reminderReset();reminderDrafts.set('task\\u0000first\\u0000v1',{value:'new account',zone:'UTC'})",context);
  finish();await pending;
  assert.equal(vm.runInContext("reminderDrafts.get('task\\u0000first\\u0000v1').value",context),'new account');
});

test('a revoked or rescheduled claim is not displayed after validation',async()=>{
  const {context,notices}=setup({status:'unknown'});
  context.fetch=async()=>({ok:true,json:async()=>({ok:false})});
  await vm.runInContext("reminderDeliver({item:{revision:'rev',taskId:'task',requestId:'first',instanceId:'v1',expiresAt:Date.now()+60000},id:{},claimId:'lease',until:Date.now()+10000,untilMonotonic:performance.now()+10000,visibility:0})",context);
  assert.equal(notices.length,0);
});
test('a rejected acknowledgement removes the notice and reports failure',async()=>{
  const {context,notices}=setup({status:'unknown'});
  const warnings=[];context.warn=text=>warnings.push(text);
  context.fetch=async(_url,options)=>({ok:true,json:async()=>JSON.parse(options.body).op==='validate'?{ok:true}:{ok:false}});
  await vm.runInContext("reminderDeliver({item:{revision:'rev',taskId:'task',requestId:'first',instanceId:'v1',expiresAt:Date.now()+60000},id:{},claimId:'lease',until:Date.now()+10000,untilMonotonic:performance.now()+10000,visibility:0})",context);
  assert.equal(notices.length,1);
  assert.equal(notices[0].removed,true);
  assert.match(warnings[0],/提醒已变化/);
});

test('hide then show while claim is in flight releases the old result',async()=>{
  let resolveClaim;
  const gate=new Promise(resolve=>{resolveClaim=resolve;});
  const {context,calls,notices,events}=setup(()=>gate);
  const checking=vm.runInContext('reminderCheck()',context);
  while(!calls.some(call=>call.op==='claim'))await new Promise(resolve=>setImmediate(resolve));
  context.document.hidden=true;events.visibilitychange();
  context.document.hidden=false;events.visibilitychange();
  resolveClaim({status:'pending',claimId:'lease',claimUntil:Date.now()+30000});
  await checking;
  assert.equal(notices.length,0);
  assert.ok(calls.some(call=>call.op==='release'&&call.claim_id==='lease'));
  assert.ok(!calls.some(call=>call.op==='ack'||call.op==='validate'));
});

test('a completed, expired or replaced approval never gets an unknown prompt for its namesake',async()=>{
  for(const change of [cards=>cards.shift(),cards=>cards[0].expiresAt=0,cards=>cards[0].instanceId='replacement']){
    const {context,notices,calls}=setup({status:'unknown'});
    change(context.view.tickets[0].approvals);
    await vm.runInContext('reminderCheck()',context);
    assert.equal(notices.length,0);
    assert.ok(calls.every(call=>call.op==='list'));
  }
});

test('a replacement during validation prevents display and releases the lease',async()=>{
  const {context,calls,notices}=setup({status:'pending',claimId:'lease',claimUntil:Date.now()+30000});
  const request=context.fetch;
  context.fetch=async(url,options)=>{
    if(JSON.parse(options.body).op==='validate')context.view.tickets[0].approvals[0].instanceId='replacement';
    return request(url,options);
  };
  await vm.runInContext('reminderCheck()',context);
  assert.equal(notices.length,0);
  assert.ok(calls.some(call=>call.op==='release'));
  assert.ok(!calls.some(call=>call.op==='ack'));
});

test('editing an online reminder wakes the page before the next 15 second poll',async()=>{
  const {context,calls}=setup({status:'unknown'});
  let now=Date.parse('2026-12-30T10:02:50Z'), scheduled;
  context.Date=class extends Date{static now(){return now;}};
  context.setTimeout=(fn,ms)=>{if(ms===1000)queueMicrotask(fn);else scheduled={fn,ms};return 1;};
  const card=context.view.tickets[0].approvals[0];
  card.expiresAt=now+10000;
  const item={...card,taskId:'task',dueAt:now+9000};
  context.fetch=async(_url,options)=>{
    const action=JSON.parse(options.body);
    calls.push(action);
    if(action.op==='set'){item.dueAt=action.due_at;item.revision='new';}
    return {ok:true,json:async()=>action.op==='list'?{reminders:[{...item}]}:{status:'unknown'}};
  };
  await vm.runInContext('reminderCheck()',context);
  now+=1000;
  const box=vm.runInContext('reminderControls(view.tickets[0],view.tickets[0].approvals[0])',context);
  const input=box.children.find(child=>'oninput' in child);
  const due=new Date(now+4000);
  input.value=new Date(+due-due.getTimezoneOffset()*60000).toISOString().slice(0,19);
  input.oninput();
  await box.children.find(child=>child.text==='修改提醒').onclick();
  assert.equal(scheduled.ms,4000);
  now+=scheduled.ms;
  await scheduled.fn();
  assert.deepEqual(calls.filter(call=>call.op==='start').map(call=>call.revision),['new']);
  assert.ok(scheduled.ms>0,'already due reminders must not spin');
});

test('unknown rows disappear on successful verification and pending rows on completion',async()=>{
  let status='unknown';
  const {context,notices}=setup(()=>({status,claimId:'lease',claimUntil:Date.now()+30000}));
  await vm.runInContext('reminderCheck()',context);
  status='pending';
  await vm.runInContext('reminderCheck()',context);
  assert.equal(notices.length,2);
  assert.equal(notices[0].removed,true);
  assert.ok(!notices[1].removed);
  context.view.tickets[0].approvals.shift();
  vm.runInContext('reminderSync()',context);
  assert.equal(notices[1].removed,true);
});

test('a slow first device cannot hold the next reminder past its expiry',async()=>{
  let finish,scheduled;
  const blocked=new Promise(resolve=>{finish=resolve;});
  const {context,notices,calls}=setup({status:'unknown'});
  let now=Date.parse('2026-12-30T10:02:50Z');
  context.Date=class extends Date{static now(){return now;}};
  context.setTimeout=(fn,ms)=>{if(ms===1000)queueMicrotask(fn);else scheduled={fn,ms};return 1;};
  const items=context.view.tickets[0].approvals;
  Object.assign(items[0],{dueAt:now,expiresAt:now+60000});
  Object.assign(items[1],{revision:'new',dueAt:now+4000,expiresAt:now+9000});
  context.fetch=async(_url,options)=>{
    const action=JSON.parse(options.body);
    calls.push(action);
    const body=action.op==='list'?{reminders:items}:action.op==='start'?{status:'waiting',probeId:'probe'}:
      action.op==='claim'?(action.request_id==='first'?await blocked:{status:'pending',claimId:'lease',claimUntil:now+30000}):{ok:true};
    return {ok:true,json:async()=>body};
  };
  const checking=vm.runInContext('reminderCheck()',context);
  await new Promise(resolve=>setImmediate(resolve));
  try{
    assert.equal(scheduled?.ms,4000);
    now+=4000;
    await scheduled.fn();
    assert.equal(calls.filter(call=>call.op==='start'&&call.request_id==='first').length,1);
    assert.equal(notices.length,1);
    assert.match(notices[0].children[0].text,/second/);
  }finally{finish({status:'gone'});await checking;}
});

test('returning while a claim is in flight schedules another check immediately after release',async()=>{
  let finish,delay;
  const gate=new Promise(resolve=>{finish=resolve;});
  const {context,events}=setup(()=>gate);
  context.setTimeout=(fn,ms)=>{if(ms===1000)queueMicrotask(fn);else delay=ms;return 1;};
  const checking=vm.runInContext('reminderCheck()',context);
  await new Promise(resolve=>setImmediate(resolve));
  context.document.hidden=true;events.visibilitychange();
  context.document.hidden=false;events.visibilitychange();
  finish({status:'pending',claimId:'lease',claimUntil:Date.now()+30000});
  await checking;
  assert.equal(delay,0);
});
