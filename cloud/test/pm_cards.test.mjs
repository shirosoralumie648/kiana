import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import vm from 'node:vm';

const deskKit=readFileSync(new URL('../../crates/kiana-server/src/daemon/desk/desk-kit.js',import.meta.url),'utf8');
const cards=readFileSync(new URL('../web/pm-cards.js',import.meta.url),'utf8');

const matches=(el,selector)=>selector.split(',').some(part=>{
  const attr=/\[([a-z-]+)\]/u.exec(part);
  const tag=part.replace(/\[[^\]]+\]/u,'').trim();
  if(tag&&el.tagName!==tag.toUpperCase())return false;
  if(attr){
    const name=attr[1], value=name.startsWith('data-')
      ? el.dataset[name.slice(5).replace(/-([a-z])/gu,(_,c)=>c.toUpperCase())]
      : el.getAttribute(name);
    if(value===undefined||value===null)return false;
  }
  return true;
});

class Element {
  constructor(tag){
    this.tagName=tag.toUpperCase();
    this.children=[];
    this.parentNode=null;
    this.dataset={};
    this.attrs={};
    this.className='';
    this.textContent='';
    this.value='';
    this.selectionStart=0;
    this.selectionEnd=0;
    this.scrollTop=0;
    this.oninput=null;
    this.classList={
      toggle:(name,force)=>{
        const classes=new Set(this.className.split(/\s+/u).filter(Boolean));
        if(force===undefined?classes.has(name):!force)classes.delete(name);else classes.add(name);
        this.className=[...classes].join(' ');
        return classes.has(name);
      },
    };
  }
  get textContent(){return this._textContent;}
  set textContent(value){
    this._textContent=String(value);
    for(const child of this.children)child.parentNode=null;
    this.children=[];
  }
  setAttribute(name,value){this.attrs[name]=String(value);}
  getAttribute(name){return Object.hasOwn(this.attrs,name)?this.attrs[name]:null;}
  append(...items){
    for(const item of items){
      if(item==null)continue;
      if(typeof item==='string'){this.textContent+=item;continue;}
      item.parentNode=this;
      this.children.push(item);
    }
  }
  replaceChildren(...items){
    for(const child of this.children)child.parentNode=null;
    this.children=[];
    this.append(...items);
  }
  contains(target){
    for(let node=target;node;node=node.parentNode)if(node===this)return true;
    return false;
  }
  closest(selector){
    for(let node=this;node;node=node.parentNode)if(matches(node,selector))return node;
    return null;
  }
  querySelectorAll(selector){
    const out=[];
    const walk=node=>{
      for(const child of node.children){
        if(matches(child,selector))out.push(child);
        walk(child);
      }
    };
    walk(this);
    return out;
  }
  querySelector(selector){return this.querySelectorAll(selector)[0]??null;}
  focus(){this.ownerDocument.activeElement=this;}
  setSelectionRange(start,end){this.selectionStart=start;this.selectionEnd=end;}
}

function sandbox(view){
  const body=new Element('body');
  const briefs=new Element('div'), count=new Element('span'), rail=new Element('div'), railTitle=new Element('h2'), main=new Element('main');
  body.append(main,rail,briefs);rail.append(railTitle);
  const document={
    activeElement:null,
    documentElement:{lang:'zh-CN'},
    createElement(tag){const el=new Element(tag);el.ownerDocument=document;return el;},
    querySelector(selector){
      if(selector==='#briefs')return briefs;
      if(selector==='#count')return count;
      if(selector==='.rail-head h2')return railTitle;
      if(selector==='main')return main;
      return body.querySelector(selector);
    },
    querySelectorAll(selector){
      return selector==='[data-tab]'?[]:body.querySelectorAll(selector);
    },
  };
  const calls={review:[],warn:[]};
  const context=vm.createContext({
    document,
    mobile:{matches:false},
    setInterval:()=>1,
    mobileTab:'chat',
    tab:'needs',
    view,
    pmText:(zh,en)=>zh,
    pmTicketLink:id=>{const link=document.createElement('a');link.href='/ticket?'+id;return link;},
    review:(...args)=>calls.review.push(args),
    warn:text=>calls.warn.push(text),
  });
  vm.runInContext(deskKit,context);
  vm.runInContext(cards,context);
  return {context,briefs,calls};
}

const ticket=overrides=>({
  taskId:'pm-r-0',project:'gallery',state:'queued',attention:'needs_criteria',
  objective:'写入文件',access:'write',network:false,updatedAt:Date.UTC(2026,0,1),
  approvals:[],acceptanceCriteria:[],criteriaAuto:[],choices:[{device:'dev-1',name:'本机',project:'gallery'}],
  ...overrides,
});
const snapshot=overrides=>{
  const task=ticket(overrides);
  return {
    revision:1,
    conversation:[],
    devices:[{id:'dev-1',name:'本机',online:true,ceiling:{projects:['gallery']}}],
    tickets:[task],
  };
};

