'use strict';
let planning=null;
let archived=[];
let archivedTickets=[];
let historyRevision=0;
let exportAbort=null;
let archiveCursor=null;
let ticketCursor=null;
let archiveFilters=null;
let historyGeneration=0;
let historyBusy=false;
let draftOwner='';
const draftMode='kiana.pm.draft.enabled';
const draftKey=()=> 'kiana.pm.draft.'+draftOwner;
const draftScopeKey=()=>draftKey()+'.scope';
const draftPendingKey=()=>draftKey()+'.pending';
let draftReview=null, draftPending=false, pendingRetry=null, retrySelected=false;
function markDraftPending(pending, request=null){
  draftPending=pending;pendingRetry=pending?request:null;retrySelected=false;draftPendingNotice();
  if(!draftOwner||!draftEnabled())return;
  try{if(pending)sessionStorage.setItem(draftPendingKey(),request?JSON.stringify(request):'1');else sessionStorage.removeItem(draftPendingKey());}catch{}
}
function draftPendingNotice(){
  document.getElementById('pm-draft-pending').hidden=!draftPending;
  document.getElementById('pm-draft-pending-retry').hidden=!pendingRetry;
  const detail=document.getElementById('pm-draft-pending-original');
  const content=document.getElementById('pm-draft-pending-content');
  detail.hidden=true;content.textContent='';
  try{
    const action=JSON.parse(pendingRetry?.key);
    if(action?.type!=='message'||typeof action.text!=='string')return;
    content.textContent=pmText('正文：','Text: ')+action.text+'\n'+
      pmText('项目 / 设备：','Project / device: ')+(action.project||pmText('自动选择','Automatic'))+' / '+(action.device||pmText('自动选择','Automatic'))+'\n'+
      pmText('权限：','Access: ')+action.access+(action.network?' + '+pmText('联网','network'):'')+'\n'+
      pmText('验收条件：','Criteria: ')+(action.acceptanceCriteria||[]).join('；')+'\n'+
      pmText('时间要求：','Time: ')+(action.time?JSON.stringify(action.time):pmText('无','None'));
    detail.hidden=false;
  }catch{}
}
const phase=()=>document.getElementById('pm-phase');
const stopButton=()=>document.getElementById('pm-stop');

function startPlanning(id,text,isRetry=false){
  planning={id,text,isRetry,stopping:false};
  phase().textContent=pmText('正在规划…','Planning…');
  stopButton().hidden=false;
  renderChat();
}
function endPlanning(status){
  planning=null;stopButton().hidden=true;phase().textContent=status;
  if(view)renderChat();
}
async function stopPlanning(){
  if(!planning||planning.stopping)return;
  const current=planning;current.stopping=true;stopButton().disabled=true;
  try{
    const response=await fetch('/api/pm/plan/stop',{method:'POST',headers:{...accountHeaders(),'content-type':'application/json'},
      body:JSON.stringify({id:current.id}),signal:AbortSignal.timeout(8000)});
    if(planning!==current)return;
    if(response.ok){
      endPlanning(pmText('规划已停止。','Planning stopped.'));
      submissionAbort?.abort();
      retry=null;
    }else phase().textContent=pmText('提交已进入下一阶段，请刷新查看。','The request may have moved on. Refresh to check.');
  }catch{if(planning===current)phase().textContent=pmText('未收到停止确认。','Stop could not be confirmed.');}
  finally{stopButton().disabled=false;if(planning===current)current.stopping=false;}
}

