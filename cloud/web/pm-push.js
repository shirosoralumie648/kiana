'use strict';
let registration, push;
let ui=null;
const pushPlatform=(()=>{
  const ua=navigator.userAgent||'';
  if(/iPhone|iPad|iPod/i.test(ua)||(navigator.platform==='MacIntel'&&navigator.maxTouchPoints>1))return 'ios';
  if(/Android/i.test(ua))return 'android';
  return 'desktop';
})();
const pushMobile=pushPlatform==='ios'||pushPlatform==='android';
function make(tag,props={},text){
  const node=document.createElement(tag);
  for(const [key,value] of Object.entries(props)){
    if(key==='className')node.className=value;
    else if(key==='text')node.textContent=value;
    else if(key==='attrs')for(const [name,val] of Object.entries(value))node.setAttribute(name,val);
    else node[key]=value;
  }
  if(text!==undefined)node.textContent=text;
  return node;
}
function minutesToTime(value){
  const minutes=Math.max(0,Math.min(1439,Number.isFinite(value)?value:0));
  return String(Math.floor(minutes/60)).padStart(2,'0')+':'+String(minutes%60).padStart(2,'0');
}
function timeToMinutes(value){
  const match=/^(\d{2}):(\d{2})$/.exec(value||'');
  if(!match)return null;
  const hour=Number(match[1]),minute=Number(match[2]);
  return hour<24&&minute<60?hour*60+minute:null;
}
function formatTime(value){
  if(!value)return '';
  try{return new Date(value).toLocaleString(document.documentElement.lang||undefined);}catch{return '';}
}
function deviceName(){
  return ({ios:'iPhone 设备',android:'Android 设备',desktop:'桌面浏览器'})[pushPlatform];
}
function ensureUi(){
  if(ui)return ui;
  const options=$('#push-options');
  if(!options)return null;
  const note=options.querySelector('p');
  if(note)note.textContent='审批、失败和待复核仍会立即提醒。设为常用设备后，登录过期仍可收到，可在通知设置中撤销。';
  const guide=make('div',{id:'push-guide'});
  guide.append(make('strong',{text:'首次设置'}));
  const steps=make('ol');
  const lines={
    ios:['用 iPhone 的 Safari 打开本页。','点底部的分享按钮（方框向上箭头），选择“添加到主屏幕”。','从主屏幕打开 Kiana，点“开启浏览器通知”并允许通知。','完成后会自动发送一条测试通知。'],
    android:['用 Android 的 Chrome 打开本页。','点右上角菜单（⋮），选择“安装应用”或“添加到主屏幕”。','从主屏幕打开 Kiana，点“开启浏览器通知”并允许通知。','完成后会自动发送一条测试通知。'],
    desktop:['点“开启浏览器通知”并允许浏览器通知。','点“发送测试通知”，确认桌面或锁屏能收到。','需要登录过期后继续接收时，把此设备设为常用设备；之后可在通知设置里撤销。']
  }[pushPlatform];
  for(const line of lines)steps.append(make('li',{text:line}));
  guide.append(steps);
  options.before(guide);
  const extra=make('div',{id:'push-extra'});
  const test=make('button',{type:'button',id:'push-test',className:'action',text:'发送测试通知'});
  test.onclick=()=>sendTest();
  const last=make('p',{id:'push-last',role:'status',text:'最近送达：尚未送达'});
  extra.append(test,last);
  options.append(extra);
  const filters=make('fieldset',{id:'push-filters'});
  filters.append(make('legend',{text:'提醒范围与免打扰'}));
  const cat={};
  for(const [key,label] of [['approval','需要审批'],['accepted','工单通过验收'],['review','需要复核或失败']]){
    const lab=make('label');
    const box=make('input',{type:'checkbox'});
    box.id='filter-'+key;
    lab.append(box,' '+label);
    filters.append(lab);
    cat[key]=box;
  }
  const projects=make('div',{id:'filter-projects'});
  projects.append(make('span',{text:'项目（不勾选表示全部）'}));
  const projectList=make('div',{id:'filter-project-list'});
  projects.append(projectList);
  filters.append(projects);
  const quietLabel=make('label');
  const quiet=make('input',{type:'checkbox'});
  quiet.id='filter-quiet';
  quietLabel.append(quiet,' 开启免打扰时段');
  filters.append(quietLabel);
  const quietRow=make('div',{id:'filter-quiet-row'});
  const quietStart=make('input',{type:'time',id:'filter-quiet-start'});
  const quietEnd=make('input',{type:'time',id:'filter-quiet-end'});
  quietRow.append('从 ',quietStart,' 到 ',quietEnd,'（按本机时间）');
  filters.append(quietRow);
  const urgentLabel=make('label');
  const urgentExempt=make('input',{type:'checkbox'});
  urgentExempt.id='filter-urgent-exempt';
  urgentLabel.append(urgentExempt,' 免打扰时段仍立即提醒审批');
  filters.append(urgentLabel);
  const save=make('button',{type:'button',id:'filter-save',className:'action',text:'保存提醒设置'});
  save.onclick=()=>saveFilters();
  const filterState=make('p',{id:'filter-state',role:'status'});
  filters.append(save,filterState);
  options.append(filters);
  const devices=make('div',{id:'push-devices'});
  options.append(devices);
  ui={guide,test,last,cat,projectList,quiet,quietStart,quietEnd,urgentExempt,save,filterState,devices};
  quiet.onchange=()=>{quietStart.disabled=quietEnd.disabled=!quiet.checked;};
  return ui;
}
function knownProjects(){
  let devices=[];
  try{devices=Array.isArray(view?.devices)?view.devices:[];}catch{}
  const set=new Set();
  for(const device of devices){
    for(const project of device?.ceiling?.projects||[])if(typeof project==='string'&&project)set.add(project);
  }
  for(const project of push?.filters?.projects||[])if(typeof project==='string'&&project)set.add(project);
  return [...set].sort();
}
function renderFilters(filters){
  if(!ui)return;
  const value=filters||{};
  ui.cat.approval.checked=value.approval!==false;
  ui.cat.accepted.checked=value.accepted!==false;
  ui.cat.review.checked=value.review!==false;
  ui.urgentExempt.checked=value.urgentExempt!==false;
  ui.quiet.checked=!!value.quietEnabled;
  ui.quietStart.value=minutesToTime(value.quietStart??1320);
  ui.quietEnd.value=minutesToTime(value.quietEnd??420);
  ui.quietStart.disabled=ui.quietEnd.disabled=!ui.quiet.checked;
  const selected=new Set(Array.isArray(value.projects)?value.projects:[]);
  ui.projectList.replaceChildren();
  const projects=knownProjects();
  if(!projects.length){
    ui.projectList.append(make('span',{text:'当前没有可选项目'}));
  }else{
    for(const project of projects){
      const label=make('label');
      const box=make('input',{type:'checkbox'});
      box.value=project;
      box.checked=selected.has(project);
      label.append(box,' '+project);
      ui.projectList.append(label);
    }
  }
}
function renderDevices(devices){
  if(!ui)return;
  ui.devices.replaceChildren(make('strong',{text:'常用设备'}));
  if(!Array.isArray(devices)||!devices.length){
    ui.devices.append(make('p',{text:'还没有常用设备。开启通知后，这台设备会在登录过期后继续接收提醒，可在这里撤销。'}));
    return;
  }
  const list=make('ul');
  for(const device of devices){
    const row=make('li');
    const name=typeof device.name==='string'?device.name:'常用设备';
    const platform=typeof device.platform==='string'?device.platform:'other';
    let line=name+'（'+platform+'）'+(device.current?' · 本机':'');
    if(device.lastDeliveredAt)line+=' · 最近送达 '+formatTime(device.lastDeliveredAt);
    row.append(make('span',{text:line}));
    const revoke=make('button',{type:'button',className:'action',text:device.current?'撤销本机':'撤销'});
    revoke.onclick=()=>revokeDevice(device.id);
    row.append(revoke);
    list.append(row);
  }
  ui.devices.append(list);
}
if('serviceWorker' in navigator){
  navigator.serviceWorker.register('/pm-sw.js',{scope:'/pm',updateViaCache:'none'}).then(r=>{
    registration=r;
  }).catch(()=>{});
  navigator.serviceWorker.addEventListener('message',e=>{
    if(e.data?.type==='work-tab'&&usable()){
      showTab(e.data.tab);
      if(!busy)refresh();
    }
  });
}
async function subscription(body){
  const settings={cache:'no-store',headers:accountHeaders(),signal:AbortSignal.timeout(10000)};
  if(body!==undefined){
    settings.headers['Content-Type']='application/json';
    settings.method='POST';settings.body=JSON.stringify(body);
  }
  const response=await fetch('/api/pm/push',settings);
  if(response.status===401||response.status===403)leave(pmText("登录已失效，请重新登录。","Your session expired. Sign in again."));
  if(!response.ok)throw new Error();
  return response.json();
}
function report(text,label=pmText("通知不可用","Notifications unavailable")){
  $('#notify').textContent=label;
  $('#push-state').textContent=text;
}
function renderPush(){
  const panel=ensureUi();
  if(!panel||!push)return;
  panel.guide.hidden=push.enabled;
  panel.test.disabled=!push.enabled;
  if(push.lastDeliveredAt){
    panel.last.textContent='最近送达：'+formatTime(push.lastDeliveredAt);
  }else if(push.lastFailureAt){
    panel.last.textContent='最近送达：尚未送达 · 最近失败：'+formatTime(push.lastFailureAt);
  }else{
    panel.last.textContent='最近送达：尚未送达';
  }
  if(push.failureCount>=3){
    panel.last.textContent+=' · 连续失败，已通过账号安全等其他渠道提醒';
  }
  renderFilters(push.filters);
  renderDevices(push.devices);
}
async function pushSettings(){
  const button=$('#notify'), login=account;
  $('#push-options').hidden=true;
  button.disabled=true;
  if(!('serviceWorker' in navigator&&'PushManager' in window&&'Notification' in window)){
    report('浏览器未提供推送权限。可以尝试将工作台添加到主屏幕后再打开。');
    return;
  }
  try{
    const result=await subscription();
    if(!account||login!==account)return;
    if(!result.publicKey)return report(pmText("账号服务尚未配置浏览器推送。","Push notifications are unavailable for this service."));
    if(!registration)registration=await navigator.serviceWorker.ready;
    const actual=await registration.pushManager.getSubscription();
    push={...result,enabled:result.enabled&&!!actual};
    button.disabled=false;
    $('#push-options').hidden=!push.enabled;
    $('#delivery-frequency').value=push.combine?'digest':'immediate';
    renderPush();
    const hold=push.holdUntil>Date.now()?'普通交付已推迟至 '+new Date(push.holdUntil).toLocaleTimeString(document.documentElement.lang)+'。':'';
    const base=push.trusted?'已设为常用设备，登录过期后仍可收到提醒；可在通知设置中随时撤销。':
      '仅在本次登录期间提醒审批、完成和需要复核的工单。锁屏通知不显示任务内容。';
    report([hold,base].filter(Boolean).join(' '),
      push.enabled?pmText("关闭浏览器通知","Disable browser notifications"):pmText("开启浏览器通知","Enable browser notifications"));
  }catch{report(pmText("无法读取通知设置，请稍后重试。","Notifications could not be loaded. Try again."));}
}
async function sendTest(){
  if(!usable()||!push?.enabled)return;
  const login=account;
  if(ui)ui.test.disabled=true;
  try{
    await subscription({test:true});
    if(account===login&&$('#push-state'))$('#push-state').textContent='测试通知已发送。锁屏只显示类别，点开可查看具体事项。';
  }catch{
    if(account===login&&$('#push-state'))$('#push-state').textContent='测试通知发送失败，请检查通知权限后重试。';
  }finally{
    if(ui&&account===login)ui.test.disabled=!push?.enabled;
  }
}
async function revokeDevice(id){
  if(!usable()||!push?.enabled||typeof id!=='string')return;
  const login=account;
  try{
    const result=await subscription({revoke:id});
    if(account!==login)return;
    push={...push,...result};
    await pushSettings();
    if(account===login)$('#push-state').textContent='已撤销该设备，下一条通知将不再发送给它。';
  }catch{
    if(account===login)$('#push-state').textContent='撤销失败，请稍后重试。';
  }
}
async function saveFilters(){
  if(!usable()||!push?.enabled)return;
  const panel=ensureUi();
  if(!panel)return;
  const start=timeToMinutes(panel.quietStart.value),end=timeToMinutes(panel.quietEnd.value);
  if(panel.quiet.checked&&(start===null||end===null||start===end)){
    panel.filterState.textContent='请填写不同的免打扰开始和结束时间。';
    return;
  }
  const filters={
    approval:panel.cat.approval.checked,
    accepted:panel.cat.accepted.checked,
    review:panel.cat.review.checked,
    projects:[...panel.projectList.querySelectorAll('input:checked')].map(input=>input.value),
    quietEnabled:panel.quiet.checked,
    urgentExempt:panel.urgentExempt.checked,
    quietOffset:-new Date().getTimezoneOffset()
  };
  if(panel.quiet.checked){filters.quietStart=start;filters.quietEnd=end;}
  const login=account;
  panel.save.disabled=true;
  try{
    await subscription({filters});
    if(account===login){
      await pushSettings();
      if(ui)ui.filterState.textContent='已保存提醒范围和免打扰设置。';
    }
  }catch{
    if(account===login&&ui)ui.filterState.textContent='保存失败，请稍后重试。';
  }finally{panel.save.disabled=false;}
}
$('#notify').onclick=async()=>{
  if(!usable()||!push)return;
  const button=$('#notify'), login=account, wasEnabled=push.enabled;
  button.disabled=true;
  try{
    if(push.enabled){
      await subscription({endpoint:null});
      const actual=await registration.pushManager.getSubscription();
      if(actual)await actual.unsubscribe();
    }else{
      const permission=await Notification.requestPermission();
      if(permission!=='granted'){
        report('请在浏览器设置中允许通知后重试。',pmText("开启浏览器通知","Enable browser notifications"));
        button.disabled=false;return;
      }
      const padded=push.publicKey.replaceAll('-','+').replaceAll('_','/');
      const key=Uint8Array.from(atob(padded),c=>c.charCodeAt(0));
      const old=await registration.pushManager.getSubscription();
      if(old?.options?.applicationServerKey&&String(new Uint8Array(old.options.applicationServerKey))!==String(key)){
        await old.unsubscribe();
      }
      const active=await registration.pushManager.subscribe({userVisibleOnly:true,applicationServerKey:key});
      if(!account||login!==account)return;
      await subscription({endpoint:active.endpoint,trust:true,name:deviceName(),platform:pushPlatform});
    }
    await pushSettings();
    if(!wasEnabled&&pushMobile&&push?.enabled)await sendTest();
  }catch{
    if(account===login){
      button.disabled=false;
      $('#push-state').textContent='更新失败，请检查浏览器权限及网络后重试。';
    }
  }
};
async function setDeliveryPreference(preference){
  const login=account, frequency=$('#delivery-frequency'), later=$('#delivery-later');
  if(!usable()||!push?.enabled||frequency.disabled)return;
  frequency.disabled=later.disabled=true;
  try{
    await subscription({preference});
    if(account===login)await pushSettings();
  }catch{
    if(account===login){
      frequency.value=push.combine?'digest':'immediate';
      $('#push-state').textContent='无法更新交付提醒，请稍后重试。';
    }
  }finally{
    frequency.disabled=later.disabled=false;
  }
}
$('#delivery-frequency').onchange=e=>setDeliveryPreference(e.target.value);
$('#delivery-later').onclick=()=>setDeliveryPreference('later');
