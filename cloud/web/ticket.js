import {request} from './console-api.js';
import {confirmAction,dataTable,showState} from './console-components.js';
import {failure,summary,time} from './console-data-page.js';

const id=new URLSearchParams(location.search).get('id')??'';
const state=document.getElementById('state');
const host=document.getElementById('ticket');
let current,loading=false,socket,owner='',timer,draft,reworkUncertain=false;
const labels={
  queued:'排队',running:'运行中',accepted:'通过验收',accepted_manual:'已验收（人工）',
  needs_review:'待核对',reworked:'已退回返工',
  failed:'失败',cancelled:'已取消', passed:'通过',unverified:'未验证'
};

function heading(label){
  const element=document.createElement('h2');element.textContent=label;return element;
}
function link(id,label){
  const a=document.createElement('a');a.href='/ticket?'+new URLSearchParams({id});
  a.textContent=label;return a;
}

function draw(next){
  const active=document.activeElement;
  const editing=draft&&(active===draft.objective||active===draft.criteria)
    ?{element:active,start:active.selectionStart,end:active.selectionEnd}:null;
  const {ticket,timeline}=next;
  const title=heading(ticket.objective);
  const details=document.createElement('div');
  summary(details,'工单状态',[
    {label:'状态',value:labels[ticket.state]??'未知'},
    {label:'项目',value:ticket.project??'—'},
    {label:'设备',value:ticket.device??'—'},
    {label:'最近更新',value:time(ticket.updatedAt)},
    {label:'权限',value:ticket.access+(ticket.network?' · 联网':'')}
  ]);
  host.replaceChildren(title,details);
  if(ticket.attention){const note=document.createElement('p');note.textContent=ticket.attention;host.append(note);}
  if(ticket.lateResult){
    const late=document.createElement('p');
    late.textContent='已取消后收到补报 · '+time(ticket.lateResult.receivedAt)+' · '+ticket.lateResult.status;
    host.append(late);
  }
  if(ticket.manualReview){
    const review=ticket.manualReview;
    const actors={browser:'网页',device:'受信任设备'};
    const decisions={accept:'通过',rework:'退回返工'};
    const source=(actors[review.actorKind]??'—')+(review.actorDevice?' · '+review.actorDevice:'');
    host.append(heading('人工验收记录'),dataTable('人工验收',['发生时间','决定','操作人','来源','说明'],[
      [time(review.at),decisions[review.decision]??'—',review.actor??'—',source,review.reason??'—']
    ]));
    // Legacy true meant the device was online, not that it rechecked this run.
    const note=document.createElement('p');
    note.textContent='没有本次运行及产物的设备复查证据';
    host.append(note);
    if(review.reworkTaskId)host.append(link(review.reworkTaskId,'查看返工单'));
  }
  host.append(heading('执行时间线'));
  const accuracy={created:'创建',assigned:'派给设备',execution_acknowledged:'设备接单',state_changed:'状态变化',approval_changed:'审批变化',receipt_recorded:'验收回执',manual_review:'人工验收',late_result:'取消后补报'};
  if(timeline.length){
    host.append(dataTable('宿主记录',['发生时间','事件','设备','说明'],timeline.map(event=>[
      time(event.at),accuracy[event.kind]??event.kind,event.device??'—',labels[event.detail]??event.detail??'—'
    ])));
  }else{const missing=document.createElement('p');missing.textContent='当时未记录时间线。';host.append(missing);}
  const checks=ticket.receipt?.checkResults;
  const rows=Array.isArray(checks)&&checks.length===ticket.acceptanceCriteria.length?checks:[];
  host.append(heading('验收条件'),dataTable('设备回执',['条件','结果'],ticket.acceptanceCriteria.map((criterion,index)=>[
    criterion,labels[rows[index]?.status]??labels.unverified
  ])));
  if(ticket.approvals?.length)host.append(heading('待审批'),dataTable('设备提交的审批',['操作','原因','截止时间'],ticket.approvals.map(item=>[
    item.tool,item.reason,time(item.expiresAt)
  ])));
  if(next.approvalHistory?.length){
    const actors={browser:'网页登录会话',device:'受信任设备',executor:'执行设备'};
    const decisions={once:'允许本次',ticket:'本工单允许',deny:'拒绝',closed:'执行设备关闭审批'};
    host.append(heading('已记录的审批决定'),dataTable('审批决定',['发生时间','来源','执行设备','工具','决定'],
      next.approvalHistory.map(item=>[time(item.decidedAt),
        (actors[item.actorKind]??'—')+(item.actorDevice?' · '+item.actorDevice:''),
        item.executorDevice??'—',item.tool,decisions[item.outcome]??'待确认'])));
  }
  if(next.redispatchedFrom?.taskId)host.append(link(next.redispatchedFrom.taskId,'查看原工单'));
  else if(ticket.reworkOf)host.append(link(ticket.reworkOf,'查看原工单'));
  for(const item of next.redispatchedTo??[])host.append(document.createTextNode(' · '),link(item.taskId,'查看重派工单'));
  if(ticket.state==='needs_review'&&!ticket.manualReview)host.append(reviewControls(next));
  if(['queued','running'].includes(ticket.state))host.append(control('取消派工',()=>cancel()));
  if(['failed','needs_review','cancelled'].includes(ticket.state)&&ticket.project)host.append(rerun(next));
  if(ticket.state==='queued'){const a=document.createElement('a');a.href='/pm#active';a.textContent='返回管家选择或更换设备';host.append(a);}
  if(editing&&editing.element.isConnected){
    editing.element.focus();
    editing.element.setSelectionRange?.(editing.start,editing.end);
  }
}

