'use strict';
// Only public assets are installable. Never cache account data, approvals
// or API responses. A push carries no payload and is not itself authority.
self.addEventListener('install',event=>event.waitUntil(self.skipWaiting()));
self.addEventListener('activate',event=>event.waitUntil(self.clients.claim()));
self.addEventListener('fetch',event=>{
  if(event.request.mode!=='navigate'||new URL(event.request.url).pathname!=='/pm')return;
  event.respondWith(fetch(event.request).catch(()=>new Response(
    '<!doctype html><html lang="zh-CN"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Kiana</title><h1>当前离线</h1><a href="/pm">重新连接管家</a></html>',
    {headers:{'Content-Type':'text/html; charset=utf-8','Cache-Control':'no-store'}})));
});
const TOKEN=/^[A-Za-z0-9_.-]{1,96}$/u;
const LABEL={approval:'有一项操作需要你审批。',accepted:'一项工单已完成并通过验收。',review:'有一项工单未通过验收，请复核。'};
function cleanItem(item){
  if(!item||typeof item!=='object')return null;
  if(!['approval','accepted','review'].includes(item.kind))return null;
  if(typeof item.ticketId!=='string'||!TOKEN.test(item.ticketId))return null;
  const requestId=typeof item.requestId==='string'&&TOKEN.test(item.requestId)?item.requestId:null;
  return {kind:item.kind,ticketId:item.ticketId,requestId};
}
function matchesResolved(data,item){
  if(!data||data.ticket!==item.ticketId)return false;
  if(data.kind&&data.kind!==item.kind)return false;
  if(item.kind==='approval'&&data.requestId&&item.requestId&&data.requestId!==item.requestId)return false;
  return true;
}
async function closeResolved(resolved){
  if(!Array.isArray(resolved)||!resolved.length)return;
  try{
    const notifications=await self.registration.getNotifications();
    for(const notification of notifications){
      if(resolved.some(item=>item&&matchesResolved(notification.data,item)))notification.close();
    }
  }catch{}
}
async function showItem(item){
  const clean=cleanItem(item);
  if(!clean)return;
  const tag='kiana-work-'+clean.kind+'-'+clean.ticketId+(clean.requestId?'-'+clean.requestId:'');
  await self.registration.showNotification('Kiana Work',{
    body:LABEL[clean.kind],icon:'/kiana-192.png',tag,
    data:{tab:clean.kind==='accepted'?'history':'needs',ticket:clean.ticketId,
      kind:clean.kind,requestId:clean.requestId}
  });
}
const showNotice=()=>self.registration.showNotification('Kiana',{
  body:'通知中心有更新。打开后查看。',icon:'/kiana-192.png',tag:'kiana-notices',data:{notices:true}
});
const showQuota=()=>self.registration.showNotification('Kiana',{
  body:'托管模型额度接近上限。打开用量页查看。',icon:'/kiana-192.png',tag:'kiana-quota',data:{quota:true}
});
async function announce(){
  try{
    const response=await fetch('/api/notices/wake',{method:'POST',credentials:'same-origin',cache:'no-store',signal:AbortSignal.timeout(4000)});
    if(response.ok&&(await response.json()).notification===true)return showNotice();
  }catch{}
  try{
    const response=await fetch('/api/usage/quota/alert',{method:'POST',credentials:'same-origin',cache:'no-store',signal:AbortSignal.timeout(4000)});
    if(response.ok&&(await response.json()).notification===true)return showQuota();
  }catch{}
  let status;
  try{
    const r=await fetch('/api/pm/push?wake=1',{credentials:'same-origin',cache:'no-store',signal:AbortSignal.timeout(6000)});
    if(r.ok)status=await r.json();
  }catch{}
  if(!status||status.enabled===false)return;
  await closeResolved(status.resolved);
  if(status.test===true){
    await self.registration.showNotification('Kiana',{
      body:'测试通知：锁屏只显示类别，点开后查看具体事项。',
      icon:'/kiana-192.png',tag:'kiana-work-test',data:{tab:'chat',test:true}
    });
  }
  // A trusted device keeps getting these after its login has expired.
  if(status.notice===true)await showNotice();
  if(status.quota===true)await showQuota();
  if(Array.isArray(status.items)&&status.items.length){
    for(const item of status.items)await showItem(item);
    return;
  }
  if(status.test===true||status.notice===true||status.quota===true)return;
  if(status.wakeClaimed===false)return;
  // Older servers or upgraded pending batches only returned one category.
  const category=status.urgent||status.event;
  const delivered=status.deliveryCount>1?'多项工单已完成并通过验收。':'一项工单已完成并通过验收。';
  let body=({approval:LABEL.approval,accepted:delivered,review:LABEL.review})[category]||'打开管家查看最新进度。';
  if(status.event==='accepted'&&status.urgent)body+=' '+delivered;
  const tab=category==='accepted'?'history':category?'needs':'chat';
  const ticket=typeof status.ticketId==='string'&&TOKEN.test(status.ticketId)?status.ticketId:null;
  await self.registration.showNotification('Kiana Work',{
    body,icon:'/kiana-192.png',tag:'kiana-work-'+(category||'update'),data:{tab,ticket}
  });
}
self.addEventListener('push',event=>event.waitUntil(announce()));
self.addEventListener('notificationclick',event=>{
  event.notification.close();
  event.waitUntil((async()=>{
    if(event.notification.data?.notices===true)return self.clients.openWindow('/notices');
    if(event.notification.data?.quota===true)return self.clients.openWindow('/usage');
    if(event.notification.data?.test===true)return self.clients.openWindow('/pm#settings');
    const ticket=event.notification.data?.ticket;
    if(typeof ticket==='string'&&TOKEN.test(ticket))return self.clients.openWindow('/ticket?'+new URLSearchParams({id:ticket}));
    const tab=event.notification.data?.tab||'chat';
    const pages=await self.clients.matchAll({type:'window',includeUncontrolled:true});
    for(const page of pages){
      const url=new URL(page.url);
      if(url.origin===self.location.origin&&url.pathname==='/pm'){
        page.postMessage({type:'work-tab',tab});
        return page.focus();
      }
    }
    return self.clients.openWindow('/pm#'+tab);
  })());
});