test('live card refresh, tab switch and breakpoint preserve typed acceptance criteria',()=>{
  const {context,briefs,calls}=sandbox(snapshot());
  const render=()=>vm.runInContext('renderCards()',context);
  render();
  let area=briefs.querySelectorAll('textarea')[0];
  assert.ok(area,'needs_criteria card renders a criteria textarea');
  assert.equal(area.value,'');
  const typed='file:README.md exists\nfile:README.md non-empty';
  area.value=typed;
  area.selectionStart=area.selectionEnd=typed.length;
  area.focus();
  area.oninput?.();
  // A live update (another ticket or device change) calls renderCards().
  context.view={...snapshot(),revision:2,devices:[...snapshot().devices,{id:'dev-2',name:'另一台',online:true,ceiling:{projects:['gallery']}}]};
  render();
  area=briefs.querySelectorAll('textarea')[0];
  assert.equal(area.value,typed);
  assert.equal(context.document.activeElement,area);
  assert.equal(area.selectionStart,typed.length);
  assert.equal(area.selectionEnd,typed.length);
  // showTab() clears the list before renderCards().
  briefs.replaceChildren();
  render();
  assert.equal(briefs.querySelectorAll('textarea')[0].value,typed);
  // Crossing the mobile breakpoint re-renders the same cards.
  context.mobile={matches:true};
  render();
  assert.equal(briefs.querySelectorAll('textarea')[0].value,typed);
  // The dispatch button reads the preserved value rather than an empty textarea.
  const dispatch=briefs.querySelectorAll('button').find(el=>el.textContent.startsWith('补条件后派给'));
  assert.ok(dispatch);
  dispatch.onclick();
  assert.deepEqual(calls.warn,[]);
  assert.equal(calls.review.length,1);
  const [,action]=calls.review[0];
  assert.equal(action.type,'choose');
  assert.equal(action.taskId,'pm-r-0');
  assert.equal(action.device,'dev-1');
  assert.equal(action.project,'gallery');
  assert.equal(action.confirmed,true);
  assert.deepEqual([...action.acceptanceCriteria],['file:README.md exists','file:README.md non-empty']);
});

test('device rejection is visible on a collapsed row and clears after reselection',()=>{
  const deviceTicket=ticket({taskId:'rejected',attention:null,choices:[]});
  const criteriaTicket=ticket({taskId:'criteria',attention:'needs_criteria'});
  const ordinaryTicket=ticket({taskId:'ordinary',attention:null,choices:[]});
  const {context,briefs}=sandbox({...snapshot(),tickets:[deviceTicket,criteriaTicket,ordinaryTicket]});
  context.tab='active';
  const render=()=>vm.runInContext('renderCards()',context);
  const row=id=>briefs.querySelectorAll('details[data-task]').find(el=>el.dataset.task===id);
  const label=id=>row(id).children[0].children[0].children[1].textContent;
  render();
  assert.equal(row('rejected').open,false,'an ordinary queue row starts collapsed');
  const area=briefs.querySelectorAll('textarea')[0];
  area.value='file:README.md exists';area.oninput?.();
  context.view={...context.view,revision:2,tickets:[
    {...deviceTicket,attention:'device_unavailable'},criteriaTicket,ordinaryTicket,
  ]};
  render();
  assert.equal(label('rejected'),'需要换设备');
  assert.equal(label('ordinary'),'待接单');
  assert.equal(row('rejected').open,false,'a live update preserves the user’s collapsed choice');
  assert.equal(briefs.querySelectorAll('textarea')[0].value,'file:README.md exists');
  row('rejected').children[0].focus();
  context.view={...context.view,revision:3};
  render();
  assert.equal(context.document.activeElement,row('rejected').children[0],'repeated refresh keeps focus on the same ticket');
  context.view={...context.view,revision:4,tickets:[deviceTicket,criteriaTicket,ordinaryTicket]};
  render();
  assert.equal(label('rejected'),'待接单','reselection removes the old warning');

  context.view={...context.view,revision:5,tickets:[
    {...deviceTicket,approvals:[approvalCard({requestId:'approval',expiresAt:Date.now()+60000})],attention:'device_unavailable'},criteriaTicket,
  ]};
  render();
  assert.equal(label('rejected'),'待审批','approval status keeps precedence');
  const pendingApproval=approvalCard({requestId:'pending',expiresAt:Date.now()+60000});
  context.view={...context.view,revision:6,tickets:[
    {...deviceTicket,approvals:[pendingApproval],pendingApprovals:[{requestId:'pending'}],attention:'device_unavailable'},
  ]};
  render();
  assert.equal(label('rejected'),'审批状态未知','unconfirmed approval keeps precedence over device warning');
  context.view={...context.view,revision:7,tickets:[
    {...deviceTicket,approvals:[approvalCard({requestId:'expired',expiresAt:Date.now()-1})],attention:'device_unavailable'},
  ]};
  render();
  assert.equal(label('rejected'),'需要换设备','expired approval does not hide device warning');
  context.tab='history';
  context.view={...context.view,revision:8,tickets:[
    {...deviceTicket,state:'accepted',attention:'device_unavailable'},
    {...deviceTicket,taskId:'cancelled',state:'cancelled',attention:'device_unavailable'},
  ]};
  briefs.replaceChildren();
  render();
  assert.equal(label('rejected'),'已验收','stale attention does not hide a completed state');
  assert.equal(label('cancelled'),'已取消','stale attention does not hide a cancelled state');

  context.tab='active';
  context.pmText=(_zh,en)=>en;
  context.view={...context.view,revision:9,tickets:[
    {...deviceTicket,attention:'device_unavailable'},criteriaTicket,ordinaryTicket,
  ]};
  briefs.replaceChildren();
  render();
  assert.equal(label('rejected'),'Choose another device');
  assert.equal(row('rejected').open,true,'a freshly shown attention row opens to its recovery choices');
});

