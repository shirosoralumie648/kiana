import {test} from 'node:test';
import assert from 'node:assert/strict';
import {join} from 'node:path';
import {readFileSync} from 'node:fs';
import {startCloud,waitFor} from './fixture.mjs';
import {pushFixture} from './push_fixture.mjs';
import {executor} from './executor.mjs';

const shot=async(page,name)=>{
  if(process.env.KIANA_DESK_SCREENSHOTS)
    await page.screenshot({path:join(process.env.KIANA_DESK_SCREENSHOTS,'pm-'+name+'.png')});
};
const fits=async page=>{
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
};
// The headless shell accepts a CDP grant but still reports Notifications
// as denied. Run the real Chromium browser with its notification service.
const browserOptions=process.env.KIANA_CHROME
  ? {executablePath:process.env.KIANA_CHROME} : {channel:'chromium'};
const options={skip:!process.env.KIANA_PLAYWRIGHT||!process.env.KIANA_TEST_BIN,timeout:180000};
async function approvalSnapshot(server,owner,taskId){
  let status=null;
  try{
    const response=await server.send('/api/pm',{cookie:owner.cookie,signal:AbortSignal.timeout(2000)});
    status=response.status;
    if(!response.ok)return {status};
    const snapshot=await response.json();
    const ticket=snapshot.tickets.find(ticket=>ticket.taskId===taskId);
    return {status,state:ticket?.state??null,approvals:ticket?.approvals.length??0,
      allowOnce:ticket?.approvals.some(card=>card.allowOnce)??false,
      approvalExpired:ticket?.approvals.some(card=>Number(card.expiresAt)<=Date.now())??false};
  }catch{return {status};}
}
function checkApprovalWakes(wakes,taskId){
  const claimed=wakes.filter(wake=>wake.wakeClaimed===true);
  for(const wake of wakes){
    if(wake.wakeClaimed===false)continue;
    assert.equal(wake.wakeClaimed,true);
    assert.equal(wake.event,'approval');
    assert.equal(wake.test,false);
    assert.equal(wake.items.length,1);
    const [item]=wake.items;
    assert.ok(item.kind==='approval'&&item.ticketId===taskId&&item.requestId);
  }
  const upgraded=claimed.filter(wake=>wake.items[0].instanceId);
  assert.equal(upgraded.length,1);
  const [current]=upgraded[0].items;
  const legacy=item=>item.kind==='approval'&&item.ticketId===taskId&&
    item.requestId===current.requestId&&item.instanceId===undefined;
  assert.ok(upgraded[0].resolved.some(legacy));
  assert.ok(claimed.every(wake=>wake===upgraded[0]||legacy(wake.items[0])));
  return current;
}
test('phone and desktop share real terminal Work, confirm a write and receive browser push',options,async t=>{
  const server=await pushFixture(t);
  // Chromium allows WebAuthn on HTTP localhost, while numeric loopback
  // addresses cannot serve as a relying party ID.
  const browserUrl=new URL(server.origin);
  browserUrl.hostname='localhost';
  const browserOrigin=browserUrl.origin;
  const {chromium}=await import(process.env.KIANA_PLAYWRIGHT);
  const browser=await chromium.launch(browserOptions);
  t.after(()=>browser.close());
  const owner=await server.browser();
  const site=await executor(t,server,owner);
  await site.call(['config','set','pm.location','cloud']);
  site.model.action='write';
  const running=await site.start('--allow-write');
  const phone=await browser.newContext({viewport:{width:390,height:844},locale:'zh-CN',isMobile:true,hasTouch:true});
  await phone.grantPermissions(['notifications'],{origin:browserOrigin});
  // Substitute only the external subscription issuer. Keep the real
  // service worker, Notification API and CDP push delivery in Chromium.
  await phone.addInitScript(({endpoint,publicKey})=>{
    let issued;
    const saved=()=>sessionStorage.getItem('kiana-push-fixture')==='1';
    const subscription=()=>({endpoint,unsubscribe:async()=>{issued=null;sessionStorage.removeItem('kiana-push-fixture');return true;}});
    PushManager.prototype.getSubscription=async()=>issued||(saved()?subscription():null);
    PushManager.prototype.subscribe=async options=>{
      const key=btoa(String.fromCharCode(...options.applicationServerKey)).replaceAll('+','-').replaceAll('/','_').replaceAll('=','');
      if(key!==publicKey||!options.userVisibleOnly)throw Error('invalid subscription');
      issued=subscription();sessionStorage.setItem('kiana-push-fixture','1');
      return issued;
    };
  },{endpoint:server.endpoint,publicKey:server.publicKey});
  const p=await phone.newPage(),d=await browser.newPage({viewport:{width:1220,height:795},locale:'zh-CN'});
  const errors=[],signals=[];
  let desktopRefreshes=0,phoneRefreshes=0,phoneReadStatus=null;
  const pmUrl=browserOrigin+'/api/pm';
  p.on('response',response=>{
    if(response.url()===pmUrl&&response.request().method()==='GET')phoneReadStatus=response.status();
  });
  for(const page of [p,d])page.on('websocket',ws=>{
    if(ws.url().endsWith('/api/pm/watch'))ws.on('framereceived',frame=>{
      if(frame.payload==='refresh'){
        if(page===d)desktopRefreshes++;
        else phoneRefreshes++;
      }
      signals.push(frame.payload);
    });
  });
  for(const page of [p,d]){
    page.setDefaultTimeout(10000);
    page.on('pageerror',e=>errors.push(e.message));
  }
  const cdp=await phone.newCDPSession(p);
  await cdp.send('WebAuthn.enable');
  await cdp.send('WebAuthn.addVirtualAuthenticator',{options:{
    protocol:'ctap2',transport:'internal',hasResidentKey:true,hasUserVerification:true,
    isUserVerified:true,automaticPresenceSimulation:true,
  }});
  let registrationId;
  cdp.on('ServiceWorker.workerRegistrationUpdated',({registrations})=>{
    for(const r of registrations)if(r.scopeURL===browserOrigin+'/pm'&&!r.isDeleted)registrationId=r.registrationId;
  });
  await cdp.send('ServiceWorker.enable');
  server.bridge.deliver=async()=>{
    await cdp.send('ServiceWorker.deliverPushMessage',{origin:browserOrigin,registrationId,data:''});
  };
  const login=async page=>{
    await page.goto(browserOrigin+'/pm');
    await page.locator('#login').click();
    await page.locator('#composer').waitFor();
    await fits(page);
  };
  await login(p);await login(d);
  assert.equal(await p.evaluate(()=>Notification.permission),'granted','real notification permission');
  await shot(d,'desktop');await shot(p,'mobile');
  await waitFor(()=>registrationId);
  await p.locator('#settings').tap();
  await p.getByRole('button',{name:'开启浏览器通知'}).tap();
  await p.getByRole('button',{name:'关闭浏览器通知'}).waitFor();
  // The real settings entry writes only this browser's pause, warns when no
  // other subscription is known, and restores it after reconnect/cancellation.
  const localUntil=await p.evaluate(()=>{
    const d=new Date(Date.now()+3600000);
    return new Date(d.getTime()-d.getTimezoneOffset()*60000).toISOString().slice(0,16);
  });
  await p.locator('#push-pause-until').fill(localUntil);
  let warned=false;
  p.once('dialog',async dialog=>{warned=/可能错过到期提醒/.test(dialog.message());await dialog.accept();});
  await p.locator('#push-pause-start').click();
  await p.waitForFunction(()=>document.querySelector('#push-pause-info')?.textContent.includes('通知暂停至'));
  assert.equal(warned,true);
  assert.ok((await p.evaluate(async()=>(await (await fetch('/api/pm/push')).json()).pauseUntil))>Date.now());
  await p.reload();
  await p.locator('#composer').waitFor();
  await p.locator('#settings').tap();
  await p.waitForFunction(()=>document.querySelector('#push-pause-info')?.textContent.includes('通知暂停至'));
  await p.locator('#push-pause-end').click();
  await p.waitForFunction(()=>document.querySelector('#push-pause-info')?.textContent.includes('通知未暂停'));
  assert.equal((await p.evaluate(async()=>(await (await fetch('/api/pm/push')).json()).pauseUntil)),0);
  await p.locator('#close').tap();
  // Claiming a wake clears the queued event. Observe the service worker's
  // actual delivery without issuing a second claim or racing its ACK.
  const wakes=[];
  phone.on('response',response=>{
    if(response.request().serviceWorker()&&response.url()===pmUrl+'/push?wake=2&partial=1')wakes.push(response);
  });
  assert.equal(server.messages.length,0);
  const objective='生成签收单 <b>保持纯文本</b>';
  const api=async (...args)=>JSON.parse(await site.call(['work','pm',...args,'--json']));
  const phoneRefreshesBeforeSend=phoneRefreshes;
  const started=Date.now();
  const sent=await api('send',objective,'--project','gallery','--write','--accept','file:reviewed.md exists');
  await Promise.all([p,d].map(page=>page.getByText(objective,{exact:true}).first().waitFor()));
  assert.ok(Date.now()-started<2000,'terminal to both visible browsers in two seconds');
  assert.equal(await p.locator('#messages b').count(),0);
  await p.locator('nav [data-tab=active]').tap();
  await p.locator('#briefs .objective').waitFor();
  assert.equal(await p.locator('#briefs .objective').first().textContent(),objective);
  const notifications=()=>p.evaluate(async()=> (await (await navigator.serviceWorker.ready).getNotifications()).map(n=>({title:n.title,body:n.body,tab:n.data?.tab,instanceId:n.data?.instanceId})));
  await p.locator('nav [data-tab=needs]').tap();
  try{
    await p.getByRole('button',{name:'允许一次',exact:true}).waitFor({timeout:30000});
  }catch(error){
    const stages={workers:site.model.workers,pushRequests:server.messages.length,
      phoneRefreshes:phoneRefreshes-phoneRefreshesBeforeSend,phoneReadStatus,pageErrors:errors.length};
    const [serverState,phoneState]=await Promise.all([
      approvalSnapshot(server,owner,sent.tickets[0]?.taskId),
      p.evaluate(taskId=>{
        const queue=document.querySelector('#approval-queue');
        const task=view?.tickets.find(item=>item.taskId===taskId);
        const card=task?.approvals?.[0];
        const rendered=queue?.querySelector('[data-approval]');
        const buttons=[...queue?.querySelectorAll('button')||[]];
        return {hidden:document.hidden,
          needsSelected:document.querySelector('nav [data-tab=needs]')?.getAttribute('aria-pressed')==='true',
          queueVisible:!!queue?.getClientRects().length,
          language:['zh-CN','en'].includes(document.documentElement.lang)?document.documentElement.lang:'other',
          taskPresent:!!task,approvals:task?.approvals?.length??0,allowOnce:!!card?.allowOnce,
          renderedCurrent:!!card&&rendered?.dataset.approval===card.requestId,
          chineseAllow:buttons.some(button=>button.textContent==='允许一次'),
          englishAllow:buttons.some(button=>button.textContent==='Allow once'),
          visibleAllow:buttons.some(button=>['允许一次','Allow once'].includes(button.textContent)&&!!button.getClientRects().length),
        };
      },sent.tickets[0]?.taskId).catch(()=>null),
    ]);
    t.diagnostic('PM approval appearance: '+JSON.stringify({...stages,serverState,phoneState}));
    throw error;
  }
  // A fresh cloud task first advertises a legacy card. The capability
  // probe then makes the executor resend that request with its instance.
  // A slow first wake may find the legacy item already superseded.
  await waitFor(async()=>wakes.length>=2&&(await notifications()).some(n=>n.tab==='needs'&&n.instanceId));
  assert.deepEqual(server.messages,['/device-phone','/device-phone']);
  assert.equal(wakes.length,2);
  const approvals=await Promise.all(wakes.splice(0).map(response=>response.json()));
  const current=checkApprovalWakes(approvals,sent.tickets[0].taskId);
  const visible=await notifications();
  assert.equal(visible.length,1);
  assert.equal(visible[0].tab,'needs');
  assert.ok(visible[0].instanceId===current.instanceId);
  assert.ok(!JSON.stringify(visible).includes(objective));
  await shot(p,'approval');await fits(p);
  await p.getByRole('button',{name:'允许一次',exact:true}).tap();
  await d.locator('.filters [data-tab=needs]').click();
  await d.getByRole('button',{name:'允许一次',exact:true}).click();
  await d.locator('#decision').waitFor();
  const card=await api('status');
  assert.equal(card.tickets[0].approvals.length,1);
  assert.equal(card.tickets[0].taskId,sent.tickets[0].taskId);
  const {requestId,instanceId}=card.tickets[0].approvals[0];
  assert.ok(requestId===current.requestId&&instanceId===current.instanceId);
  await shot(p,'confirm');
  await p.locator('#review-body').evaluate(el=>el.scrollTop=el.scrollHeight);
  const beforeRefreshes=desktopRefreshes;
  let decisionPost='not-started';
  const desktopReads=[];
  const isDecisionPost=request=>request.url()===pmUrl&&request.method()==='POST';
  p.on('request',request=>{if(isDecisionPost(request))decisionPost='pending';});
  p.on('requestfailed',request=>{if(isDecisionPost(request))decisionPost='network-error';});
  p.on('response',response=>{if(isDecisionPost(response.request()))decisionPost=response.status();});
  d.on('response',response=>{
    if(response.url()===pmUrl&&response.request().method()==='GET')desktopReads.push(response.status());
  });
  // Claiming a wake clears the queued event. Observe the service worker's
  // actual delivery without issuing a second claim or racing its ACK.
  const wakes=[];
  phone.on('response',response=>{
    if(response.request().serviceWorker()&&response.url()===pmUrl+'/push?wake=2&partial=1')wakes.push(response);
  });
  await p.getByRole('button',{name:'确认允许一次'}).tap();
  try{
    await d.locator('#decision').waitFor({state:'hidden',timeout:2000});
  }catch(error){
    const stages={decisionPost,desktopRefreshes:desktopRefreshes-beforeRefreshes,desktopReads:[...desktopReads]};
    const phoneState=await p.evaluate(()=>({
      focused:document.hasFocus(),
      dialogOpen:document.querySelector('#decision')?.open,
      confirmDisabled:document.querySelector('#confirm')?.disabled,
      verificationCancelled:document.querySelector('#verify-status')?.hidden===false,
      verificationUnavailable:document.querySelector('#passkey-fallback')?.hidden===false,
    })).catch(()=>null);
    t.diagnostic('PM approval sync: '+JSON.stringify({...stages,phoneState}));
    throw error;
  }
  await waitFor(async()=> (await api('status')).tickets[0].state==='accepted',30000);
  assert.ok(signals.length>0);
  assert.deepEqual([...new Set(signals)],['refresh']);
  assert.equal(readFileSync(join(site.cwd,'reviewed.md'),'utf8'),'approved');
  await waitFor(async()=> (await notifications()).some(n=>n.tab==='history'));
  assert.equal(wakes.length,1);
  const delivery=await wakes[0].json();
  assert.equal(delivery.wakeClaimed,true);
  assert.equal(delivery.event,'accepted');
  assert.equal(delivery.urgent,null,'resolved approvals no longer redirect deliveries to the review tab');
  assert.equal(delivery.items.length,1);
  assert.ok(delivery.items[0].kind==='accepted'&&delivery.items[0].ticketId===sent.tickets[0].taskId);
  const completed=await notifications();
  assert.deepEqual(completed.map(n=>n.tab),['history']);
  assert.ok(!JSON.stringify(completed).includes(objective));
  assert.deepEqual(server.messages,['/device-phone','/device-phone','/device-phone']);
  await d.locator('.filters [data-tab=history]').click();
  await d.locator('#briefs').getByText('已验收',{exact:true}).waitFor();
  await shot(d,'complete');
  await p.locator('nav [data-tab=chat]').tap();
  await p.locator('#composer textarea').fill('查看进度');
  await p.locator('#send').tap();
  await d.locator('#messages .user').filter({hasText:'查看进度'}).waitFor();
  assert.equal((await api('status')).conversation.at(-2).text,'查看进度');
  await p.locator('#settings').tap();
  await p.locator('#logout').tap();
  await p.locator('#login').waitFor();
  assert.equal(await p.locator('#messages').textContent(),'');
  assert.equal(await p.locator('#composer textarea').inputValue(),'');
  assert.ok(await d.locator('#composer').isVisible());
  assert.deepEqual(errors,[]);
  await site.call(['daemon','stop']);assert.equal(await running.done,0);
});

