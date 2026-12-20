'use strict';
const mobile=matchMedia('(max-width:825px)');
const input=$('#composer textarea');
const fresh=()=>({access:'read',network:false,acceptanceCriteria:[]});
let view=null, account='', deadline=0, sequence=0, timer, expiry, pending=null, busy=false;
let tab='active', mobileTab='chat', options=fresh(), ready=false, retry=null;
let socket, reconnect, reading=false, dirty=false;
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
    if(e.code===4003)return leave('登录已失效，请重新登录。');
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
  $('#mode').textContent=busy?'正在提交…':view?.preferences.model?
    '管家 · '+view.preferences.model:'任务由你授权的设备执行';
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
  clearDecision();busy=false;account='';view=null;ready=false;deadline=0;retry=null;
  for(const d of document.querySelectorAll('dialog'))d.close();
  for(const id of ['messages','briefs','project','target','planner'])$('#'+id).replaceChildren();
  input.value=$('#criteria').value=''; options=fresh();scopeLabel();
  $('main').hidden=$('nav').hidden=$('#settings').hidden=true;
  $('#access').hidden=false;$('#login').hidden=!login;$('#retry').hidden=login;
  $('#reason').textContent=reason;
  connection(login?'未登录':'离线');
  warn(); controls();
}
function usable(){
  if(account&&Date.now()>=deadline)leave('登录已超时，请重新登录。');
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
  $('#access').hidden=true;
  $('main').hidden=$('nav').hidden=$('#settings').hidden=false;
  connection('已同步',true);
  if(pending?.task&&!currentTask()){
    clearDecision();
    warn('这项请求已更新，请重新核对。');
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
  try{
    const reply=await fetch('/api/pm',{method:request?'POST':'GET',headers:header,
      cache:'no-store',redirect:'error',signal:AbortSignal.timeout(request?30000:8000),
      body:request?JSON.stringify(request):undefined});
    if(turn!==sequence)return false;
    if(reply.status===401||reply.status===403){
      leave(account?'登录已失效，请重新登录。':'登录后继续你的对话，查看工单和审批。');
      return false;
    }
    if(!reply.ok){
      if(!request){ready=false;clearDecision();connection('正在重连');}
      if(!view)leave('暂时无法打开工作台。',false);
      else if(reply.status===409)warn('请求已变化、处理完毕或设备已离线，请刷新后核对。');
      else if(reply.status===429)warn('本次请求已达额度限制，请稍后再试。');
      else if(reply.status===400)warn('请检查项目、权限、字数和验收条件。');
      else warn('无法完成请求，请先查看清单和管家模型设置。');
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
      expiry=setTimeout(()=>leave('登录已超时，请重新登录。'),Math.max(0,end-Date.now()));
    }
    account=owner;
    retain(next);
    return true;
  }catch{
    if(turn!==sequence)return false;
    if(!view)leave('连接失败，请检查网络。',false);
    else{
      ready=false;clearDecision();connection('正在重连');
      if(request)warn('未收到确认。先查看工单，原样重试会沿用本次请求的编号。');
    }
    return false;
  }finally{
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
  const ok=await refresh({id,action});
  if(!ok)return false;
  retry=null;
  if(action.type==='message'){
    input.value='';options=fresh();scopeLabel();controls();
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
  $('#review-title').textContent='核对操作';
  $('#confirm').textContent='确认'+label;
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
  if(!valid)return warn('工单已更新，请重新核对。');
  send(action);
};
$('#composer').onsubmit=e=>{
  e.preventDefault();
  const text=input.value.trim();
  if(!text||busy)return;
  if(new TextEncoder().encode(text).length>4096)return warn('消息超过 4096 字节，请缩短后发送。');
  const action={type:'message',text,...options};
  if(action.access==='read')send(action);
  else review(null,action,'派工',contract({...action,objective:text,project:action.project||'自动选择'}));
};
input.oninput=controls;
input.onkeydown=e=>{
  if(e.key==='Enter'&&!e.shiftKey&&!e.isComposing&&!mobile.matches){
    e.preventDefault();$('#composer').requestSubmit();
  }
};
for(const item of document.querySelectorAll('#suggestions button'))item.onclick=()=>{
  input.value=item.textContent;input.focus();controls();
};
for(const item of document.querySelectorAll('[data-tab]'))item.onclick=()=>showTab(item.dataset.tab);
mobile.onchange=()=>{if(view)renderCards();};
window.addEventListener('hashchange',openLink);

function scopeLabel(){
  const device=view?.devices.find(d=>d.id===options.device);
  const selected=options.project?options.project+' · '+(device?.name||'离线'):'自动选择';
  $('#scope').textContent=selected+' · '+rights(options)+(options.acceptanceCriteria.length?' · '+options.acceptanceCriteria.length+' 项验收':'');
}
$('#scope').onclick=()=>{
  if(!usable())return;
  const target=$('#target');
  target.replaceChildren(new Option('自动选择',''));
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
  preferenceList($('#project'),projects,view.preferences.project,'根据消息选择');
  preferenceList($('#planner'),[],view.preferences.model,'关闭模型规划');
  $('#auto-read').value=view.preferences.autoRead?'on':'off';
  $('#preferences').showModal();
  pushSettings();
  try{
    const {models}=await (await fetch('/api/models/providers/kiana?types=chat')).json();
    if(account===logged)preferenceList($('#planner'),models.filter(m=>m.api==='openai-completions').map(m=>[m.id,m.name]),view.preferences.model,'关闭模型规划');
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
    if(reply.ok||reply.status===401)leave('已退出登录。');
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
window.addEventListener('pagehide',()=>leave('请重新登录。'));
window.addEventListener('pageshow',e=>{if(e.persisted)refresh();});
greet();refresh();