test('criteria drafts are discarded when dispatch no longer needs them or the session ends',()=>{
  const {context,briefs}=sandbox(snapshot());
  const render=()=>vm.runInContext('renderCards()',context);
  render();
  let area=briefs.querySelectorAll('textarea')[0];
  area.value='file:README.md exists';
  area.oninput?.();
  // Another client supplies criteria and the ticket leaves needs_criteria.
  context.view=snapshot({attention:'confirm_dispatch'});
  render();
  assert.equal(briefs.querySelectorAll('textarea').length,0);
  // If it returns to needs_criteria, stale input must not resurface.
  context.view=snapshot();
  render();
  assert.equal(briefs.querySelectorAll('textarea')[0].value,'');
  // Logout calls clearCriteriaDrafts(); its draft must not leak to the next account.
  area=briefs.querySelectorAll('textarea')[0];
  area.value='敏感验收条件';
  area.oninput?.();
  vm.runInContext('clearCriteriaDrafts()',context);
  render();
  assert.equal(briefs.querySelectorAll('textarea')[0].value,'');
});

const approvalCard=overrides=>({
  requestId:'req-1',instanceId:'instance-1',ticketId:'pm-r-0',project:'gallery',workId:7,runId:'run-1',
  tool:'write_file',summary:JSON.stringify({file_path:'notes.txt',content:'new line'}),
  reason:'写入 notes.txt',expiresAt:Date.UTC(2026,0,1,12,0),allowOnce:true,allowTicket:true,
  ...overrides,
});
const approvalTask=overrides=>({...ticket(),attention:null,state:'running',approvals:[approvalCard()],...overrides});
const approvalView=(...tasks)=>({
  revision:1,conversation:[],
  devices:[{id:'dev-1',name:'本机',online:true,ceiling:{projects:['gallery']}}],
  tickets:tasks,
});
const call=(context,fn,...args)=>vm.runInContext(`${fn}(...${JSON.stringify(args)})`,context);
const callJson=(context,fn,...args)=>JSON.parse(vm.runInContext(`JSON.stringify(${fn}(...${JSON.stringify(args)}))`,context));
const textOf=node=>[node.textContent,...node.children.map(textOf)].join(' ').trim();

test('deny decisions carry the typed reason; allow decisions never do',()=>{
  const {context}=sandbox(snapshot());
  const deny=callJson(context,'decideAction',{taskId:'t1'},{requestId:'r1',instanceId:'instance-1'},'deny','不需要这个权限');
  assert.deepEqual(deny,{type:'decide',taskId:'t1',requestId:'r1',instanceId:'instance-1',decision:'deny',confirmed:true,reason:'不需要这个权限'});
  for(const decision of ['once','ticket']){
    const action=callJson(context,'decideAction',{taskId:'t1'},{requestId:'r1',instanceId:'instance-1'},decision);
    assert.equal(action.decision,decision);
    assert.equal(action.confirmed,true);
    assert.equal(Object.hasOwn(action,'reason'),false,'allow decisions must not carry a reason');
  }
  const empty=callJson(context,'decideAction',{taskId:'t1'},{requestId:'r1',instanceId:'instance-1'},'deny','');
  assert.equal(empty.reason,'');
});

test('deny reason validation matches the server byte and control-character limits',()=>{
  const {context}=sandbox(snapshot());
  assert.equal(call(context,'reasonOk','不需要这个权限'),true);
  assert.equal(call(context,'reasonOk',''),false);
  assert.equal(call(context,'reasonOk','   '),false);
  assert.equal(call(context,'reasonOk','\ufeff'),false);
  assert.equal(call(context,'reasonOk','a'.repeat(512)),true);
  assert.equal(call(context,'reasonOk','a'.repeat(513)),false);
  assert.equal(call(context,'reasonOk','中'.repeat(170)),true);
  assert.equal(call(context,'reasonOk','中'.repeat(171)),false);
  assert.equal(call(context,'reasonOk','第一行\n第二行'),false);
  assert.equal(call(context,'reasonOk','带\u202e方向'),false);
  assert.equal(call(context,'reasonOk','token=example'),false);
  assert.equal(call(context,'reasonOk','task-name'),true);
  assert.equal(call(context,'reasonOk','请检查 sk-test'),true);
  assert.equal(call(context,'reasonOk','请检查 sk-123456789012'),false);
  assert.equal(call(context,'reasonOk','sk-\ufeff12345678901'),false);
  assert.equal(call(context,'byteLength','中'),3);
});

test('approval queue is ordered by expiry and stale cards leave the queue',()=>{
  const early=approvalCard({requestId:'req-b',expiresAt:Date.UTC(2026,0,1,10,0)});
  const late=approvalCard({requestId:'req-a',expiresAt:Date.UTC(2026,0,1,11,0)});
  const view=approvalView(
    approvalTask({taskId:'t1',approvals:[late]}),
    approvalTask({taskId:'t2',approvals:[early]}),
  );
  const {context}=sandbox(view);
  const queue=JSON.parse(vm.runInContext(
    'JSON.stringify(approvalQueue(view).map(i=>({task:i.task.taskId,request:i.card.requestId})))',context));
  assert.deepEqual(queue,[{task:'t2',request:'req-b'},{task:'t1',request:'req-a'}]);
  const now=Date.UTC(2026,0,1,9,30);
  assert.equal(call(context,'approvalState',early,view,now),'active');
  assert.equal(call(context,'approvalState',{...early,instanceId:undefined},view,now),'gone');
  assert.equal(call(context,'approvalState',{...early,instanceId:'old'},view,now),'gone');
  assert.equal(call(context,'approvalState',early,view,Date.UTC(2026,0,1,10,0)),'expired');
  assert.equal(call(context,'approvalState',approvalCard({requestId:'req-gone'}),view,now),'gone');
  const active=JSON.parse(vm.runInContext(`JSON.stringify(activeApproval(view,${now})?.card.requestId)`,context));
  assert.equal(active,'req-b');
  const after=JSON.parse(vm.runInContext(
    `JSON.stringify(activeApproval(view,${Date.UTC(2026,0,1,10,30)})?.card.requestId)`,context));
  assert.equal(after,'req-a');
});