function control(text,handle){
  const button=document.createElement('button');button.type='button';button.textContent=text;
  button.addEventListener('click',handle);return button;
}

function reviewControls(next){
  const section=document.createElement('section');
  const hint=document.createElement('p');
  hint.textContent='执行端离线或已撤销时仍可验收，会注明“执行结果未在设备上复查”。';
  const actions=document.createElement('div');
  const accept=control('确认通过',()=>{
    if(current&&current.revision===next.revision)
      void send(current,{type:'review',taskId:id,decision:'accept',confirmed:true});
  });
  const rework=control('退回返工',()=>openRework(next));
  if(reworkUncertain){
    accept.disabled=true;rework.disabled=true;
    hint.textContent='返工提交结果尚未确认，请刷新核对原单。';
  }
  actions.append(accept,rework);
  section.append(heading('人工验收'),hint,actions);
  return section;
}

function openRework(target){
  if(reworkUncertain)return;
  const dialog=document.createElement('dialog');dialog.dataset.reworkDraft='true';
  const form=document.createElement('form');
  form.method='dialog';
  const title=document.createElement('h2');title.textContent='退回返工';
  const label=document.createElement('p');
  label.textContent='写一句返工要求，会连同上一轮回执一起派回原设备，原工单记录不改写。';
  const reason=document.createElement('textarea');
  reason.setAttribute('aria-label','返工要求');
  reason.maxLength=512;
  const note=document.createElement('p');note.setAttribute('role','status');
  const cancel=control('取消',()=>dialog.close('cancel'));
  const confirm=control('确认退回返工',async()=>{
    const text=reason.value.trim();
    if(!text){note.textContent='请先写一句返工要求。';return;}
    if(new TextEncoder().encode(text).length>512){note.textContent='返工要求不能超过 512 字节。';return;}
    if(!current||current.revision!==target.revision){note.textContent='工单状态已变化，请刷新核对；返工要求仍可复制。';return;}
    confirm.disabled=true;
    const sent=await send(current,{type:'review',taskId:id,decision:'rework',reason:text,confirmed:true});
    const uncertain=sent!==true&&(!sent?.status||sent.status>=500||sent.status===409);
    if(uncertain){reworkUncertain=true;await load();if(current)draw(current);}
    confirm.disabled=uncertain;
    if(sent===true)dialog.close('confirm');
    else if(current?.ticket.state==='reworked')note.textContent='原单已显示退回，请核对人工验收记录和返工单；输入仍可复制。';
    else if(sent?.code==='pm_rework_objective_too_long')note.textContent='返工交接材料超过目标 4096 字节上限，请缩短返工要求或核对原单交接记录；文字仍可修改或复制。';
    else if(uncertain)note.textContent='提交结果尚未确认，请刷新核对原单；输入仍可复制。';
    else note.textContent='未能退回；请核对工单状态和返工要求，文字仍可修改或复制。';
  });
  form.append(title,label,reason,note,cancel,confirm);
  dialog.append(form);
  dialog.addEventListener('close',()=>dialog.remove(),{once:true});
  document.body.append(dialog);
  dialog.showModal();
  reason.focus();
}