function draftEnabled(){
  try{return sessionStorage.getItem(draftMode)!=='off';}catch{return false;}
}
function saveDraft(){
  if(!draftOwner||!draftEnabled())return;
  try{
    if(input.value){
      sessionStorage.setItem(draftKey(),input.value);
      // Keep the unconfirmed scope until the user has reviewed it.
      if(!draftReview)sessionStorage.setItem(draftScopeKey(),JSON.stringify({version:1,text:input.value,project:options.project||'',device:options.device||'',criteria:options.acceptanceCriteria,hadRights:options.access!=='read'||options.network,timeDraft:timeDraft()}));
      else if(draftReview.saved)sessionStorage.setItem(draftScopeKey(),JSON.stringify({...draftReview.saved,text:input.value,timeDraft:timeDraft()}));
    }else{sessionStorage.removeItem(draftKey());sessionStorage.removeItem(draftScopeKey());draftReview=null;draftReviewNotice();}
  }catch{try{sessionStorage.removeItem(draftScopeKey());}catch{}}
}
function setupComposer(owner){
  // Project completions use the current device list on each refresh. A
  // textarea has no datalist, so only update the visible button group.
  if(owner!==draftOwner){
    draftOwner=owner;
    document.getElementById('pm-draft').checked=draftEnabled();
    options=fresh();draftReview=null;draftPending=false;pendingRetry=null;retrySelected=false;clearTime();
    try{
      const rawPending=draftEnabled()?sessionStorage.getItem(draftPendingKey()):null;
      draftPending=!!rawPending;
      try{const saved=JSON.parse(rawPending);if(saved?.version===1&&typeof saved.id==='string'&&typeof saved.key==='string')pendingRetry=saved;}catch{}
      input.value=draftEnabled()?sessionStorage.getItem(draftKey())??'':'';
      if(input.value){
        const raw=sessionStorage.getItem(draftScopeKey());
        let saved=null;try{saved=JSON.parse(raw);}catch{}
        if(saved?.version===1&&saved.text===input.value&&typeof saved.project==='string'&&typeof saved.device==='string'&&Array.isArray(saved.criteria)&&saved.criteria.every(c=>typeof c==='string')&&typeof saved.hadRights==='boolean'&&Boolean(saved.project)===Boolean(saved.device)){
          options={...fresh(),...(saved.project?{project:saved.project,device:saved.device}:{}),acceptanceCriteria:saved.criteria};
          restoreTimeDraft(saved.timeDraft);
          if(saved.project||saved.criteria.length||saved.hadRights)draftReview={legacy:false,saved};
        }else draftReview={legacy:true};
      }
    }catch{input.value='';}
    scopeLabel();draftReviewNotice();draftPendingNotice();
  }
  updateProjectControls();
}
function clearConversationMemory(){
  exportAbort?.abort();
  historyGeneration++;archived=[];archivedTickets=[];historyRevision=0;archiveCursor=null;ticketCursor=null;archiveFilters=null;endPlanning('');
  document.getElementById('pm-history-output').replaceChildren();
  document.getElementById('pm-completions').replaceChildren();
}
function updateProjectControls(){
  const match=/^@([^\s]*)$/u.exec(input.value);
  const host=document.getElementById('pm-completions');
  host.replaceChildren();
  if(!match||!view||busy)return;
  const aliases=[...new Set(view.devices.flatMap(device=>device.ceiling.projects))]
    .filter(alias=>alias.startsWith(match[1])).slice(0,8);
  for(const alias of aliases){
    const button=document.createElement('button');
    button.type='button';button.textContent='@'+alias;
    button.onclick=()=>{input.value='@'+alias+' ';input.focus();saveDraft();controls();host.replaceChildren();};
    host.append(button);
  }
}

function pmTicketLink(id){
  const link=document.createElement('a');
  link.textContent=pmText('打开工单详情（新标签页）','Open ticket details (new tab)');
  link.href='/ticket?'+new URLSearchParams({id});
  link.target='_blank';link.rel='noopener';
  return link;
}

function setHistoryBusy(busy){
  historyBusy=busy;
  document.getElementById('pm-history-more').disabled=busy;
  document.getElementById('pm-history-tickets-more').disabled=busy;
}

