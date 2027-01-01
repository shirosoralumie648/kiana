'use strict';
const mobile=matchMedia('(max-width:825px)');
const input=$('#composer textarea');
const fresh=()=>({access:'read',network:false,acceptanceCriteria:[]});
let view=null, account='', deadline=0, sequence=0, timer, expiry, pending=null, busy=false;
let tab='active', mobileTab='chat', options=fresh(), ready=false, retry=null;
let socket, reconnect, reading=false, dirty=false, submissionAbort=null;
let composing=false;
let settingsRoute=false;
function unwatch(){
  clearTimeout(reconnect);
  if(socket){const current=socket;socket=null;current.close();}
}
function invalidate(){
  if(!view||document.hidden)return;
  if(busy||reading)dirty=true;
  else refresh();
}
function watch(){
  if(socket||!view||document.hidden)return;
  const url=new URL('/api/pm/watch',location.href);
  url.protocol=location.protocol==='https:'?'wss:':'ws:';
  let current;
  try{current=new WebSocket(url);}catch{return;}
  socket=current;
  current.onopen=()=>{if(socket===current)invalidate();};
  current.onmessage=e=>{
    if(socket===current&&e.data==='refresh')invalidate();
  };
  current.onclose=e=>{
    if(socket!==current)return;
    socket=null;
    if(e.code===4003)return leave(pmText("登录已失效，请重新登录。","Your session expired. Sign in again."));
    invalidate();
    reconnect=setTimeout(watch,5000);
  };
}
function warn(text=''){
  $('#notice').textContent=text;$('#notice').hidden=!text;
}
function connection(text,ok=false){
  $('#connection').textContent=text;
  $('#connection').classList.toggle('ready',ok);
}
function showDelivery(text,opts={}){
  const el=$('#delivery');
  el.replaceChildren();
  if(!text){el.hidden=true;return;}
  el.hidden=false;
  el.append(node('span',text));
  if(opts.retry){
    const retryButton=node('button',pmText('重试','Retry'),'action');
    retryButton.type='button';
    retryButton.onclick=()=>{el.hidden=true;send(opts.retry);};
    el.append(retryButton);
  }
  if(opts.refresh){
    const refreshButton=node('button',pmText('刷新','Refresh'),'action');
    refreshButton.type='button';
    refreshButton.onclick=()=>{el.hidden=true;refresh();};
    el.append(refreshButton);
  }
}
function reportDecisionFailure(action,result){
  if(result.status===409&&result.error==='device_offline')
    showDelivery(pmText("设备离线，提交结果未知，请在执行设备核对。","The device is offline; the result is unknown. Check the executor."),{refresh:true});
  else if(result.status===409)
    showDelivery(pmText("这项审批已变化或暂不可操作，请核对状态。","This approval changed or is unavailable. Check its status."),{refresh:true});
  else if(!result.status)
    showDelivery(pmText("提交结果未知，请刷新并在执行设备核对。","Submission status unknown. Refresh and check the executor."),{refresh:true});
  else showDelivery(pmText("未能提交这项决定。请刷新后核对。","Could not submit this decision. Refresh and review."),{refresh:true});
}
function controls(){
  $('#send').disabled=busy||!ready||!input.value.trim();
  $('#scope').disabled=busy;
  for(const button of document.querySelectorAll('#suggestions button'))button.disabled=busy;
  $('#pm-draft-pending-continue').disabled=busy;$('#pm-draft-pending-retry').disabled=busy;
  $('#auto-read').disabled=$('#planner').disabled=$('#project').disabled=busy;
  input.readOnly=busy;
  $('#mode').textContent=busy?pmText("正在提交…","Submitting…"):
    window.pmPlannerHint?.modeText?window.pmPlannerHint.modeText(view,pmText):
    view?.preferences.model?pmText("管家 · ","Assistant · ")+view.preferences.model:pmText("任务由你授权的设备执行","Work runs on your authorized devices");
}
function clearDecision(){
  pending=null;
  $('#decision').close();
  $('#review-body').replaceChildren();
  $('#confirm').disabled=true;
  $('#verify-status').hidden=true;
  $('#passkey-fallback').hidden=true;
}
function leave(reason,login=true){
  clearTimeout(timer);clearTimeout(expiry);sequence++;
  unwatch();reading=false;dirty=false;composing=false;
  clearDecision();submissionAbort?.abort();
  reminderReset();chatReset();clearConversationMemory();clearCriteriaDrafts();clearGrace(account);showDelivery('');draftOwner='';busy=false;account='';view=null;ready=false;deadline=0;retry=null;
  for(const d of document.querySelectorAll('dialog'))d.close();
  globalThis.pmHandoff?.reset();
  for(const id of ['messages','briefs','project','target','planner'])$('#'+id).replaceChildren();
  input.value=$('#criteria').value='';clearTime(); options=fresh();draftReview=null;draftPending=false;pendingRetry=null;retrySelected=false;draftReviewNotice();draftPendingNotice();scopeLabel();
  $('main').hidden=$('#pm-tabs').hidden=$('#settings').hidden=true;
  document.dispatchEvent(new CustomEvent('console-approvals',{detail:null}));
  $('#access').hidden=false;$('#login').hidden=!login;$('#retry').hidden=login;
  $('#reason').textContent=reason;
  connection(login?pmText("未登录","Signed out"):pmText("离线","Offline"));
  warn(); controls();
}
function usable(){
  if(account&&Date.now()>=deadline)leave(pmText("登录已超时，请重新登录。","Your session expired. Sign in again."));
  return !!account;
}
function showTab(name){
  if(!view||!Object.hasOwn(tabs,name))return;
  if(mobile.matches&&mobileTab==='chat'&&name!=='chat')chatHide();
  const returning=mobile.matches&&mobileTab!=='chat'&&name==='chat';
  mobileTab=name;
  if(name!=='chat')tab=name;
  $('#briefs').replaceChildren();renderCards();
  if(returning)chatShow();
}
function openLink(){
  if(!view||!location.hash)return;
  if(location.hash==='#settings'){
    settingsRoute=true;
    openSettings({focusNotifications:true});
    return;
  }
  if(settingsRoute){$('#preferences').close();settingsRoute=false;}
  showTab(location.hash.slice(1));
}
function accountHeaders(){
  return account?{'X-Kiana-Account':account}:{};
}
function retain(next){
  const first=!view;
  const updated=first||view.revision!==next.revision;
  const changed=updated||JSON.stringify(view.devices)!==JSON.stringify(next.devices);
  view=next;ready=true;
  reminderSync();
  setupComposer(account);
  globalThis.pmHandoff?.refreshSoon();
  document.dispatchEvent(new CustomEvent("console-approvals",{detail:next}));
  $('#access').hidden=true;
  $('#pm-setup').hidden=next.devices.some(d=>d.online && d.ceiling.projects.length)
    || next.tickets.some(t=>t.state==='accepted'||t.state==='accepted_manual');
  $('#pm-setup a').textContent=pmText('配置第一台执行设备','Set up your first executor');
  window.pmPlannerHint?.sync(next,account);
  $('main').hidden=$('#pm-tabs').hidden=$('#settings').hidden=false;
  connection(pmText("已同步","Connected"),true);
  if(pending?.approvalCard&&approvalState(pending.approvalCard,next,Date.now())!=='active'){
    clearDecision();
    warn(pmText("这项审批已变化或暂不可操作，请核对状态。","This approval changed or is unavailable. Check its status."));
  }else if(pending?.task&&!currentTask()){
    clearDecision();
    warn(pmText("这项请求已更新，请重新核对。","This request changed. Review it again."));
  }
  if(updated)renderChat();
  if(changed)renderCards();
  if(first){openLink();watch();}
  controls();
}
async function refresh(request=null){
  if(!request&&busy){dirty=true;return {ok:false,status:0};}
  clearTimeout(timer);
  const turn=++sequence;
  reading=true;
  const header=accountHeaders();
  if(request){
    header['content-type']='application/json';
    const handoff=request.action.type==='message'&&globalThis.pmHandoff?.requestHeader();
    if(handoff)header['X-Kiana-Draft-Handoff']=handoff;
    busy=true;controls();warn();
  }
  const controller=request?.action.type==='message'?new AbortController():null;
  if(controller)submissionAbort=controller;
  const timeout=AbortSignal.timeout(request?60000:8000);
  const aborted=()=>controller?.abort();
  if(controller)timeout.addEventListener('abort',aborted,{once:true});
  try{
    const reply=await fetch('/api/pm',{method:request?'POST':'GET',headers:header,
      cache:'no-store',redirect:'error',signal:controller?.signal??timeout,
      body:request?JSON.stringify(request):undefined});
    if(turn!==sequence)return {ok:false,status:0};
    if(reply.status===401||reply.status===403){
      leave(account?pmText("登录已失效，请重新登录。","Your session expired. Sign in again."):pmText("登录后继续你的对话，查看工单和审批。","Sign in to continue the conversation and review tickets or approvals."));
      return {ok:false,status:reply.status};
    }
    if(!reply.ok){
      let error='';
      try{error=(await reply.json())?.error||'';}catch{}
      if(!request){ready=false;clearDecision();connection(pmText("正在重连","Reconnecting"));}
      if(!view)leave(pmText("暂时无法打开工作台。","Workspace unavailable."),false);
      else if(reply.status===409&&!(request?.action?.type==='decide'&&error))warn(pmText("请求已变化、处理完毕或设备已离线，请刷新后核对。","The request changed, is complete, or the device is offline. Refresh and review it again."));
      else if(reply.status===429){
        const window=reply.headers.get('X-Kiana-Quota-Notice');
        const raw=reply.headers.get('X-Kiana-Quota-Reset-At');
        const reset=raw&&/^\d{13}$/u.test(raw)?new Date(Number(raw)).toISOString():'';
        const label={five_hour:'5 小时',weekly:'每周',monthly:'每月'}[window];
        warn(label&&reset?`${label}额度已用完，${reset} UTC 恢复。也可改用自有渠道。`:
          pmText("本次请求已达额度限制，请稍后再试。","Quota reached. Try again later."));
      }
      else if(reply.status===400)warn(pmText("请检查项目、权限、字数和验收条件。","Check the project, permissions, length and acceptance criteria."));
      else warn(pmText("无法完成请求，请先查看清单和管家模型设置。","Request failed. Check the work list and planning model."));
      return {ok:false,status:reply.status,error};
    }
    const next=await reply.json();
    if(turn!==sequence)return {ok:false,status:0};
    const owner=reply.headers.get('X-Kiana-Account'), end=Number(reply.headers.get('X-Kiana-Expires'));
    if(!owner||(account&&owner!==account)||!Number.isFinite(end)||end<=Date.now()){
      leave('登录已超时或账号已变更，请重新登录。');
      return {ok:false,status:reply.status};
    }
    if(deadline!==end){
      clearTimeout(expiry);deadline=end;
      expiry=setTimeout(()=>leave(pmText("登录已超时，请重新登录。","Your session expired. Sign in again.")),Math.max(0,end-Date.now()));
    }
    account=owner;
    retain(next);
    const quota=reply.headers.get('X-Kiana-Quota-Notice')?.split(',')?.filter(code=>/^(five_hour|weekly|monthly)-(75|90)$/u.test(code));
    if(quota?.length)warn(pmText('托管模型额度接近上限，可在用量页查看。','Hosted quota is nearing its limit. See Usage.'));
    return {ok:true,status:reply.status,snapshot:next};
  }catch{
    if(turn!==sequence||controller?.signal.aborted&&!planning)return {ok:false,status:0};
    if(!view)leave(pmText("连接失败，请检查网络。","Connection failed. Check your network."),false);
    else{
      ready=false;clearDecision();connection(pmText("正在重连","Reconnecting"));
      if(request)warn('未收到确认。先查看工单，原样重试会沿用本次请求的编号。');
    }
    return {ok:false,status:0};
  }finally{
    if(controller){timeout.removeEventListener('abort',aborted);if(submissionAbort===controller)submissionAbort=null;}
    if(turn===sequence){
      busy=false;reading=false;controls();
      const delay=dirty?0:!ready?1600:socket&&socket.readyState===1?30000:750;
      dirty=false;
      if(view&&!document.hidden)timer=setTimeout(()=>refresh(),delay);
    }
  }
}
function actionKey(value){
  if(Array.isArray(value))return '['+value.map(actionKey).join(',')+']';
  if(value&&typeof value==='object')return '{'+Object.keys(value).sort().map(k=>JSON.stringify(k)+':'+actionKey(value[k])).join(',')+'}';
  return JSON.stringify(value);
}
async function send(action){
  if(!usable()||busy||!ready)return false;
  if(action.type==='message'&&globalThis.pmHandoff?.busy()){
    globalThis.warn?.(pmText('请先展开草稿交接，刷新并核对领取、撤销或发送状态。','Open draft handoff, refresh and check whether the draft was picked up, revoked or sent.'));
    return false;
  }
  const key=actionKey(action);
  const isRetry=retry?.key===key;
  const id=isRetry?retry.id:crypto.randomUUID();
  retry={key,id};
  if(action.type==='message'){markDraftPending(true,{version:1,id,key});chatLatest();startPlanning(id,action.text,isRetry);}
  const currentPlanning=action.type==='message'?planning:null;
  const result=await refresh({id,action});
  if(action.type==='message'&&result.ok)markDraftPending(false);
  if(!result.ok){
    if(currentPlanning&&planning===currentPlanning)endPlanning(pmText('尚未确认提交。','Submission not confirmed.'));
    if(action.type==='decide')reportDecisionFailure(action,result);
    return false;
  }
  if(currentPlanning&&planning===currentPlanning){
    const created=view.tickets.filter(ticket=>ticket.taskId.startsWith('pm-'+id+'-'));
    endPlanning(created.some(waiting)?pmText(`已拆成 ${created.length} 项，等待确认。`,`${created.length} tasks ready for confirmation.`):
      created.length?pmText(`已建立 ${created.length} 项工单。`,`Created ${created.length} tasks.`):pmText('已收到回复。','Reply received.'));
  }
  retry=null;
  if(action.type==='decide'){
    showDelivery(pmText("决定已提交，设备处理结果尚未确认。","Decision submitted; the executor result is not confirmed."));
  }
  if(action.type==='message'){
    globalThis.pmHandoff?.submitted(id);
    input.value='';clearTime();saveDraft();options=fresh();scopeLabel();controls();
    showTab('chat');
    if(view.tickets.some(t=>t.taskId.startsWith('pm-'+id+'-')&&waiting(t)))showTab('needs');
  }
  return true;
}
function currentTask(){
  const latest=view?.tickets.find(t=>t.taskId===pending.task.taskId);
  return JSON.stringify(latest)===JSON.stringify(pending.task);
}
function reviewed(){
  if(pending?.deny)return;
  const body=$('#review-body');
  if(body.scrollTop+body.clientHeight>=body.scrollHeight-2){
    $('#confirm').disabled=false;
    $('#scroll-tip').hidden=true;
  }
}
function buildDenyPanel(body, action){
  const wrap=node('div',undefined,'deny-panel');
  wrap.append(node('strong',pmText("常用理由","Common reasons")));
  const chips=node('div',undefined,'reason-chips');
  const area=node('textarea');
  area.rows=3; area.className='deny-reason';
  area.placeholder=pmText("写一句拒绝理由（必填，最多 512 字节）","Write a reason (required, up to 512 bytes)");
  area.setAttribute('aria-label',pmText("拒绝理由","Deny reason"));
  const hint=node('p',undefined,'muted reason-hint');
  const sync=()=>{
    action.reason=area.value;
    const ok=reasonOk(area.value);
    $('#confirm').disabled=!ok;
    hint.textContent=ok?'':pmText("请填写 1–512 字节的拒绝理由，不要包含控制字符或疑似凭据。","Enter 1–512 bytes without control characters or apparent credentials.");
  };
  for(const reason of denyReasons()){
    const chip=node('button',reason,'reason-chip');
    chip.type='button';
    chip.onclick=()=>{area.value=reason;sync();area.focus();};
    chips.append(chip);
  }
  area.oninput=sync;
  wrap.append(chips,area,hint);
  body.append(wrap);
  action.reason=action.reason||'';
  sync();
}
function review(task,action,label,details,opts={}){
  if(!usable()||busy||!ready)return;
  pending={task,action,...opts};
  $('#review-title').textContent=opts.deny?pmText("拒绝并说明","Deny with a reason"):pmText("核对操作","Review action");
  $('#confirm').textContent=opts.deny?pmText("确认拒绝","Confirm deny"):pmText("确认","Confirm ")+label;
  $('#verify-status').hidden=true;
  $('#passkey-fallback').hidden=true;
  const body=$('#review-body');
  body.replaceChildren(...details);
  if(opts.deny)buildDenyPanel(body,action);
  if(opts.highRisk){
    $('#confirm').disabled=true;
    $('#scroll-tip').hidden=false;
  }else{
    $('#confirm').disabled=!!opts.deny;
    $('#scroll-tip').hidden=true;
  }
  $('#decision').showModal();
  body.scrollTop=0;
  if(opts.highRisk)reviewed();
}
$('#review-body').onscroll=reviewed;
$('#back').onclick=clearDecision;
$('#decision').oncancel=clearDecision;
$('#confirm').onclick=async()=>{
  if(!pending||!usable()||busy)return;
  const p=pending;
  if(p.task&&!currentTask()){clearDecision();return warn(pmText("工单已更新，请重新核对。","The ticket changed. Review it again."));}
  if(p.approvalCard&&approvalState(p.approvalCard,view,Date.now())!=='active'){clearDecision();return warn(pmText("这项审批已变化或暂不可操作，请核对状态。","This approval changed or is unavailable. Check its status."));}
  if(p.deny){
    if(!reasonOk(p.action.reason||''))return;
    clearDecision();send(p.action);return;
  }
  if(p.approve&&p.approvalCard&&needsBiometric(p.task,p.approvalCard)&&!withinGrace(account)){
    $('#confirm').disabled=true;
    const result=await verifyApproval(account);
    if(pending!==p)return;
    if(!result.ok){
      if(result.reason==='cancelled'){
        $('#verify-status').textContent=pmText("未完成验证，未发送。可重试或返回。","Verification not completed; nothing was sent. Try again or go back.");
        $('#verify-status').hidden=false;
        $('#confirm').disabled=false;
      }else{
        $('#verify-status').hidden=true;
        $('#passkey-fallback').hidden=false;
        $('#confirm').disabled=true;
      }
      return;
    }
  }
  clearDecision();
  send(p.action);
};
let timeDraftZone='';
function timeDraft(){return {start:$('#pm-earliest').value,end:$('#pm-deadline').value,timezone:timeDraftZone||Intl.DateTimeFormat().resolvedOptions().timeZone||''};}
function restoreTimeDraft(saved){
  if(!saved||typeof saved.start!=='string'||typeof saved.end!=='string'||typeof saved.timezone!=='string')return;
  $('#pm-earliest').value=saved.start;$('#pm-deadline').value=saved.end;timeDraftZone=saved.timezone;
  $('#pm-time-options').open=!!(saved.start||saved.end);
}
function clearTime(){
  $('#pm-earliest').value=$('#pm-deadline').value='';
  $('#pm-time-options').open=false;timeDraftZone='';
}
function selectedTime(){
  const start=$('#pm-earliest').value, end=$('#pm-deadline').value;
  if(!start&&!end)return null;
  const timezone=Intl.DateTimeFormat().resolvedOptions().timeZone;
  if(timeDraftZone&&timeDraftZone!==timezone)throw new Error(pmText('本机时区已改变，请清空两项后重新选择时间。','Your time zone changed. Clear both fields and choose the times again.'));
  return parseTimeValues(start,end,timezone);
}
function parseTimeValues(start,end,timezone){
  if(!timezone)throw new Error(pmText('无法确定本机时区，请检查系统时区。','Cannot determine your time zone; check system settings.'));
  const parse=value=>{
    if(!value)return null;
    const date=new Date(value);
    const pad=n=>String(n).padStart(2,'0');
    const local=[date.getFullYear(),pad(date.getMonth()+1),pad(date.getDate())].join('-')+'T'+pad(date.getHours())+':'+pad(date.getMinutes());
    if(!Number.isFinite(date.getTime())||local!==value)throw new Error(pmText('时间无效或因夏令时不存在，请重新选择。','Invalid or nonexistent local time. Choose another time.'));
    return date.getTime();
  };
  const earliestStart=parse(start),deadline=parse(end);
  if(deadline!==null&&deadline<=Date.now())throw new Error(pmText('交付截止时间必须在未来。','The delivery deadline must be in the future.'));
  if(earliestStart!==null&&deadline!==null&&earliestStart>=deadline)throw new Error(pmText('最早开始时间必须早于交付截止时间。','Earliest start must be before the deadline.'));
  return {earliestStart,deadline,timezone};
}
for(const id of ['pm-earliest','pm-deadline'])$('#'+id).oninput=()=>{if(!timeDraftZone||(!$('#pm-earliest').value&&!$('#pm-deadline').value))timeDraftZone=Intl.DateTimeFormat().resolvedOptions().timeZone||'';saveDraft();};
$('#pm-time-zone').textContent=pmText('时间按本机时区填写：','Times use your device time zone: ')+(Intl.DateTimeFormat().resolvedOptions().timeZone||pmText('无法确定','unknown'));
$('#composer').onsubmit=e=>{
  e.preventDefault();
  const text=input.value.trim();
  if(!text||busy)return;
  if(draftPending&&!retrySelected)return warn(pmText('上次提交未确认，请先核对工单并选择处理方式。','The previous submission is unconfirmed. Check tickets and choose how to proceed.'));
  if(globalThis.pmHandoff?.requestHeader()&&(!options.project||!options.device))return warn(pmText('请在派工选项中选择项目和设备并核对权限。','Choose a project and device in dispatch settings and review the permissions.'));
  if(draftReview){draftReviewNotice();return warn(pmText('请先打开派工选项并核对恢复的草稿范围。','Review the restored draft scope before sending.'));}
  if(options.device&&!view?.devices.some(d=>d.id===options.device&&d.online&&d.ceiling.projects.includes(options.project)))return warn(pmText('所选设备或项目不可用，请重新核对范围。','The selected device or project is unavailable. Review the scope.'));
  if(new TextEncoder().encode(text).length>4096)return warn('消息超过 4096 字节，请缩短后发送。');
  const action={type:'message',text,...options};
  try {const time=selectedTime();if(time)action.time=time;}catch(error){return warn(error.message);}
  if(draftPending){
    if(!pendingRetry||actionKey(action)!==pendingRetry.key)return warn(pmText('正文、目标或权限与原请求不同，不能重试；请改回原内容或选择新请求。','The text, target or permissions differ from the original. Restore them or choose a new request.'));
    retry={key:pendingRetry.key,id:pendingRetry.id};
  }
  if(action.access==='read'&&!action.time)send(action);
  else review(null,action,action.time?pmText("提交时间要求","Submit time requirements"):pmText("派工","Dispatch"),contract({...action,objective:text,project:action.project||pmText("自动选择","Automatic")}));
};
input.oninput=()=>{saveDraft();controls();updateProjectControls();};
input.addEventListener('compositionstart',()=>{composing=true;});
input.addEventListener('compositionend',()=>{composing=false;});
input.onkeydown=e=>{
  if(e.key==='ArrowUp'&&!input.value&&!busy){
    const latest=view?.conversation.findLast(message=>message.role==='user');
    if(latest){e.preventDefault();input.value=latest.text;saveDraft();controls();return;}
  }
  if(e.key==='Enter'&&!e.shiftKey&&!e.isComposing&&e.keyCode!==229&&!mobile.matches){
    e.preventDefault();$('#composer').requestSubmit();
  }
};
for(const item of document.querySelectorAll('#suggestions button')){
  // Keep the textarea focused while an IME owns the unfinished composition.
  item.addEventListener('pointerdown',event=>{if(composing)event.preventDefault();});
  item.onclick=()=>{
    if(busy)return;
    if(composing||input.value){
      warn(pmText('输入框已有草稿或正在输入，请先处理当前内容。','The composer has a draft or an active composition. Finish it before choosing a suggestion.'));
      return;
    }
    input.value=item.textContent;input.focus();saveDraft();controls();
  };
}
for(const item of document.querySelectorAll('[data-tab]'))item.onclick=()=>showTab(item.dataset.tab);
mobile.onchange=()=>{
  if(!view)return;
  if(mobile.matches&&mobileTab!=='chat')chatHide();
  renderCards();
  if(!mobile.matches&&(chatDeferred||chatBookmark))chatShow();
};
window.addEventListener('hashchange',openLink);
if('serviceWorker' in navigator){
  navigator.serviceWorker.addEventListener('message',event=>{
    if(event.data?.type!=='work-notification-settings')return;
    if(location.hash!=='#settings')location.hash='#settings';
    else if(view){settingsRoute=true;openSettings({focusNotifications:true});}
  });
}

