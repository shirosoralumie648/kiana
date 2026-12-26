'use strict';
const mobile=matchMedia('(max-width:825px)');
const input=$('#composer textarea');
const fresh=()=>({access:'read',network:false,acceptanceCriteria:[]});
let view=null, account='', deadline=0, sequence=0, timer, expiry, pending=null, busy=false;
let tab='active', mobileTab='chat', options=fresh(), ready=false, retry=null;
let socket, reconnect, reading=false, dirty=false, submissionAbort=null;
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
function controls(){
  $('#send').disabled=busy||!ready||!input.value.trim();
  $('#scope').disabled=busy;
  $('#auto-read').disabled=$('#planner').disabled=$('#project').disabled=busy;
  input.readOnly=busy;
  $('#mode').textContent=busy?pmText("正在提交…","Submitting…"):view?.preferences.model?
    pmText("管家 · ","Assistant · ")+view.preferences.model:pmText("任务由你授权的设备执行","Work runs on your authorized devices");
}
function clearDecision(){
  pending=null;
  $('#decision').close();
  $('#review-body').replaceChildren();
  $('#confirm').disabled=true;
}
function leave(reason,login=true){
  clearTimeout(timer);clearTimeout(expiry);sequence++;
  unwatch();reading=false;dirty=false;
  clearDecision();submissionAbort?.abort();
  clearConversationMemory();clearCriteriaDrafts();draftOwner='';busy=false;account='';view=null;ready=false;deadline=0;retry=null;
  for(const d of document.querySelectorAll('dialog'))d.close();
  for(const id of ['messages','briefs','project','target','planner'])$('#'+id).replaceChildren();
  input.value=$('#criteria').value=''; options=fresh();scopeLabel();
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
  mobileTab=name;
  if(name!=='chat')tab=name;
  $('#briefs').replaceChildren();renderCards();
  if(name==='chat')$('#scroll').scrollTop=$('#scroll').scrollHeight;
}
function openLink(){
  if(view&&location.hash)showTab(location.hash.slice(1));
}
function accountHeaders(){
  return account?{'X-Kiana-Account':account}:{};
}
function retain(next){
  const first=!view;
  const updated=first||view.revision!==next.revision;
  const changed=updated||JSON.stringify(view.devices)!==JSON.stringify(next.devices);
  view=next;ready=true;
  setupComposer(account);
  document.dispatchEvent(new CustomEvent("console-approvals",{detail:next}));
  $('#access').hidden=true;
  $('#pm-setup').hidden=next.devices.some(d=>d.online && d.ceiling.projects.length)
    || next.tickets.some(t=>t.state==='accepted'||t.state==='accepted_manual');
  $('#pm-setup a').textContent=pmText('配置第一台执行设备','Set up your first executor');
  $('main').hidden=$('#pm-tabs').hidden=$('#settings').hidden=false;
  connection(pmText("已同步","Connected"),true);
  if(pending?.task&&!currentTask()){
    clearDecision();
    warn(pmText("这项请求已更新，请重新核对。","This request changed. Review it again."));
  }
  if(updated)renderChat();
  if(changed)renderCards();
  if(first){openLink();watch();}
  controls();
}
async function refresh(request=null){
  clearTimeout(timer);
  const turn=++sequence;
  reading=true;
  const header=accountHeaders();
  if(request){header['content-type']='application/json';busy=true;controls();warn();}
  const controller=request?.action.type==='message'?new AbortController():null;
  if(controller)submissionAbort=controller;
  const timeout=AbortSignal.timeout(request?60000:8000);
  const aborted=()=>controller?.abort();
  if(controller)timeout.addEventListener('abort',aborted,{once:true});
  try{
    const reply=await fetch('/api/pm',{method:request?'POST':'GET',headers:header,
      cache:'no-store',redirect:'error',signal:controller?.signal??timeout,
      body:request?JSON.stringify(request):undefined});
    if(turn!==sequence)return false;
    if(reply.status===401||reply.status===403){
      leave(account?pmText("登录已失效，请重新登录。","Your session expired. Sign in again."):pmText("登录后继续你的对话，查看工单和审批。","Sign in to continue the conversation and review tickets or approvals."));
      return false;
    }
    if(!reply.ok){
      if(!request){ready=false;clearDecision();connection(pmText("正在重连","Reconnecting"));}
      if(!view)leave(pmText("暂时无法打开工作台。","Workspace unavailable."),false);
      else if(reply.status===409)warn(pmText("请求已变化、处理完毕或设备已离线，请刷新后核对。","The request changed, is complete, or the device is offline. Refresh and review it again."));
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
      return false;
    }
    const next=await reply.json();
    if(turn!==sequence)return false;
    const owner=reply.headers.get('X-Kiana-Account'), end=Number(reply.headers.get('X-Kiana-Expires'));
    if(!owner||(account&&owner!==account)||!Number.isFinite(end)||end<=Date.now()){
      leave('登录已超时或账号已变更，请重新登录。');
      return false;
    }
    if(deadline!==end){
      clearTimeout(expiry);deadline=end;
      expiry=setTimeout(()=>leave(pmText("登录已超时，请重新登录。","Your session expired. Sign in again.")),Math.max(0,end-Date.now()));
    }
    account=owner;
    retain(next);
    const quota=reply.headers.get('X-Kiana-Quota-Notice')?.split(',')?.filter(code=>/^(five_hour|weekly|monthly)-(75|90)$/u.test(code));
    if(quota?.length)warn(pmText('托管模型额度接近上限，可在用量页查看。','Hosted quota is nearing its limit. See Usage.'));
    return true;
  }catch{
    if(turn!==sequence||controller?.signal.aborted&&!planning)return false;
    if(!view)leave(pmText("连接失败，请检查网络。","Connection failed. Check your network."),false);
    else{
      ready=false;clearDecision();connection(pmText("正在重连","Reconnecting"));
      if(request)warn('未收到确认。先查看工单，原样重试会沿用本次请求的编号。');
    }
    return false;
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
async function send(action){
  if(!usable()||busy||!ready)return false;
  const key=JSON.stringify(action);
  const id=retry?.key===key?retry.id:crypto.randomUUID();
  retry={key,id};
  if(action.type==='message')startPlanning(id,action.text);
  const ok=await refresh({id,action});
  if(!ok){
    if(planning?.id===id)endPlanning(pmText('尚未确认提交。','Submission not confirmed.'));
    return false;
  }
  if(action.type==='message'&&planning?.id===id){
    const created=view.tickets.filter(ticket=>ticket.taskId.startsWith('pm-'+id+'-'));
    endPlanning(created.some(waiting)?pmText(`已拆成 ${created.length} 项，等待确认。`,`${created.length} tasks ready for confirmation.`):
      created.length?pmText(`已建立 ${created.length} 项工单。`,`Created ${created.length} tasks.`):pmText('已收到回复。','Reply received.'));
  }
  retry=null;
  if(action.type==='message'){
    input.value='';saveDraft();options=fresh();scopeLabel();controls();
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
  const body=$('#review-body');
  if(body.scrollTop+body.clientHeight>=body.scrollHeight-2){
    $('#confirm').disabled=false;
    $('#scroll-tip').hidden=true;
  }
}
function review(task,action,label,details){
  if(!usable()||busy||!ready)return;
  pending={task,action};
  $('#confirm').disabled=true;
  $('#scroll-tip').hidden=false;
  $('#review-title').textContent=pmText("核对操作","Review action");
  $('#confirm').textContent=pmText("确认","Confirm ")+label;
  const body=$('#review-body');
  body.replaceChildren(...details);
  $('#decision').showModal();
  body.scrollTop=0;reviewed();
}
$('#review-body').onscroll=reviewed;
$('#back').onclick=clearDecision;
$('#decision').oncancel=clearDecision;
$('#confirm').onclick=()=>{
  if(!pending||!usable())return;
  const valid=!pending.task||currentTask(), action=pending.action;
  clearDecision();
  if(!valid)return warn(pmText("工单已更新，请重新核对。","The ticket changed. Review it again."));
  send(action);
};
$('#composer').onsubmit=e=>{
  e.preventDefault();
  const text=input.value.trim();
  if(!text||busy)return;
  if(new TextEncoder().encode(text).length>4096)return warn('消息超过 4096 字节，请缩短后发送。');
  const action={type:'message',text,...options};
  if(action.access==='read')send(action);
  else review(null,action,pmText("派工","Dispatch"),contract({...action,objective:text,project:action.project||pmText("自动选择","Automatic")}));
};
input.oninput=()=>{saveDraft();controls();updateProjectControls();};
input.onkeydown=e=>{
  if(e.key==='ArrowUp'&&!input.value&&!busy){
    const latest=view?.conversation.findLast(message=>message.role==='user');
    if(latest){e.preventDefault();input.value=latest.text;saveDraft();controls();return;}
  }
  if(e.key==='Enter'&&!e.shiftKey&&!e.isComposing&&!mobile.matches){
    e.preventDefault();$('#composer').requestSubmit();
  }
};
for(const item of document.querySelectorAll('#suggestions button'))item.onclick=()=>{
  input.value=item.textContent;input.focus();saveDraft();controls();
};
for(const item of document.querySelectorAll('[data-tab]'))item.onclick=()=>showTab(item.dataset.tab);
mobile.onchange=()=>{if(view)renderCards();};
window.addEventListener('hashchange',openLink);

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
  if(result==='reset')options=fresh();
  if(result==='ok'){
    const raw=$('#permission').value;
    options={...JSON.parse($('#target').value||'{}'),access:raw==='network'?'execute':raw,
      network:raw==='network',acceptanceCriteria:$('#criteria').value.split('\n').map(v=>v.trim()).filter(Boolean)};
  }
  scopeLabel();
};
function preferenceList(el,labels,current,fallback){
  el.replaceChildren(new Option(fallback,''));
  const items=new Map(labels);
  if(current&&!items.has(current))items.set(current,current+' · 当前不可用');
  for(const [id,label] of items)el.add(new Option(label,id));
  el.value=current||'';
}
$('#settings').onclick=async()=>{
  if(!usable())return;
  const logged=account;
  const projects=view.devices.flatMap(d=>d.ceiling.projects.map(p=>[p,p]));
  preferenceList($('#project'),projects,view.preferences.project,pmText("根据消息选择","Choose from message"));
  preferenceList($('#planner'),[],view.preferences.model,pmText("关闭模型规划","Disable planning model"));
  $('#auto-read').value=view.preferences.autoRead?'on':'off';
  $('#preferences').showModal();
  pushSettings();
  try{
    const {models}=await (await fetch('/api/models/providers/kiana?types=chat')).json();
    if(account===logged)preferenceList($('#planner'),models.filter(m=>m.structuredOutput===true).map(m=>[m.id,m.name]),view.preferences.model,pmText("关闭模型规划","Disable planning model"));
  }catch{ /* Allow disabling a model even if discovery is unavailable. */ }
};
for(const [selector,field,type] of [['#project','project','preferences'],['#planner','model','model']]){
  const el=$(selector);
  el.onchange=async()=>{
    const before=view.preferences[field];
    if(!await send({type,[field]:el.value||null})){
      el.value=before||'';$('#preferences').close();
    }
  };
}
$('#auto-read').onchange=async()=>{
  const el=$('#auto-read'),before=view.preferences.autoRead;
  if(!await send({type:'auto_read',enabled:el.value==='on'})){
    el.value=before?'on':'off';
    $('#preferences').close();
  }
};
$('#close').onclick=()=>$('#preferences').close();
$('#logout').onclick=async()=>{
  const was=account;
  $('#logout').disabled=true;
  try{
    const reply=await fetch('/api/auth/logout',{method:'POST',headers:accountHeaders(),redirect:'error',signal:AbortSignal.timeout(8000)});
    if(reply.ok||reply.status===401)leave(pmText("已退出登录。","Signed out."));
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
document.addEventListener('DOMContentLoaded',()=>{greet();void refresh();},{once:true});