test('unconfirmed decisions stay visible and do not block a different card',()=>{
  const first=approvalCard({requestId:'req-a'});
  const second=approvalCard({requestId:'req-b'});
  const view=approvalView(approvalTask({taskId:'t1',approvals:[first,second],
    pendingApprovals:[{requestId:'req-a',decisionId:'d1',decision:'deny',submittedAt:1}]}));
  const {context,briefs}=sandbox(view);
  const now=Date.UTC(2026,0,1,10,0);
  assert.equal(call(context,'approvalState',first,view,now),'pending');
  assert.equal(call(context,'approvalState',second,view,now),'active');
  assert.equal(callJson(context,'activeApproval',view,now).card.requestId,'req-b');
  view.tickets[0].pendingApprovals=[];
  view.tickets[0].uncertainApprovals=['req-a'];
  assert.equal(call(context,'approvalState',first,view,now),'pending');
  assert.equal(call(context,'approvalState',second,view,now),'active');
  vm.runInContext('renderCards()',context);
  assert.match(textOf(briefs),/状态未知/u);
});

test('refresh preserves only the same ticket, approval request and decision action',()=>{
  const now=Date.now();
  const task=(taskId,card)=>approvalTask({taskId,approvals:[card]});
  const a=approvalCard({requestId:'req-a',ticketId:'ticket-a',expiresAt:now+120000});
  const b=approvalCard({requestId:'req-b',ticketId:'ticket-b',expiresAt:now+30000});
  const c=approvalCard({requestId:'req-c',ticketId:'ticket-c',expiresAt:now+60000});
  const {context,briefs,calls}=sandbox(approvalView(task('ticket-a',a),task('ticket-b',b),task('ticket-c',c)));
  context.tab='active';
  const render=()=>vm.runInContext('renderCards()',context);
  render();
  const allow=briefs.querySelectorAll('button').find(button=>button.textContent==='允许一次');
  assert.ok(allow);
  allow.focus();
  context.view=approvalView(task('ticket-c',c),task('ticket-b',b));
  render();
  const restored=briefs.querySelectorAll('button').find(button=>button.textContent==='允许一次');
  assert.equal(context.document.activeElement,restored,'same request and action retain focus after another ticket disappears');
  restored.onclick();
  assert.equal(calls.review[0][0].taskId,'ticket-b');
  assert.equal(calls.review[0][1].requestId,'req-b');
  assert.equal(calls.review[0][1].decision,'once');

  // The request is still present, but the focused action is no longer offered.
  const changed=approvalCard({requestId:'req-b',ticketId:'ticket-b',expiresAt:now+60000,allowOnce:false});
  context.view=approvalView(task('ticket-b',changed),task('ticket-c',c));
  render();
  assert.equal(context.document.activeElement.dataset.focusKey,JSON.stringify(['ticket-b','','ticket-title']),
    'changed options return focus to that ticket title');
  assert.equal(calls.review.length,1,'focus recovery does not submit another ticket decision');

  // A vanished request must not transfer focus to the next request's same label.
  context.view=approvalView(approvalTask({taskId:'ticket-b',approvals:[]}),task('ticket-c',c));
  render();
  assert.equal(context.document.activeElement.dataset.focusKey,JSON.stringify(['ticket-b','','ticket-title']),
    'a missing request returns focus to its ticket title, not the next request');
  assert.equal(calls.review.length,1);
});

test('hidden ticket focus falls back to its title while the current tab excludes it',()=>{
  const now=Date.now();
  const b=approvalCard({requestId:'req-b',ticketId:'ticket-b',expiresAt:now+30000});
  const c=approvalCard({requestId:'req-c',ticketId:'ticket-c',expiresAt:now+60000});
  const task=(taskId,card)=>approvalTask({taskId,state:'running',approvals:[card]});
  const {context,briefs,calls}=sandbox(approvalView(task('ticket-b',b),task('ticket-c',c)));
  context.tab='active';
  const render=()=>vm.runInContext('renderCards()',context);
  render();
  briefs.querySelectorAll('button').find(button=>button.textContent==='允许一次').focus();

  // The user switches tabs while B stays live, so history no longer renders B's ticket row.
  context.tab='history';
  const changed=approvalCard({requestId:'req-b',ticketId:'ticket-b',expiresAt:now+30000,allowOnce:false});
  context.view=approvalView(task('ticket-b',changed),task('ticket-c',c));
  render();
  let fallback=briefs.querySelectorAll('[data-focus-key]')
    .find(el=>el.dataset.focusKey===JSON.stringify(['ticket-b','','ticket-title']));
  assert.ok(fallback);
  assert.equal(fallback.tagName,'P');
  assert.equal(fallback.tabIndex,-1);
  assert.match(fallback.getAttribute('aria-label'),/ticket-b/u);
  assert.equal(context.document.activeElement,fallback,'an unavailable action focuses the hidden ticket title anchor');

  // Removing B leaves C's identically named controls in the approval queue.
  context.view=approvalView(approvalTask({taskId:'ticket-b',state:'running',approvals:[]}),task('ticket-c',c));
  render();
  fallback=briefs.querySelectorAll('[data-focus-key]')
    .find(el=>el.dataset.focusKey===JSON.stringify(['ticket-b','','ticket-title']));
  assert.equal(context.document.activeElement,fallback,'a disappeared request never transfers focus to C');
  assert.equal(calls.review.length,0,'focus fallback submits no decision');
});