async function send(next,action){
  if(!current||current.revision!==next.revision){
    showState(state,'error','工单或账号状态已变化，请重新核对。',()=>void load());return false;
  }
  try{
    const result=await request('/api/pm',{method:'POST',headers:{
      'X-Kiana-Pm-Revision':String(next.revision),'X-Kiana-Account':owner
    },body:{id:crypto.randomUUID(),action}});
    if(action.type==='redispatch'){
      const previous=new Set((next.redispatchedTo??[]).map(row=>row.taskId));
      await load();
      const newest=current?.redispatchedTo?.find(row=>!previous.has(row.taskId));
      if(newest)location.assign(link(newest.taskId,'').href);
    }else if(result)await load();
    return true;
  }catch(error){
    if([401,403,404].includes(error?.status))clearView();
    if(error?.status===409)showState(state,'error','该工单已处理或状态已变化，请刷新核对。',()=>void load());
    else failure(state,error,()=>void load());
    return {code:error?.code,status:error?.status};
  }
}

async function cancel(){
  if(await confirmAction({title:'取消派工',message:'设备可能已经产生改动。取消后仍应核对已执行的工作。',confirmLabel:'确认取消'})&&current){
    await send(current,{type:'cancel',taskId:id});
  }
}

const criteriaText=ticket=>ticket.acceptanceCriteria.join('\n');
const permissionText=ticket=>ticket.access+(ticket.network?' · 联网':'');
function rerunBasis(next){
  const {ticket}=next;
  return JSON.stringify([ticket.objective,criteriaText(ticket),ticket.project,permissionText(ticket)]);
}
const redispatchable=ticket=>['failed','needs_review','cancelled'].includes(ticket.state)&&Boolean(ticket.project);

function makeRerun(ticket){
  const panel=document.createElement('details');
  const label=document.createElement('summary');label.textContent='按原要求或编辑后重派';
  const objective=document.createElement('textarea');objective.maxLength=4096;objective.setAttribute('aria-label','重派任务要求');
  const criteria=document.createElement('textarea');criteria.setAttribute('aria-label','重派验收条件');
  const note=document.createElement('p');note.setAttribute('role','status');
  const actions=document.createElement('div');
  const entry={owner,objective,criteria,note,panel,conflicted:false,
    base:{objective:ticket.objective,criteria:criteriaText(ticket),access:ticket.access,network:ticket.network,project:ticket.project}};
  const button=control('创建待派工工单',async()=>{
    if(!current)return;
    const target=current;
    const hint=entry.conflicted?'（工单原任务或权限已变化，请按下方差异核对）。':'。';
    if(await confirmAction({title:'核对重新派工',message:objective.value+hint+'新工单随后仍需确认设备和权限。',confirmLabel:'确认建立'})){
      if(!current||rerunBasis(current)!==rerunBasis(target)){
        note.textContent='确认期间工单原任务或权限已变化，本次未提交，请核对差异后重新确认。';return;
      }
      entry.conflicted=false;
      await send(current,{type:'redispatch',taskId:id,objective:objective.value.trim(),project:current.ticket.project,
        access:current.ticket.access,network:current.ticket.network,
        acceptanceCriteria:criteria.value.split('\n').map(item=>item.trim()).filter(Boolean),confirmed:true});
    }
  });
  const discard=control('取消编辑',()=>{
    objective.value=entry.base.objective;
    criteria.value=entry.base.criteria;
    entry.conflicted=false;
    note.textContent='';
    objective.focus();
  });
  actions.append(button,discard);
  panel.append(label,objective,criteria,note,actions);
  objective.value=entry.base.objective;
  criteria.value=entry.base.criteria;
  return entry;
}