test('mobile permissions reset per request, a fallback sync and account expiry clear private text',
  {skip:!process.env.KIANA_PLAYWRIGHT,timeout:100000},async t=>{
  const f=await startCloud(t);
  const {chromium}=await import(process.env.KIANA_PLAYWRIGHT);
  const browser=await chromium.launch(browserOptions);
  t.after(()=>browser.close());
  const ctx=await browser.newContext({viewport:{width:320,height:620},locale:'zh-CN',isMobile:true,hasTouch:true});
  await ctx.addInitScript(()=>{
    class NoSocket { constructor(){throw Error('offline transport');} }
    window.WebSocket=NoSocket;
  });
  const p=await ctx.newPage();
  p.setDefaultTimeout(8000);
  const errors=[];p.on('pageerror',e=>errors.push(e.message));
  await p.goto(f.origin+'/pm');
  await p.locator('#login').tap();await p.locator('#composer').waitFor();
  await fits(p);
  const manifest=await (await f.send('/pm.webmanifest')).json();
  assert.equal(manifest.start_url,'/pm');
  for(const icon of manifest.icons)assert.equal((await f.send(icon.src)).status,200);
  const phone=(await ctx.cookies()).find(c=>c.name==='kiana_session');
  const owner={cookie:phone.name+'='+phone.value};
  const call=data=>f.send('/api/pm',{...owner,data});
  const read=async()=>await (await call()).json();
  await p.locator('#scope').tap();
  await p.locator('#permission').selectOption('network');
  await p.locator('#criteria').fill('file:README.md exists');
  await p.locator('#options button[value=ok]').tap();
  await p.locator('#composer textarea').fill('远端检查');
  await p.locator('#send').tap();
  assert.ok((await p.locator('#review-body').textContent()).includes('联网'));
  assert.equal((await read()).tickets.length,0);
  await p.locator('#back').tap();
  await p.locator('#send').tap();
  await p.locator('#review-body').evaluate(el=>el.scrollTop=el.scrollHeight);
  await p.locator('#confirm').tap();
  await p.locator('#briefs .objective').waitFor();
  await fits(p);
  assert.equal((await read()).tickets[0].network,true);
  await p.locator('nav [data-tab=chat]').tap();
  assert.match(await p.locator('#scope').textContent(),/只读/);
  await call({id:'other_window',action:{type:'message',text:'有哪些项目'}});
  await p.locator('#messages').getByText('有哪些项目',{exact:true}).waitFor({timeout:2000});
  await p.locator('#composer textarea').fill('private draft');
  await ctx.clearCookies();
  await p.locator('#login').waitFor({timeout:3000});
  assert.equal(await p.locator('#composer textarea').inputValue(),'');
  assert.equal(await p.locator('#messages').textContent(),'');
  assert.equal(await p.locator('#briefs').textContent(),'');
  assert.deepEqual(errors,[]);
});