test('a replacement approval instance does not inherit the old instance focus',()=>{
  const now=Date.now();
  const original=approvalCard({requestId:'same-request',ticketId:'ticket-a',instanceId:'instance-old',expiresAt:now+60000});
  const replacement=approvalCard({requestId:'same-request',ticketId:'ticket-a',instanceId:'instance-new',expiresAt:now+60000});
  const task=(card)=>approvalTask({taskId:'ticket-a',state:'running',approvals:[card]});
  const {context,briefs}=sandbox(approvalView(task(original)));
  context.tab='active';
  const render=()=>vm.runInContext('renderCards()',context);
  render();
  const allow=briefs.querySelectorAll('button').find(button=>button.textContent==='允许一次');
  allow.focus();
  assert.ok(allow.dataset.focusKey.includes('instance-old'));
  context.view=approvalView(task(replacement));
  render();
  const title=briefs.querySelectorAll('[data-focus-key]')
    .find(el=>el.dataset.focusKey===JSON.stringify(['ticket-a','','ticket-title']));
  assert.equal(context.document.activeElement,title,'a new approval instance returns focus to the original ticket title');
  assert.notEqual(context.document.activeElement,
    briefs.querySelectorAll('button').find(button=>button.textContent==='允许一次'));
});

test('risk levels follow the requested permission and hidden parameters',()=>{
  const {context}=sandbox(snapshot());
  const risk=(task,card)=>callJson(context,'approvalRisk',card,task);
  assert.equal(risk({access:'read',network:false},{allowOnce:true,allowTicket:true}).level,'low');
  assert.equal(risk({access:'write',network:false},{allowOnce:true,allowTicket:true}).level,'medium');
  assert.equal(risk({access:'execute',network:false},{allowOnce:true,allowTicket:true}).level,'high');
  assert.equal(risk({access:'read',network:true},{allowOnce:true,allowTicket:true}).level,'high');
  assert.equal(risk({access:'write',network:false},{allowOnce:false,allowTicket:true}).level,'high');
  assert.equal(risk({access:'write',network:false},{allowOnce:true,allowTicket:false}).level,'high');
  assert.equal(call(context,'highRisk',{allowOnce:true,allowTicket:true},{access:'write',network:false}),false);
  assert.equal(call(context,'highRisk',{allowOnce:true,allowTicket:true},{access:'execute',network:false}),true);
  assert.ok(risk({access:'read',network:false},{allowOnce:true,allowTicket:true}).reasons.length>0);
});

test('write cards show a diff summary that can expand to the full content',()=>{
  const {context}=sandbox(snapshot());
  const diff=callJson(context,'diffSummary',approvalCard({
    summary:JSON.stringify({file_path:'notes.txt',old_string:'one\ntwo',new_string:'one\nTWO\nthree'})}));
  assert.equal(diff.available,true);
  assert.equal(diff.path,'notes.txt');
  assert.equal(diff.added,3);
  assert.equal(diff.removed,2);
  assert.deepEqual(diff.preview,['-one','-two','+one','+TWO','+three']);
  assert.ok(diff.full.includes('-one'));
  assert.ok(diff.full.includes('+three'));
  const added=callJson(context,'diffSummary',approvalCard({
    summary:JSON.stringify({file_path:'new.txt',content:'a\nb'})}));
  assert.equal(added.added,2);
  assert.equal(added.removed,0);
  const hidden=callJson(context,'diffSummary',approvalCard({
    allowOnce:false,summary:'参数已隐藏或过长（3000 字节），请拒绝后重新派工。'}));
  assert.equal(hidden.available,false);
  assert.ok(hidden.note.length>0);
  assert.equal(callJson(context,'diffSummary',approvalCard({
    summary:JSON.stringify({file_path:'a.txt'})})).available,false);
});

test('retrying the same decision reuses its request id; a changed decision gets a new one',()=>{
  const {context}=sandbox(snapshot());
  const out=JSON.parse(vm.runInContext(`
    (() => {
      const a=decideAction({taskId:'t1'},{requestId:'r1',instanceId:'instance-1'},'once');
      const c=decideAction({taskId:'t1'},{requestId:'r1',instanceId:'instance-1'},'deny','x');
      let made=0; const make=()=>{made++;return 'id-'+made;};
      const prev={key:actionKey(a),id:'id-prev'};
      return JSON.stringify({same:nextRequestId(prev,a,make),changed:nextRequestId(prev,c,make),made});
    })()`,context));
  assert.equal(out.same,'id-prev');
  assert.equal(out.changed,'id-1');
  assert.equal(out.made,1);
});

