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
async function subscription(endpoint) {
  const settings={cache:'no-store',headers:accountHeaders(),signal:AbortSignal.timeout(10000)};
  if(endpoint!==undefined){
    settings.headers['Content-Type']='application/json';
    settings.method='POST';settings.body=JSON.stringify({endpoint});
  }
  const response=await fetch('/api/pm/push',settings);
  if(response.status===401||response.status===403)leave('登录已失效，请重新登录。');
  if(!response.ok)throw new Error();
  return response.json();
}
function report(text,label='通知不可用'){
  $('#notify').textContent=label;
  $('#push-state').textContent=text;
}
async function pushSettings(){
  const button=$('#notify'), login=account;
  button.disabled=true;
  if(!('serviceWorker' in navigator&&'PushManager' in window&&'Notification' in window)){
    report('浏览器未提供推送权限。可以尝试将工作台添加到主屏幕后再打开。');
    return;
  }
  try{
    const result=await subscription();
    if(!account||login!==account)return;
    if(!result.publicKey)return report('账号服务尚未配置浏览器推送。');
    if(!registration)registration=await navigator.serviceWorker.ready;
    const actual=await registration.pushManager.getSubscription();
    push={...result,enabled:result.enabled&&!!actual};
    button.disabled=false;
    report('仅在本次登录期间提醒审批、完成和需要复核的工单。锁屏通知不显示任务内容。',
      push.enabled?'关闭浏览器通知':'开启浏览器通知');
  }catch{report('无法读取通知设置，请稍后重试。');}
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
        report('请在浏览器设置中允许通知后重试。','开启浏览器通知');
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
