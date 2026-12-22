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
async function announce(){
  let status;
  try{
    const r=await fetch('/api/pm/push',{credentials:'same-origin',cache:'no-store',signal:AbortSignal.timeout(6000)});
    if(r.ok)status=await r.json();
  }catch{}
  if(status?.enabled===false)return;
  // Payload-free wakes can arrive out of order. Preserve a recent urgent
  // category when a normal batch was published before this fetch.
  const category=status?.enabled?(status.urgent||status.event):null;
  const delivered=status?.deliveryCount>1?'多项工单已完成并通过验收。':'一项工单已完成并通过验收。';
  let body=({approval:'有一项操作需要你审批。',accepted:delivered,review:'有一项工单未通过验收，请复核。'})[category]||'打开管家查看最新进度。';
  if(status?.event==='accepted'&&status.urgent)body+=' '+delivered;
  const tab=category==='accepted'?'history':category?'needs':'chat';
  await self.registration.showNotification('Kiana Work',{
    body,icon:'/kiana-192.png',tag:'kiana-work-'+(category||'update'),data:{tab}
  });
}
self.addEventListener('push',event=>event.waitUntil(announce()));
self.addEventListener('notificationclick',event=>{
  event.notification.close();
  event.waitUntil((async()=>{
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
