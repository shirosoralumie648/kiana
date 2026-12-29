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
  const instanceId=typeof item.instanceId==='string'&&TOKEN.test(item.instanceId)?item.instanceId:null;
  if(Object.hasOwn(item,'instanceId')&&(!instanceId||!requestId||item.kind!=='approval'))return null;
  return {kind:item.kind,ticketId:item.ticketId,requestId,instanceId};
}
function matchesResolved(data,item){
  if(!data||data.ticket!==item.ticketId)return false;
  if(data.kind&&data.kind!==item.kind)return false;
  if(item.kind==='approval'){
    if((data.instanceId||null)!==(item.instanceId||null))return false;
    if(item.instanceId)return data.requestId===item.requestId;
    if(data.requestId&&item.requestId&&data.requestId!==item.requestId)return false;
  }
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
async function showOnce(tag,title,options,claimId){
  if(claimId){
    try{
      const visible=await self.registration.getNotifications({tag});
      if(visible.some(notification=>notification.tag===tag&&notification.data?.claimId===claimId))return;
    }catch{}
    options.data.claimId=claimId;
  }
  await self.registration.showNotification(title,{...options,tag});
}
async function showItem(item,claimId){
  const clean=cleanItem(item);
  if(!clean)return;
  const tag=clean.instanceId
    ? ['kiana-work-approval',clean.ticketId,clean.requestId,clean.instanceId].join(':')
    : 'kiana-work-'+clean.kind+'-'+clean.ticketId+(clean.requestId?'-'+clean.requestId:'');
  await showOnce(tag,'Kiana Work',{
    body:LABEL[clean.kind],icon:'/kiana-192.png',
    data:{tab:clean.kind==='accepted'?'history':'needs',ticket:clean.ticketId,
      kind:clean.kind,requestId:clean.requestId,...(clean.instanceId?{instanceId:clean.instanceId}:{})}
  },claimId);
}
const showNotice=()=>self.registration.showNotification('Kiana',{
  body:'通知中心有更新。打开后查看。',icon:'/kiana-192.png',tag:'kiana-notices',data:{notices:true}
});
const showQuota=()=>self.registration.showNotification('Kiana',{
  body:'托管模型额度接近上限。打开用量页查看。',icon:'/kiana-192.png',tag:'kiana-quota',data:{quota:true}
});
async function paused(){
  try{
    const response=await fetch('/api/pm/push?pause=1',{credentials:'same-origin',cache:'no-store',signal:AbortSignal.timeout(4000)});
    if(!response.ok)return true;
    const status=await response.json();
    return !Number.isFinite(status.pauseUntil)||status.pauseUntil>Date.now();
  }catch{return true;}
}
async function announce(){
  // Do not consume a wake if this subscription is paused or state is unknown.
  if(await paused())return;
  let status;
  try{
    const response=await fetch('/api/pm/push?wake=2&partial=1',{credentials:'same-origin',cache:'no-store',signal:AbortSignal.timeout(6000)});
    if(response.ok)status=await response.json();
  }catch{}
  if(!status||status.enabled===false||await paused())return;
  await closeResolved(status.resolved);
  if(status.wakeClaimed!==true||typeof status.claimId!=='string'||typeof status.claimVersion!=='string')return;
  if(status.test===true){
    if(await paused())return;
    await self.registration.showNotification('Kiana',{
      body:'测试通知：点开可检查通知设置。',
      icon:'/kiana-192.png',tag:'kiana-work-test',data:{tab:'chat',test:true}
    });
  }
  if(status.notice===true){if(await paused())return;await showNotice();}
  if(status.quota===true){if(await paused())return;await showQuota();}
  const retryItems=[];
  if(Array.isArray(status.items))for(const item of status.items){
    if(await paused())return;
    try{await showItem(item,status.partialAck===true?status.claimId:null);}catch{retryItems.push(item);}
  }
  if(Number.isSafeInteger(status.pauseSummaryCount)&&status.pauseSummaryCount>0){
    if(await paused())return;
    await self.registration.showNotification('Kiana Work',{
      body:status.pauseSummaryCount>1?'多项工单已完成并通过验收。':'一项工单已完成并通过验收。',
      icon:'/kiana-192.png',tag:'kiana-work-pause-summary-'+status.claimId,data:{tab:'history'}
    });
  }
  let retryOverflow=false;
  if(status.overflow===true){
    if(await paused())return;
    try{
      await showOnce('kiana-work-overflow','Kiana Work',{
        body:'还有提醒未逐条显示。请打开工作台查看待办和历史。',
        icon:'/kiana-192.png',data:{tab:'needs'}
      },status.claimId);
    }catch{retryOverflow=true;}
  }
  if(!(status.items?.length||status.pauseSummaryCount||status.test||status.notice||status.quota||status.overflow)){
    if(await paused())return;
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
  if((retryItems.length||retryOverflow)&&status.partialAck!==true)throw new Error('notification failed');
  // Distinct fields keep a partial ACK from becoming a full ACK if the server
  // rolls back between the wake and this request.
  const ack=status.partialAck===true
    ? {partialClaim:status.claimId,partialVersion:status.claimVersion,retryItems,...(retryOverflow?{retryOverflow}:{})}
    : {ackClaim:status.claimId,ackVersion:status.claimVersion};
  try{
    await fetch('/api/pm/push?ack=1',{method:'POST',credentials:'same-origin',cache:'no-store',
      headers:{'Content-Type':'application/json'},body:JSON.stringify(ack),
      signal:AbortSignal.timeout(4000)});
  }catch{}
}
self.addEventListener('push',event=>event.waitUntil(announce()));
self.addEventListener('notificationclick',event=>{
  event.notification.close();
  event.waitUntil((async()=>{
    if(event.notification.data?.notices===true)return self.clients.openWindow('/notices');
    if(event.notification.data?.quota===true)return self.clients.openWindow('/usage');
    if(event.notification.data?.test===true){
      // Test notices omit account IDs. Reuse only this origin's PM page; it
      // keeps its own authenticated session and presents sign-in if expired.
      const pages=await self.clients.matchAll({type:'window',includeUncontrolled:true});
      for(const page of pages){
        const url=new URL(page.url);
        if(url.origin!==self.location.origin||url.pathname!=='/pm')continue;
        page.postMessage({type:'work-notification-settings'});
        return page.focus();
      }
      return self.clients.openWindow('/pm#settings');
    }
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
