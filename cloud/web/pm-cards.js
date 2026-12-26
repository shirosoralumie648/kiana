// Render server-owned snapshots as text. The review sheet holds a copy of
// an exact action. Reordering, revocation or a new Ask cannot retarget it.
'use strict';
const live = t => ['queued','running'].includes(t.state);
const waiting = t => !!t.attention || t.approvals.length > 0;
const rights = t => t.network ? pmText("写入、执行和联网","Writes, commands and network") :
  ({read:pmText("只读","Read-only"),write:pmText("写入","Write"),execute:pmText("写入和执行","Write and run commands")})[t.access];
const attention = {
  confirm_dispatch:'请核对目标、权限与验收条件，选择设备后确认派工。',
  needs_criteria:'写入或执行类工单需要明确的验收标准。请补充验收条件后确认派工。',
  choose_project:'请选择项目与设备。', choose_device:'请选择接单设备。',
  device_unavailable:'指定设备不可用，请选择其他设备。',
  no_eligible_device:'没有满足要求的在线设备。请检查执行者和权限。',
  needs_review:'请在执行设备上复核验收结果。', expired:'派工已超时，请核对现场进度。',
  rejected:'设备未接单或未返回有效回执。'
};
const tabs={chat:pmText("对话","Conversation"),active:pmText("进行中","Active"),needs:pmText("需要你","Needs attention"),history:pmText("记录","History")};
const blank={
  active:[pmText("没有进行中的工单","No active tickets"),pmText("告诉管家想完成什么，项目和进度会显示在这里。","Ask the assistant to start work. Projects and progress appear here.")],
  needs:[pmText("暂时不需要你处理","Nothing needs attention"),pmText("设备选择、操作审批和需要复核的结果会显示在这里。","Device selection, approvals and work awaiting review appear here.")],
  history:[pmText("还没有交付记录","No delivery history"),pmText("任务结束后，可以在这里查看结果和验收条件。","Results and acceptance criteria appear here after a task finishes.")]
};
const fact=(text,code=false)=>node('div',text,code?'fact code':'fact');
const criteriaDrafts=new Map();
function clearCriteriaDrafts(){criteriaDrafts.clear();}
function button(text,action,primary=false) {
  const el=node('button',text,primary?'action positive':'action');
  el.type='button'; el.onclick=action; return el;
}
function contract(task) {
  const device=view.devices.find(d=>d.id===task.device);
  const content=[fact(task.objective),fact((task.project||pmText("待选项目","Select a project"))+' · '+
    (device?.name||task.device||pmText("待选设备","Select a device"))+' · '+rights(task))];
  if(task.device) content.push(fact(pmText("设备编号 ","Device ID ")+task.device,true));
  if(task.plan){
    content.push(fact(task.plan.reason),fact(task.plan.routingNote));
    if(task.plan.suggestedDevice)content.push(fact(pmText("建议设备 ","Suggested device ")+task.plan.suggestedDevice,true));
  }
  const list=node('ul');
  for (const [i, check] of task.acceptanceCriteria.entries()) {
    const auto = task.criteriaAuto?.[i];
    const tag = auto === undefined ? '' : auto ? '（自动验收）' : '（需人工核对）';
    list.append(node('li',check+tag));
  }
  content.push(node('strong',pmText("验收条件","Acceptance criteria")),list);
  return content;
}
function approval(task,card) {
  const box=node('div',undefined,'ask-box');
  const expires=new Date(card.expiresAt).toLocaleString(document.documentElement.lang,{hour12:false});
  box.append(node('strong',pmText("审批 · ","Approval · ")+card.tool),fact(card.reason),fact(card.summary,true),
    node('p',expires+pmText(" 前有效"," expiry"),'muted'));
  function decide(decision,label){
    const action={type:'decide',taskId:task.taskId,requestId:card.requestId,decision,confirmed:true};
    review(task,action,label,[...contract(task),node('strong',pmText("请求使用 ","Request to use ")+card.tool),
      fact(card.reason),fact(card.summary,true),fact(pmText("请求编号 ","Request ID ")+card.requestId,true),
      fact(pmText("有效期至 ","Expires ")+expires),fact(decision==='ticket'?pmText("该工单中匹配本次规则的操作将获得许可。","Matching actions will be allowed for this ticket."):
        decision==='deny'?pmText("本次请求将被拒绝。","This request will be denied."):pmText("仅本次操作有效。","Allows only this action."))]);
  }
  const actions=node('div',undefined,'actions');
  actions.append(button(pmText("拒绝","Deny"),()=>decide('deny',pmText("拒绝","Deny"))));
  if(card.allowOnce) actions.append(button(pmText("允许一次","Allow once"),()=>decide('once',pmText("允许一次","Allow once")),true));
  box.append(actions);
  if(card.allowTicket) box.append(button(pmText("本次派工允许","Allow for this ticket"),()=>decide('ticket',pmText("本次派工允许","Allow for this ticket"))));
  if(!card.allowOnce&&!card.allowTicket) box.append(fact('信息不完整，请在执行设备上核对。'));
  return box;
}
function ticket(task,opened) {
  const item=node('details'), summary=node('summary'), top=node('div',undefined,'item-head');
  item.dataset.task=task.taskId;
  item.open=opened;
  top.append(node('span',task.project||pmText("待选项目","Select a project"),'alias'),node('span',
    task.approvals.length?pmText("待审批","Waiting for approval"):states[task.state], 'state '+(task.approvals.length?'queued':task.state)));
  const time=new Date(task.updatedAt).toLocaleString(document.documentElement.lang,{month:'numeric',day:'numeric',hour:'2-digit',minute:'2-digit'});
  summary.append(top,node('p',task.objective,'objective'),node('span',time+' · '+rights(task),'stamp'));
  const detail=node('div',undefined,'detail');
  if(task.attention&&(!task.plan||attention[task.attention]))detail.append(node('p',attention[task.attention]||'请核对设备和权限。'));
  if(task.attention==='needs_criteria'){
    const area=document.createElement('textarea');
    area.rows=3; area.className='criteria-input';
    area.placeholder='每行一条验收条件，例如 file:README.md exists';
    area.setAttribute('aria-label','验收条件');
    area.value=criteriaDrafts.get(task.taskId)??'';
    area.oninput=()=>{
      if(area.value)criteriaDrafts.set(task.taskId,area.value);
      else criteriaDrafts.delete(task.taskId);
    };
    detail.append(area);
    for(const option of task.choices||[]){
      const label=pmText("补条件后派给 ","Add criteria and dispatch to ")+option.name+' · '+option.project;
      detail.append(button(label,()=>{
        const acceptanceCriteria=area.value.split('\n').map(v=>v.trim()).filter(Boolean);
        if(!acceptanceCriteria.length)return warn(pmText("请先填写至少一条验收条件。","Add at least one acceptance criterion first."));
        review(task,{type:'choose',taskId:task.taskId,device:option.device,project:option.project,acceptanceCriteria,confirmed:true},
          label,[fact(label),...contract({...task,...option,acceptanceCriteria,criteriaAuto:undefined}),
            fact(pmText("确认后才会发送到执行设备。","Sent to the executor only after confirmation."))]);
      }));
    }
  }else for(const option of task.choices||[]){
    const title=pmText("派给 ","Dispatch to ")+option.name+' · '+option.project;
    detail.append(button(title,()=>review(task,
      {type:'choose',taskId:task.taskId,device:option.device,project:option.project,confirmed:true},
      pmText("派工","Dispatch"),[fact(title),...contract({...task,...option})]),true));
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
  detail.append(node('p',pmText("工单 ","Ticket ")+task.taskId,'muted'));
  if(live(task)) detail.append(button(pmText("取消派工","Cancel dispatch"),()=>review(task,{type:'cancel',taskId:task.taskId},
    pmText("取消派工","Cancel dispatch"),[...contract(task),fact('已经执行的改动仍需在项目中核对。')])));
  detail.append(pmTicketLink(task.taskId));
  item.append(summary,detail);return item;
}
function renderCards(){
  const list=$('#briefs'), opened=new Map([...list.querySelectorAll('details')].map(el=>[el.dataset.task,el.open]));
  const pending=new Set(view.tickets.filter(t=>t.attention==='needs_criteria').map(t=>t.taskId));
  for(const id of criteriaDrafts.keys())if(!pending.has(id))criteriaDrafts.delete(id);
  const rows=view.tickets.filter(t=>tab==='needs'?waiting(t):tab==='active'?live(t):!live(t));
  const count=view.tickets.filter(waiting).length;
  for(const button of document.querySelectorAll('[data-tab]')) {
    const selected=button.closest('nav')?(mobileTab===button.dataset.tab):(tab===button.dataset.tab);
    button.setAttribute('aria-pressed',selected);
    if(button.querySelector('b'))button.querySelector('b').textContent=count||'';
  }
  $('#count').textContent=rows.length;
  $('.rail-head h2').textContent=mobile.matches?tabs[tab]:pmText("工作清单","Work list");
  $('main').classList.toggle('show-projects',mobileTab!=='chat');
  const offset=list.scrollTop;
  const focused=list.contains(document.activeElement) ? document.activeElement : null;
  const selection=focused&&typeof focused.selectionStart==='number'
    ? [focused.selectionStart,focused.selectionEnd] : null;
  const focusedCard=focused?.closest('details[data-task]');
  const focusedIndex=focusedCard
    ? [...focusedCard.querySelectorAll('summary,button,a,input,select,textarea')].indexOf(focused)
    : -1;
  list.replaceChildren(...rows.map(t=>ticket(t,opened.get(t.taskId)??waiting(t))));
  if(!rows.length){
    const empty=node('div',undefined,'empty');
    empty.append(node('strong',blank[tab][0]),node('span',blank[tab][1]));
    list.append(empty);
  }
  const replacement=focusedCard && [...list.querySelectorAll('details[data-task]')]
    .find(card=>card.dataset.task===focusedCard.dataset.task);
  if(replacement&&focusedIndex>=0){
    const candidate=replacement.querySelectorAll('summary,button,a,input,select,textarea')[focusedIndex];
    const target=candidate?.getAttribute('aria-label')===focused.getAttribute('aria-label')
      && candidate?.textContent===focused.textContent ? candidate : replacement.querySelector('summary');
    if(target){
      target.focus({preventScroll:true});
      if(selection&&typeof target.setSelectionRange==='function')
        try{target.setSelectionRange(selection[0],selection[1]);}catch{}
    }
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
      const answer=node('div',undefined,'answer');answer.append(pmMarkdown(m.text));fragment.lastElementChild.append(answer);
    }else{
      const row=pair(null,'');
      (row.querySelector('.answer')??row).append(pmMarkdown(m.text));fragment.append(row);
    }
    lastRole=m.role;
  }
  if(planning&&!view.conversation.some(message=>message.role==='user'&&message.text===planning.text&&message.at>=Date.now()-3000)){
    const row=node('article');row.dataset.pending='true';
    row.append(node('div',planning.text,'user'));fragment.append(row);
  }
  $('#welcome').hidden=view.conversation.length>0||!!planning;
  thread.replaceChildren(fragment);
  if(atEnd)scroll.scrollTop=scroll.scrollHeight;
}