function rerun(next){
  const {ticket}=next;
  const criteria=criteriaText(ticket);
  if(!draft||draft.owner!==owner)draft=makeRerun(ticket);
  else{
    const previous=draft.base;
    const changes=[];
    if(previous.objective!==ticket.objective)changes.push('任务要求：'+previous.objective+' → '+ticket.objective);
    if(previous.criteria!==criteria)changes.push('验收条件：'+previous.criteria+' → '+criteria);
    if(previous.access!==ticket.access||previous.network!==ticket.network||previous.project!==ticket.project){
      changes.push('权限/项目：'+(previous.project??'—')+' · '+previous.access+(previous.network?' · 联网':'')+' → '+(ticket.project??'—')+' · '+permissionText(ticket));
    }
    if(changes.length){
      const untouched=draft.objective.value===previous.objective&&draft.criteria.value===previous.criteria;
      draft.base={objective:ticket.objective,criteria,access:ticket.access,network:ticket.network,project:ticket.project};
      if(untouched){draft.objective.value=ticket.objective;draft.criteria.value=criteria;}
      draft.conflicted=true;
      draft.note.textContent='工单原任务或权限已变化，旧确认已作废。'+changes.join('；')+'。请核对差异与你的草稿后再提交。';
    }
  }
  return draft.panel;
}

function clearView(){
  draft=undefined;current=undefined;owner='';reworkUncertain=false;
  host.replaceChildren();
  for(const dialog of document.querySelectorAll('dialog[open]'))dialog.close('cancel');
  const active=socket;socket=undefined;active?.close();
}

async function load(allowRelogin=true){
  if(loading)return;
  if(!/^[A-Za-z0-9_.-]{1,96}$/u.test(id)){
    showState(state,'empty','缺少有效的工单编号。');return;
  }
  loading=true;
  let relogin=false;
  try{
    if(!owner)owner=(await request('/api/auth/status')).accountId;
    const activeOwner=owner;
    const next=await request('/api/pm/tickets/'+encodeURIComponent(id),{headers:{'X-Kiana-Account':activeOwner}});
    if(activeOwner===owner){
      showState(state,'ready','');
      if(current&&(rerunBasis(current)!==rerunBasis(next)||redispatchable(current.ticket)!==redispatchable(next.ticket))){
        for(const dialog of document.querySelectorAll('dialog[open]'))
          if(dialog.dataset.reworkDraft!=='true')dialog.close('cancel');
      }
      if(!current||JSON.stringify(current)!==JSON.stringify(next)){current=next;draw(next);}
      else current=next;
      if(next.ticket.state==='reworked'){
        for(const dialog of document.querySelectorAll('dialog[open]')){
          if(dialog.dataset.reworkDraft==='true')
            dialog.querySelector('[role="status"]').textContent='原单已显示退回，请核对人工验收记录和返工单；输入仍可复制。';
        }
      }
      if(!socket)watch();
    }else relogin=true;
  }catch(error){
    const status=/** @type {{status?:number}} */(error)?.status;
    if([401,403,404].includes(status)){
      clearView();
      if(allowRelogin&&status!==404)relogin=true;
    }
    failure(state,error,()=>void load());
  }finally{loading=false;}
  if(relogin)await load(false);
}
function watch(){
  const address=new URL('/api/pm/watch',location.href);
  address.protocol=address.protocol==='https:'?'wss:':'ws:';
  let ws;
  try{ws=new WebSocket(address);}catch{return;}
  socket=ws;
  ws.onmessage=event=>{if(event.data==='refresh')void load();};
  ws.onclose=()=>{if(socket===ws)socket=undefined;};
}
timer=setInterval(()=>{if(!document.hidden&&!socket)void load();},1500);
window.addEventListener('pagehide',()=>{clearInterval(timer);socket?.close();});
void load();