test('passkey is the confirmation gate and degrades clearly when unavailable',async()=>{
  const {context}=sandbox(snapshot());
  assert.equal(await vm.runInContext('passkeyAvailable()',context),false);
  const result=JSON.parse(await vm.runInContext('verifyApproval("alice").then(r=>JSON.stringify(r))',context));
  assert.deepEqual(result,{ok:false,reason:'unavailable'});
  assert.equal(call(context,'needsBiometric',{access:'write',network:false},{allowOnce:true}),true);
  assert.equal(call(context,'needsBiometric',{access:'execute',network:false},{allowOnce:true}),true);
  assert.equal(call(context,'needsBiometric',{access:'read',network:true},{allowOnce:true}),true);
  assert.equal(call(context,'needsBiometric',{access:'read',network:false},{allowOnce:true}),false);
  assert.equal(call(context,'needsBiometric',{access:'write',network:false},{allowOnce:false}),false);
});

test('the confirmation grace window is stored per account and can be cleared',()=>{
  const store=new Map();
  const {context}=sandbox(snapshot());
  context.localStorage={getItem:k=>store.get(k)??null,setItem:(k,v)=>store.set(k,String(v)),removeItem:k=>store.delete(k)};
  assert.equal(call(context,'graceMinutes'),0);
  assert.equal(call(context,'setGraceMinutes',5),5);
  assert.equal(call(context,'graceMinutes'),5);
  assert.equal(call(context,'withinGrace','alice'),false);
  vm.runInContext('markVerified("alice")',context);
  assert.equal(call(context,'withinGrace','alice'),true);
  assert.equal(call(context,'withinGrace','bob'),false);
  vm.runInContext('clearGrace("alice")',context);
  assert.equal(call(context,'withinGrace','alice'),false);
  assert.equal(call(context,'setGraceMinutes',999),0);
});

test('approval brief puts what, why, impact, risk and time first; request id stays in technical details',()=>{
  const {context}=sandbox(approvalView(approvalTask()));
  const brief=vm.runInContext('approvalBrief(view.tickets[0], view.tickets[0].approvals[0])',context);
  const texts=brief.map(textOf);
  assert.ok(texts.indexOf('要做什么')<texts.indexOf('为什么'));
  assert.ok(texts.indexOf('为什么')<texts.indexOf('影响'));
  assert.ok(texts.indexOf('影响')<texts.indexOf('风险程度'));
  assert.ok(texts[texts.length-1].includes('剩余时间'));
  assert.ok(!texts.some(text=>text.includes('req-1')),'request id must not be in the brief');
  const tech=vm.runInContext('approvalTech(view.tickets[0], view.tickets[0].approvals[0])',context);
  assert.ok(textOf(tech).includes('req-1'));
  assert.ok(textOf(tech).includes('技术细节'));
  const hidden=callJson(context,'approvalSummary',{summary:'参数已隐藏或过长（3000 字节），请拒绝后重新派工。',allowOnce:false});
  assert.equal(hidden.hidden,true);
  const shown=callJson(context,'approvalSummary',{summary:'{"file_path":"a.txt"}',allowOnce:true});
  assert.equal(shown.hidden,false);
  assert.equal(shown.parsed.file_path,'a.txt');
});

test('needs tab shows one approval at a time and moves on after it is handled',()=>{
  const base=Date.now();
  const first=approvalCard({requestId:'req-1',expiresAt:base+60000});
  const second=approvalCard({requestId:'req-2',expiresAt:base+120000});
  const view=approvalView(
    approvalTask({taskId:'pm-r-1',approvals:[first]}),
    approvalTask({taskId:'pm-r-2',approvals:[second]}),
  );
  const {context,briefs,calls}=sandbox(view);
  vm.runInContext('renderCards()',context);
  let block=briefs.children.find(el=>el.id==='approval-queue');
  assert.ok(block,'queue block is shown');
  assert.match(block.children[0].textContent,/待审批 1\/2/u);
  assert.equal(block.querySelectorAll('[data-approval]')[0].dataset.approval,'req-1');
  const buttons=block.querySelectorAll('button').map(b=>b.textContent);
  assert.ok(buttons.includes('允许一次'));
  assert.ok(buttons.includes('本次派工允许'));
  assert.ok(buttons.includes('拒绝并说明'));
  block.querySelectorAll('button').find(b=>b.textContent==='允许一次').onclick();
  assert.equal(calls.review.length,1);
  const [,action,,,opts]=calls.review[0];
  assert.equal(action.decision,'once');
  assert.equal(action.requestId,'req-1');
  assert.equal(opts.approvalCard.requestId,'req-1');
  assert.equal(opts.highRisk,false);
  block.querySelectorAll('button').find(b=>b.textContent==='拒绝并说明').onclick();
  const denyAction=calls.review[1][1];
  assert.equal(denyAction.decision,'deny');
  assert.equal(denyAction.reason,'');
  assert.equal(calls.review[1][4].deny,true);
  // Once the first approval is answered the next one becomes the current card.
  view.tickets[0].approvals=[];
  view.revision=2;
  vm.runInContext('renderCards()',context);
  block=briefs.children.find(el=>el.id==='approval-queue');
  assert.match(block.children[0].textContent,/待审批 1\/1/u);
  assert.equal(block.querySelectorAll('[data-approval]')[0].dataset.approval,'req-2');
  // With no approvals left there is no queue block.
  view.tickets[1].approvals=[];
  view.revision=3;
  vm.runInContext('renderCards()',context);
  assert.equal(briefs.children.some(el=>el.id==='approval-queue'),false);
});