async function readHistory(reset=false,kind='messages'){
  if(!usable()||(!reset&&historyBusy))return;
  const generation=++historyGeneration;
  const host=document.getElementById('pm-history-output');
  if(reset||!archiveFilters){
    const q=document.getElementById('pm-history-search').value.trim();
    const project=document.getElementById('pm-history-project').value.trim();
    const state=document.getElementById('pm-history-state').value;
    const device=document.getElementById('pm-history-device').value.trim();
    const date=document.getElementById('pm-history-from').value;
    const end=document.getElementById('pm-history-to').value;
    const start=date?new Date(date+'T00:00:00'):null;
    const next=end?new Date(end+'T00:00:00'):null;
    if(next)next.setDate(next.getDate()+1);
    archiveFilters={q,project,state,device,from:start?.getTime(),to:next?next.getTime()-1:Date.now()+1000};
  }
  const {q,project,state,device,from,to}=archiveFilters;
  const params=new URLSearchParams({q,project,state,device});
  if(from!=null)params.set('from',String(from));
  if(to!=null)params.set('to',String(to));
  if(!reset){
    if(kind==='messages'){
      if(archiveCursor==null)return;
      params.set('before',String(archiveCursor));params.set('tickets','0');
    }else{
      if(ticketCursor==null)return;
      params.set('ticketBeforeUpdated',String(ticketCursor.updatedAt));
      params.set('ticketBeforeId',ticketCursor.taskId);params.set('messages','0');
    }
  }
  setHistoryBusy(true);
  try{
    const response=await fetch('/api/pm/history?'+params,{headers:accountHeaders(),signal:AbortSignal.timeout(8000),cache:'no-store'});
    if(generation!==historyGeneration)return;
    if(response.status===401)return leave(pmText('登录已过期，请重新登录。','Sign in again to continue.'));
    if(!response.ok)throw Error();
    const data=await response.json();
    if(generation!==historyGeneration)return;
    if(reset||kind==='messages'){
      archived=reset?data.messages:archived.concat(data.messages);
      archiveCursor=data.before;
    }
    if(reset||kind==='tickets'){
      const rows=new Map((reset?[]:archivedTickets).map(ticket=>[ticket.taskId,ticket]));
      for(const ticket of data.tickets)rows.set(ticket.taskId,ticket);
      archivedTickets=[...rows.values()].sort((a,b)=>b.updatedAt-a.updatedAt||b.taskId.localeCompare(a.taskId));
      ticketCursor=data.ticketBefore;
    }
    if(reset)historyRevision=data.revision;
    const content=document.createDocumentFragment();
    for(const message of archived){
      const row=document.createElement('article');
      const time=document.createElement('time');time.dateTime=new Date(message.at).toISOString();time.textContent=new Date(message.at).toLocaleString();
      const text=document.createElement('p');text.textContent=message.text;
      row.append(time,text);if(message.taskId)row.append(pmTicketLink(message.taskId));content.append(row);
    }
    for(const ticket of archivedTickets){
      const row=document.createElement('p');
      if(ticket.state==='queued'&&!ticket.device){
        const label=document.createElement('label');
        const box=document.createElement('input');box.type='checkbox';box.value=ticket.taskId;
        box.setAttribute('data-pm-queued','');
        label.append(box,ticket.objective);row.append(label);
      }else row.append(ticket.objective);
      const time=document.createElement('time');time.dateTime=new Date(ticket.updatedAt).toISOString();time.textContent=new Date(ticket.updatedAt).toLocaleString();
      row.append(' · ',time,' · ',pmTicketLink(ticket.taskId));content.append(row);
    }
    host.replaceChildren(content);
    if(!host.childElementCount)host.textContent=pmText('没有匹配的对话或工单。','No matching messages or tickets.');
    document.getElementById('pm-history-more').hidden=archiveCursor==null;
    document.getElementById('pm-history-tickets-more').hidden=ticketCursor==null;
  }catch{if(generation===historyGeneration)host.textContent=pmText('历史读取失败，请重试。','Could not load history. Try again.');}
  finally{if(generation===historyGeneration)setHistoryBusy(false);}
}

stopButton().onclick=stopPlanning;
document.getElementById('pm-draft-pending-retry').onclick=()=>{if(!pendingRetry)return;retrySelected=true;warn(pmText('请核对原文、目标和权限后点发送；改动后的内容不能使用原编号。','Review the original text, target and permissions, then send. Changes cannot reuse the original ID.'));};
document.getElementById('pm-draft-pending-continue').onclick=()=>{retry=null;markDraftPending(false);};
document.getElementById('pm-draft').onchange=event=>{
  if(!event.target.checked&&globalThis.pmHandoff?.beforeDisable()===false){
    event.target.checked=true;return;
  }
  const mode=event.target.checked?'on':'off';
  try{
    sessionStorage.setItem(draftMode,mode);
    if(sessionStorage.getItem(draftMode)!==mode)throw Error('draft mode not saved');
    if(!event.target.checked&&draftOwner){
      if(globalThis.pmHandoff?.clearStoredText()===false)throw Error('handoff not cleared');
      sessionStorage.removeItem(draftKey());sessionStorage.removeItem(draftScopeKey());sessionStorage.removeItem(draftPendingKey());
    }else {saveDraft();if(draftPending)markDraftPending(true,pendingRetry);}
  }catch{
    event.target.checked=mode==='off';
    try{
      if(sessionStorage.getItem(draftMode)===mode)sessionStorage.setItem(draftMode,mode==='off'?'on':'off');
      event.target.checked=sessionStorage.getItem(draftMode)!=='off';
    }catch{}
    warn('未能确认草稿设置已保存或备份已清除，请检查浏览器存储。');
  }
};
document.getElementById('pm-history-form').onsubmit=event=>{event.preventDefault();void readHistory(true);};
document.getElementById('pm-history-more').onclick=()=>void readHistory(false,'messages');
document.getElementById('pm-history-tickets-more').onclick=()=>void readHistory(false,'tickets');
for(const id of ['search','project','state','device','from','to']){
  document.getElementById('pm-history-'+id).addEventListener('input',()=>{
    historyGeneration++;setHistoryBusy(false);archiveCursor=null;ticketCursor=null;archiveFilters=null;
    document.getElementById('pm-history-more').hidden=true;
    document.getElementById('pm-history-tickets-more').hidden=true;
    document.getElementById('pm-history-output').textContent=pmText('筛选条件已更改，请重新搜索。','Filters changed. Search again.');
  });
}
document.getElementById('pm-history-toggle').onclick=()=>{
  const dialog=document.getElementById('pm-history');
  dialog.showModal();void readHistory(true);
};
document.getElementById('pm-history-clear').onclick=()=>{
  const dialog=document.getElementById('pm-clear-history');
  dialog.showModal();
};
document.getElementById('pm-clear-history-confirm').onclick=async()=>{
  document.getElementById('pm-clear-history').close();
  try{
    const response=await fetch('/api/pm/history/clear',{method:'POST',headers:{...accountHeaders(),'content-type':'application/json'},
      body:'{"confirmed":true}',signal:AbortSignal.timeout(8000)});
    if(!response.ok)throw Error();
    await refresh();await readHistory(true);
  }catch{warn(pmText('无法清空对话。','Could not clear conversation.'));}
};