function draftReviewNotice(){
  const el=$('#pm-draft-review');
  el.hidden=!draftReview;
  el.textContent=draftReview?.legacy?pmText('旧草稿的项目、设备和验收条件未恢复。若曾发送且未收到回执，请先检查工单。打开派工选项，选择项目与设备并核对条件。','The old draft did not restore its project, device or criteria. Select a project and device and review the criteria.'):
    pmText('已恢复上次项目、设备和验收条件，请打开派工选项核对。写入、执行和联网授权未恢复。','Review the restored project, device and criteria in dispatch options. Write, execute and network permissions were not restored.');
}
function scopeLabel(){
  const device=view?.devices.find(d=>d.id===options.device);
  const selected=options.project?options.project+' · '+(device?.name||pmText("离线","Offline")):pmText("自动选择","Automatic");
  $('#scope').textContent=selected+' · '+rights(options)+(options.acceptanceCriteria.length?' · '+options.acceptanceCriteria.length+' 项验收':'');
}
$('#scope').onclick=()=>{
  if(!usable())return;
  const target=$('#target');
  target.replaceChildren(new Option(pmText("自动选择","Automatic"),''));
  for(const device of view.devices.filter(d=>d.online)){
    for(const project of device.ceiling.projects){
      const choice=new Option(project+' · '+device.name+' · '+device.id.slice(0,8),JSON.stringify({project,device:device.id}));
      target.add(choice);
      choice.selected=options.project===project&&options.device===device.id;
    }
  }
  if(options.device&&!target.value){
    target.add(new Option(options.project+' · 设备已离线',JSON.stringify({project:options.project,device:options.device}),true,true));
  }
  $('#permission').value=options.network?'network':options.access;
  $('#criteria').value=options.acceptanceCriteria.join('\n');
  $('#options').returnValue='';$('#options').showModal();
};
$('#options').onclose=()=>{
  const result=$('#options').returnValue;
  if(!view||!result)return;
  if(result==='reset'){options=fresh();if(draftReview?.legacy){draftReviewNotice();scopeLabel();return;}draftReview=null;}
  if(result==='ok'){
    const raw=$('#permission').value;
    if(draftReview?.legacy&&!$('#target').value){draftReviewNotice();return warn(pmText('旧草稿请先选择项目与设备。','Select a project and device for the old draft.'));}
    options={...JSON.parse($('#target').value||'{}'),access:raw==='network'?'execute':raw,
      network:raw==='network',acceptanceCriteria:$('#criteria').value.split('\n').map(v=>v.trim()).filter(Boolean)};
    draftReview=null;
  }
  draftReviewNotice();saveDraft();scopeLabel();
};
function preferenceList(el,labels,current,fallback){
  el.replaceChildren(new Option(fallback,''));
  const items=new Map(labels);
  if(current&&!items.has(current))items.set(current,current+' · 当前不可用');
  for(const [id,label] of items)el.add(new Option(label,id));
  el.value=current||'';
}
function plannerFallback(){
  return !view?.preferences.model&&view?.plannerAvailable===true&&view.effectiveModel
    ?pmText("部署默认 · ","Deployment default · ")+view.effectiveModel
    :pmText("关闭模型规划","Disable planning model");
}
function focusNotificationSettings(){
  const status=$('#push-state');
  status.focus({preventScroll:true});
  status.scrollIntoView({block:'center'});
}
async function openSettings(options={}){
  if(!usable())return;
  if($('#preferences').open){
    if(options.focusNotifications)focusNotificationSettings();
    return;
  }
  const logged=account;
  const projects=view.devices.flatMap(d=>d.ceiling.projects.map(p=>[p,p]));
  preferenceList($('#project'),projects,view.preferences.project,pmText("根据消息选择","Choose from message"));
  preferenceList($('#planner'),[],view.preferences.model,plannerFallback());
  $('#auto-read').value=view.preferences.autoRead?'on':'off';
  $('#approval-grace').value=String(graceMinutes());
  passkeyAvailable().then(ok=>{
    if(account===logged)$('#passkey-state').textContent=ok?
      pmText("这台设备支持指纹、面容或设备密码确认。","This device supports fingerprint, face or device password confirmation."):
      pmText("这台设备不支持通行密钥，请在支持的设备上重新登录后再批准，或回到执行设备处理。","This device does not support passkeys. Sign in again on a supported device to approve, or handle it on the executor device.");
  });
  $('#preferences').showModal();
  if(options.focusNotifications)focusNotificationSettings();
  pushSettings();
  try{
    const {models}=await (await fetch('/api/models/providers/kiana?types=chat')).json();
    if(account===logged)preferenceList($('#planner'),models.filter(m=>m.structuredOutput===true).map(m=>[m.id,m.name]),view.preferences.model,plannerFallback());
  }catch{ /* Allow disabling a model even if discovery is unavailable. */ }
}
$('#settings').onclick=openSettings;
for(const [selector,field,type] of [['#project','project','preferences'],['#planner','model','model']]){
  const el=$(selector);
  el.onchange=async()=>{
    const before=view.preferences[field];
    if(!await send({type,[field]:el.value||null})){
      el.value=before||'';$('#preferences').close();
    }
  };
}
$('#planner-off').onclick=async()=>{
  if(view?.preferences.model===null&&view?.preferences.modelDisabled)return;
  if(!await send({type:'model',model:null}))$('#preferences').close();
};
$('#auto-read').onchange=async()=>{
  const el=$('#auto-read'),before=view.preferences.autoRead;
  if(!await send({type:'auto_read',enabled:el.value==='on'})){
    el.value=before?'on':'off';
    $('#preferences').close();
  }
};
$('#approval-grace').onchange=()=>{setGraceMinutes(Number($('#approval-grace').value));};
$('#close').onclick=()=>$('#preferences').close();
$('#logout').onclick=async()=>{
  const was=account;
  $('#logout').disabled=true;
  try{
    const reply=await fetch('/api/auth/logout',{method:'POST',headers:accountHeaders(),redirect:'error',signal:AbortSignal.timeout(8000)});
    if(reply.ok||reply.status===401){markDraftPending(false);leave(pmText("已退出登录。","Signed out."));}
    else throw new Error();
  }catch{
    if(account===was){
      $('#preferences').close();warn('未能退出登录，请检查网络后重试。');
    }
  }finally{$('#logout').disabled=false;}
};
$('#retry').onclick=()=>refresh();
document.addEventListener('visibilitychange',()=>{
  if(document.hidden){clearTimeout(timer);unwatch();}
  else if(usable()){watch();invalidate();}
});
window.addEventListener('pagehide',()=>leave(pmText("请重新登录。","Sign in again.")));
window.addEventListener('pageshow',e=>{if(e.persisted)refresh();});
window.addEventListener('online',()=>{
  if(!usable())return;
  refresh();
  if(retry){
    let action=null;
    try{action=JSON.parse(retry.key);}catch{}
    if(action?.type==='decide')
      showDelivery(pmText("网络已恢复。核对状态后再决定是否重试。","Network is back. Check the state before retrying."),{retry:action});
  }
});
document.addEventListener('DOMContentLoaded',()=>{greet();void refresh();},{once:true});

$('#pm-new-messages').onclick=chatLatest;
$('#scroll').addEventListener('scroll',()=>{
  if(chatUnread&&chatAtEnd()){chatUnread=false;chatNotice();}
});