test('countdown tick preserves approval actions and disables only expired cards',()=>{
  const now=Date.now();
  const first=approvalCard({requestId:'req-1',expiresAt:now+60000});
  const second=approvalCard({requestId:'req-2',expiresAt:now+120000});
  const view=approvalView(approvalTask({approvals:[first]}));
  const {context,briefs}=sandbox(view);
  let tick;
  context.setInterval=(callback,delay)=>{assert.equal(delay,1000);tick=callback;return 1;};
  vm.runInContext('renderCards()',context);
  const firstCard=briefs.querySelector('[data-approval]');
  context.secondTask=approvalTask({approvals:[second]});
  const secondCard=vm.runInContext('approval(secondTask,secondTask.approvals[0])',context);
  briefs.append(secondCard);
  assert.ok(tick,'render starts the countdown timer');
  tick();
  for(const card of [firstCard,secondCard]){
    assert.ok(card.querySelectorAll('button').some(button=>button.textContent==='允许一次'));
    assert.ok(card.querySelectorAll('button').every(button=>!button.disabled));
  }
  firstCard.querySelector('[data-countdown]').dataset.expires=String(now-1);
  tick();
  assert.ok(firstCard.querySelectorAll('button').every(button=>button.disabled));
  assert.ok(secondCard.querySelectorAll('button').every(button=>!button.disabled));
  assert.equal(firstCard.querySelector('[data-countdown]').textContent,'已过期');
});

test('high-risk approvals open the review as high risk',()=>{
  const view=approvalView(approvalTask({
    taskId:'pm-r-9',access:'execute',network:true,approvals:[approvalCard({requestId:'req-9',expiresAt:Date.now()+60000})]}));
  const {context,briefs,calls}=sandbox(view);
  vm.runInContext('renderCards()',context);
  const block=briefs.children.find(el=>el.id==='approval-queue');
  block.querySelectorAll('button').find(b=>b.textContent==='允许一次').onclick();
  assert.equal(calls.review[0][4].highRisk,true);
});

test('ambiguous time requires an explicit choice and confirmation before sending',()=>{
  const {context,briefs,calls}=sandbox(snapshot({attention:'choose_time',access:'read'}));
  vm.runInContext('renderCards()',context);
  const select=briefs.querySelector('select');assert.ok(select);
  const action=briefs.querySelectorAll('button').find(b=>b.textContent==='核对时间要求');assert.ok(action);
  assert.equal(briefs.querySelectorAll('button').some(b=>b.textContent.startsWith('派给 ')),false);
  action.onclick();assert.match(calls.warn.at(-1),/选择/);assert.equal(calls.review.length,0);
  select.value='none';select.onchange();action.onclick();
  const request=calls.review.at(-1)[1];assert.equal(request.type,'set_time');assert.equal(request.time,null);assert.equal(request.confirmed,true);
});
test('future start hides device dispatch and explains manual follow-up',()=>{
  const {context,briefs}=sandbox(snapshot({attention:'confirm_dispatch',access:'read',time:{earliestStart:Date.now()+60000,deadline:null,timezone:'UTC'}}));
  vm.runInContext('renderCards()',context);
  assert.equal(briefs.querySelectorAll('button').some(b=>b.textContent.startsWith('派给 ')),false);
  const all=[];const visit=e=>{all.push(e.textContent);for(const child of e.children)visit(child);};visit(briefs);
  assert.ok(all.some(t=>t.includes('自动派发暂不可用')));
});

test('clarifying a deadline sends only the chosen structured value for review',()=>{
  const {context,briefs,calls}=sandbox(snapshot({attention:'choose_time',access:'read'}));
  const js=readFileSync(new URL('../web/pm.js',import.meta.url),'utf8');
  vm.runInContext(js.slice(js.indexOf('function parseTimeValues('),js.indexOf("for(const id of ['pm-earliest'")),context);
  vm.runInContext('renderCards()',context);
  const select=briefs.querySelector('select');select.value='deadline';select.onchange();
  const end=briefs.querySelectorAll('input').find(el=>el.getAttribute('aria-label')==='最迟要交给我');end.value='2099-01-02T08:00';
  briefs.querySelectorAll('button').find(b=>b.textContent==='核对时间要求').onclick();
  const action=calls.review.at(-1)[1];assert.equal(action.time.earliestStart,null);assert.equal(action.time.deadline,new Date('2099-01-02T08:00').getTime());assert.ok(action.time.timezone);assert.equal(action.confirmed,true);
});