document.getElementById('pm-history-cancel-queued').onclick=()=>{
  const selected=[...document.querySelectorAll('[data-pm-queued]:checked')].map(input=>input.value);
  if(!selected.length){
    document.getElementById('pm-history-bulk-status').textContent=pmText('请先选择未派发工单。','Select unassigned tickets first.');
    return;
  }
  const dialog=document.getElementById('pm-cancel-queued');
  document.getElementById('pm-cancel-queued-body').textContent=pmText(
    `将取消 ${selected.length} 项尚未分配设备的工单。`,
    `Cancel ${selected.length} tickets that have no assigned device.`);
  const confirmed=document.getElementById('pm-cancel-queued-confirm');
  const expectedRevision=historyRevision;
  confirmed.onclick=async()=>{
    dialog.close();
    const status=document.getElementById('pm-history-bulk-status');
    try{
      const res=await fetch('/api/pm/tickets/cancel-queued',{method:'POST',headers:{...accountHeaders(),'content-type':'application/json'},
        body:JSON.stringify({taskIds:selected,expectedRevision,confirmed:true}),signal:AbortSignal.timeout(8000)});
      if(!res.ok)throw Error();
      await refresh();await readHistory(true);
      status.textContent=pmText('已取消选中的未派工单。','Cancelled the selected unassigned tickets.');
    }catch{status.textContent=pmText('工单可能已更新，请刷新并重新核对。','Tickets may have changed. Refresh and review them again.');}
  };
  dialog.showModal();
};

document.getElementById('pm-history-export').onclick=async event=>{
  const button=event.currentTarget;
  const status=document.getElementById('pm-history-export-status');
  const owner=account;
  const controller=new AbortController();
  exportAbort?.abort();
  exportAbort=controller;
  button.disabled=true;
  let before=null;
  const chunks=[];
  try{
    do{
      const url='/api/pm/history/export'+(before==null?'':'?'+new URLSearchParams({before:String(before)}));
      const response=await fetch(url,{headers:accountHeaders(),cache:'no-store',signal:controller.signal});
      if(account!==owner||controller.signal.aborted)return;
      if(response.status===401){leave(pmText('登录已过期，请重新登录。','Sign in again to continue.'));return;}
      if(!response.ok)throw Error();
      const page=await response.json();
      if(account!==owner||controller.signal.aborted)return;
      chunks.push(...page.messages.map(message=>JSON.stringify(message)+'\n'));
      before=page.before;
      status.textContent=pmText(`正在导出 · ${chunks.length} 条`,`Exporting · ${chunks.length} messages`);
    }while(before!=null);
    const href=URL.createObjectURL(new Blob(chunks,{type:'application/x-ndjson'}));
    const link=document.createElement('a');link.href=href;link.download='kiana-pm-history.ndjson';
    document.body.append(link);link.click();link.remove();
    setTimeout(()=>URL.revokeObjectURL(href),1000);
    status.textContent=pmText(`已导出 ${chunks.length} 条消息。`,`Exported ${chunks.length} messages.`);
  }catch{
    if(!controller.signal.aborted)status.textContent=pmText('导出未完成，请重试。','Export did not complete. Try again.');
  }finally{
    if(exportAbort===controller)exportAbort=null;
    button.disabled=false;
  }
};
