'use strict';
let registration, push;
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
async function subscription(endpoint,preference) {
  const settings={cache:'no-store',headers:accountHeaders(),signal:AbortSignal.timeout(10000)};
  if(endpoint!==undefined||preference!==undefined){
    settings.headers['Content-Type']='application/json';
    settings.method='POST';settings.body=JSON.stringify(preference?{preference}:{endpoint});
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
    const status=push.holdUntil>Date.now()?'普通交付已推迟至 '+new Date(push.holdUntil).toLocaleTimeString(document.documentElement.lang)+'。':
      '仅在本次登录期间提醒审批、完成和需要复核的工单。锁屏通知不显示任务内容。';
    report(status,
      push.enabled?pmText("关闭浏览器通知","Disable browser notifications"):pmText("开启浏览器通知","Enable browser notifications"));
  }catch{report(pmText("无法读取通知设置，请稍后重试。","Notifications could not be loaded. Try again."));}
}
$('#notify').onclick=async()=>{
  if(!usable()||!push)return;
  const button=$('#notify'), login=account;
  button.disabled=true;
  try{
    if(push.enabled){
      await subscription(null);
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
      await subscription(active.endpoint);
    }
    await pushSettings();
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
    await subscription(undefined,preference);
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