test('time drafts and focus stay with their ticket across refreshes and tabs',()=>{
  const first=ticket({taskId:'time-first',attention:'choose_time'});
  const second=ticket({taskId:'time-second',attention:'choose_time'});
  const {context,briefs}=sandbox({...snapshot(),tickets:[first,second]});
  context.tab='needs';
  const render=()=>vm.runInContext('renderCards()',context);
  const row=id=>briefs.querySelectorAll('details[data-task]').find(el=>el.dataset.task===id);
  const select=id=>row(id).querySelector('select');
  const input=(id,label)=>row(id).querySelectorAll('input').find(el=>el.getAttribute('aria-label')===label);
  const setDraft=(id,meaning,startValue,endValue)=>{
    const choice=select(id);choice.value=meaning;choice.onchange();
    const start=input(id,'最早能动手'),end=input(id,'最迟要交给我');
    if(startValue){start.value=startValue;start.oninput();}
    if(endValue){end.value=endValue;end.oninput();}
    return {start,end};
  };
  render();
  let firstFields=setDraft('time-first','both','2099-01-01T08:00','2099-01-01T09:00');
  firstFields.start.focus();
  context.view={...context.view,revision:2};
  render();
  firstFields={start:input('time-first','最早能动手'),end:input('time-first','最迟要交给我')};
  assert.equal(select('time-first').value,'both');
  assert.equal(firstFields.start.value,'2099-01-01T08:00');
  assert.equal(firstFields.end.value,'2099-01-01T09:00');
  assert.equal(context.document.activeElement,firstFields.start,'refresh keeps focus on the same time control');

  let secondFields=setDraft('time-second','deadline','','2099-02-02T10:00');
  secondFields.end.focus();
  context.view={...context.view,revision:3};
  render();
  secondFields={start:input('time-second','最早能动手'),end:input('time-second','最迟要交给我')};
  assert.equal(select('time-second').value,'deadline');
  assert.equal(secondFields.end.value,'2099-02-02T10:00');
  assert.equal(context.document.activeElement,secondFields.end,'focus stays on the second ticket’s deadline');
  assert.equal(firstFields.start.value,'2099-01-01T08:00','editing a second ticket does not replace the first draft');

  context.tab='history';render();
  assert.equal(context.document.activeElement.dataset.focusKey,JSON.stringify(['time-second','','ticket-title']),
    'hiding the queued ticket focuses its own title fallback');
  context.tab='needs';render();
  assert.equal(input('time-second','最迟要交给我').value,'2099-02-02T10:00','returning to the tab restores that ticket’s draft');
  assert.equal(input('time-first','最早能动手').value,'2099-01-01T08:00');

  context.view={...context.view,revision:4,tickets:[first,{...second,attention:'confirm_dispatch'}]};
  render();
  context.view={...context.view,revision:5,tickets:[first,second]};
  render();
  assert.equal(select('time-second').value,'','a draft is discarded when its time editor closes');
  assert.equal(select('time-first').value,'both','the other ticket draft remains');
  vm.runInContext('clearCriteriaDrafts()',context);
  context.view={...context.view,revision:6};render();
  assert.equal(select('time-first').value,'','session cleanup clears time drafts too');
});

test('time drafts are bound to their original device time zone',()=>{
  let currentZone='America/New_York';
  const {context,briefs,calls}=sandbox(snapshot({attention:'choose_time'}));
  context.Intl={DateTimeFormat:()=>({resolvedOptions:()=>({timeZone:currentZone})})};
  vm.runInContext('renderCards()',context);
  const select=briefs.querySelector('select');select.value='start';select.onchange();
  const start=briefs.querySelectorAll('input')[0];start.value='2099-01-01T08:00';start.oninput();
  currentZone='America/Los_Angeles';
  briefs.querySelectorAll('button').find(button=>button.textContent==='核对时间要求').onclick();
  assert.match(calls.warn.at(-1),/时区已改变/u);
  assert.equal(calls.review.length,0,'a time entered in the old zone is not submitted under the new zone');
  context.view={...context.view,revision:2};
  vm.runInContext('renderCards()',context);
  assert.equal(briefs.querySelector('select').value,'','refresh clears the old time meaning');
  assert.equal(briefs.querySelectorAll('input')[0].value,'','refresh clears the old local time');
  assert.ok(textOf(briefs).includes('旧时间输入已清空'),'the user is told why the draft disappeared');
});

test('an unknown time zone draft is cleared when the device zone becomes known',()=>{
  let currentZone='';
  const {context,briefs}=sandbox(snapshot({attention:'choose_time'}));
  context.Intl={DateTimeFormat:()=>({resolvedOptions:()=>({timeZone:currentZone})})};
  vm.runInContext('renderCards()',context);
  const select=briefs.querySelector('select');select.value='start';select.onchange();
  const start=briefs.querySelectorAll('input')[0];start.value='2099-01-01T08:00';start.oninput();
  currentZone='Europe/Paris';
  context.view={...context.view,revision:2};
  vm.runInContext('renderCards()',context);
  assert.equal(briefs.querySelector('select').value,'');
  assert.equal(briefs.querySelectorAll('input')[0].value,'');
  assert.ok(textOf(briefs).includes('旧时间输入已清空'));
});

test('unverifiable time zone blocks dispatch and permits correcting time',()=>{
  const {context,briefs}=sandbox(snapshot({attention:'confirm_dispatch',access:'read',time:{earliestStart:Date.now()-1000,deadline:null,timezone:'Not/A_Real_Zone'}}));
  vm.runInContext('renderCards()',context);
  assert.equal(briefs.querySelectorAll('button').some(b=>b.textContent.startsWith('派给 ')),false);
  assert.ok(briefs.querySelectorAll('button').some(b=>b.textContent==='核对时间要求'));
  const all=[];const visit=e=>{all.push(e.textContent);for(const child of e.children)visit(child);};visit(briefs);
  assert.ok(all.some(t=>t.includes('无法在此浏览器核对')));assert.equal(all.some(t=>t.includes('Not/A_Real_Zone')),false);
});

test('approval expiry remains distinct from a generic failure on mobile and desktop',()=>{
  const {context,briefs}=sandbox(snapshot({
    state:'needs_review',attention:'needs_review',reasonCode:'approval_expired',
    reason:'审批过期，未及时处理',
  }));
  for(const matches of [false,true]){
    context.mobile={matches};
    vm.runInContext('renderCards()',context);
    assert.ok(briefs.querySelectorAll('div').some(el=>el.textContent==='审批过期，未及时处理'));
  }
  context.view=snapshot({state:'needs_review',attention:'needs_review'});
  vm.runInContext('renderCards()',context);
  assert.ok(!briefs.querySelectorAll('div').some(el=>el.textContent.includes('审批过期')));
});
