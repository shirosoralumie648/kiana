// Render server-owned snapshots as text. The review sheet holds a copy of
// an exact action. Reordering, revocation or a new Ask cannot retarget it.
'use strict';
const live = t => ['queued','running'].includes(t.state);
const waiting = t => !!t.attention || t.approvals.length > 0;
const rights = t => t.network ? '写入、执行和联网' :
  ({read:'只读',write:'写入',execute:'写入和执行'})[t.access];
const attention = {
  confirm_dispatch:'请核对目标、权限与验收条件，选择设备后确认派工。',
  choose_project:'请选择项目与设备。', choose_device:'请选择接单设备。',
  device_unavailable:'指定设备不可用，请选择其他设备。',
  no_eligible_device:'没有满足要求的在线设备。请检查执行者和权限。',
  needs_review:'请在执行设备上复核验收结果。', expired:'派工已超时，请核对现场进度。',
  rejected:'设备未接单或未返回有效回执。'
};
const tabs={chat:'对话',active:'进行中',needs:'需要你',history:'记录'};
const blank={
  active:['没有进行中的工单','告诉管家想完成什么，项目和进度会显示在这里。'],
  needs:['暂时不需要你处理','设备选择、操作审批和需要复核的结果会显示在这里。'],
  history:['还没有交付记录','任务结束后，可以在这里查看结果和验收条件。']
};
const fact=(text,code=false)=>node('div',text,code?'fact code':'fact');
function button(text,action,primary=false) {
  const el=node('button',text,primary?'action positive':'action');
  el.type='button'; el.onclick=action; return el;
}
function contract(task) {
  const device=view.devices.find(d=>d.id===task.device);
  const content=[fact(task.objective),fact((task.project||'待选项目')+' · '+
    (device?.name||task.device||'待选设备')+' · '+rights(task))];
  if(task.device) content.push(fact('设备编号 '+task.device,true));
  if(task.plan){
    content.push(fact(task.plan.reason),fact(task.plan.routingNote));
    if(task.plan.suggestedDevice)content.push(fact("建议设备 "+task.plan.suggestedDevice,true));
  }
  const list=node('ul');
  for (const check of task.acceptanceCriteria) list.append(node('li',check));
  content.push(node('strong','验收条件'),list);
  return content;
}
function approval(task,card) {
  const box=node('div',undefined,'ask-box');
  const expires=new Date(card.expiresAt).toLocaleString('zh-CN',{hour12:false});
  box.append(node('strong','审批 · '+card.tool),fact(card.reason),fact(card.summary,true),
    node('p',expires+' 前有效','muted'));
  function decide(decision,label){
    const action={type:'decide',taskId:task.taskId,requestId:card.requestId,decision,confirmed:true};
    review(task,action,label,[...contract(task),node('strong','请求使用 '+card.tool),
      fact(card.reason),fact(card.summary,true),fact('请求编号 '+card.requestId,true),
      fact('有效期至 '+expires),fact(decision==='ticket'?'该工单中匹配本次规则的操作将获得许可。':
        decision==='deny'?'本次请求将被拒绝。':'仅本次操作有效。')]);
  }
  const actions=node('div',undefined,'actions');
  actions.append(button('拒绝',()=>decide('deny','拒绝')));
  if(card.allowOnce) actions.append(button('允许一次',()=>decide('once','允许一次'),true));
  box.append(actions);
  if(card.allowTicket) box.append(button('本次派工允许',()=>decide('ticket','本次派工允许')));
  if(!card.allowOnce&&!card.allowTicket) box.append(fact('信息不完整，请在执行设备上核对。'));
  return box;
}
function ticket(task,opened) {
  const item=node('details'), summary=node('summary'), top=node('div',undefined,'item-head');
  item.dataset.task=task.taskId;
  item.open=opened;
  top.append(node('span',task.project||'待选项目','alias'),node('span',
    task.approvals.length?'待审批':states[task.state], 'state '+(task.approvals.length?'queued':task.state)));
  const time=new Date(task.updatedAt).toLocaleString('zh-CN',{month:'numeric',day:'numeric',hour:'2-digit',minute:'2-digit'});
  summary.append(top,node('p',task.objective,'objective'),node('span',time+' · '+rights(task),'stamp'));
  const detail=node('div',undefined,'detail');
  if(task.attention&&(!task.plan||attention[task.attention]))detail.append(node('p',attention[task.attention]||'请核对设备和权限。'));
  for(const option of task.choices||[]){
    const title='派给 '+option.name+' · '+option.project;
    detail.append(button(title,()=>review(task,
      {type:'choose',taskId:task.taskId,device:option.device,project:option.project,confirmed:true},
      '派工',[fact(title),...contract({...task,...option})]),true));
  }
  for(const c of task.approvals)detail.append(approval(task,c));
  detail.append(...contract(task).slice(1));
  if(task.state==='cancelled'){
    const late=task.lateResult;
    if(late){
      const info={
        completed:'取消后收到完成回执，文件可能已生成，请核对项目。',
        failed:'取消后收到失败回执，请核对已执行的操作。',
        cancelled:'执行端已确认取消。'
      };
      detail.append(fact(info[late.status]||'收到执行端补报，请核对项目。'));
      if(late.summary) detail.append(fact(late.summary));
      if(late.ticketId) detail.append(fact('执行端工单 '+late.ticketId,true));
    } else if(task.cancellationRequestedAt!=null){
      detail.append(fact('派工已取消，执行端尚未确认。'));
    }
  }
  const receipt=task.receipt;
  if(receipt) detail.append(fact('检查结果 · '+(checks[receipt.checks]||'待核对')),
    fact('工具调用 '+(receipt.toolCalls??'—')+' 次 · 证据 '+(receipt.evidence??'—')+' 项'));
  detail.append(node('p','工单 '+task.taskId,'muted'));
  if(live(task)) detail.append(button('取消派工',()=>review(task,{type:'cancel',taskId:task.taskId},
    '取消派工',[...contract(task),fact('已经执行的改动仍需在项目中核对。')])));
  item.append(summary,detail);return item;
}
function renderCards(){
  const list=$('#briefs'), opened=new Map([...list.querySelectorAll('details')].map(el=>[el.dataset.task,el.open]));
  const rows=view.tickets.filter(t=>tab==='needs'?waiting(t):tab==='active'?live(t):!live(t));
  const count=view.tickets.filter(waiting).length;
  for(const button of document.querySelectorAll('[data-tab]')) {
    const selected=button.closest('nav')?(mobileTab===button.dataset.tab):(tab===button.dataset.tab);
    button.setAttribute('aria-pressed',selected);
    if(button.querySelector('b'))button.querySelector('b').textContent=count||'';
  }
  $('#count').textContent=rows.length;
  $('.rail-head h2').textContent=mobile.matches?tabs[tab]:'工作清单';
  $('main').classList.toggle('show-projects',mobileTab!=='chat');
  const offset=list.scrollTop;
  list.replaceChildren(...rows.map(t=>ticket(t,opened.get(t.taskId)??waiting(t))));
  if(!rows.length){
    const empty=node('div',undefined,'empty');
    empty.append(node('strong',blank[tab][0]),node('span',blank[tab][1]));
    list.append(empty);
  }
  list.scrollTop=offset;
}
function renderChat() {
  const scroll=$('#scroll'), thread=$('#messages');
  const atEnd=scroll.scrollHeight-scroll.scrollTop-scroll.clientHeight<80;
  const fragment=document.createDocumentFragment();
  let lastRole;
  for(const m of view.conversation){
    if(m.role==='user'){
      const row=node('article');row.append(node('div',m.text,'user'));fragment.append(row);
    }else if(lastRole==='pm'){
      fragment.lastElementChild.append(node('div',m.text,'answer'));
    }else fragment.append(pair(null,m.text));
    lastRole=m.role;
  }
  $('#welcome').hidden=view.conversation.length>0;
  thread.replaceChildren(fragment);
  if(atEnd)scroll.scrollTop=scroll.scrollHeight;
}
