import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { execFileSync } from 'node:child_process';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { startCloud } from './fixture.mjs';

const root = fileURLToPath(new URL('../',import.meta.url));
const prefix = '/api/notices';
const eventKey = 'fixture-only-event-channel-secret-001';
const mailKey = 'fixture-only-mail-delivery-secret-001';
const callbackKey = 'fixture-only-mail-callback-secret-001';
const originFor = server => 'http://127.0.0.1:'+server.address().port;

async function mailSink(t) {
  const seen = [];
  let rejectNext = false;
  const server = createServer(async (req,res)=>{
    const chunks = [];
    for await(const chunk of req) chunks.push(chunk);
    const record = JSON.parse(Buffer.concat(chunks).toString());
    if (req.headers.authorization !== 'Bearer '+mailKey) {
      res.writeHead(401).end(); return;
    }
    seen.push({record,id:req.headers['idempotency-key']});
    res.writeHead(rejectNext ? 503 : 202).end();
    rejectNext=false;
  });
  server.listen(0,'127.0.0.1');
  await once(server,'listening');
  t.after(()=>{server.closeAllConnections(); server.close();});
  return {seen, origin:originFor(server), fail:()=>{rejectNext=true;}};
}

function update(fixture,sql) {
  return execFileSync(process.execPath,[
    'node_modules/wrangler/bin/wrangler.js','d1','execute','DB','--local','--persist-to',fixture.state,
    '--config',fixture.config,'--command',sql,'--json',
  ], {cwd:root,timeout:60_000,encoding:'utf8'});
}

const onceDue = "UPDATE notice_delivery SET due_at=1 WHERE state='pending'";
test('verified recipient, grouped events, idempotent retries, ownership and complaints', {timeout:240000}, async t=>{
  const sink=await mailSink(t);
  const fixture=await startCloud(t,{
    KIANA_NOTICE_MAIL_URL:sink.origin,
    KIANA_NOTICE_MAIL_TOKEN:mailKey,
    KIANA_NOTICE_EVENT_TOKEN:eventKey,
    KIANA_NOTICE_CALLBACK_TOKEN:callbackKey,
    KIANA_NOTICE_LOCAL_ORIGIN:'http://127.0.0.1:1234',
  },undefined,true);
  const {send,browser,origin} = fixture;
  const owner=await browser(114,'/notices');
  const stranger=await browser(115);
  const account=(await (await send('/api/auth/status',owner)).json()).accountId;
  const call=(path, options)=>send(prefix+path,options);
  const hook=(path, token, data)=>call(path,{data,headers:{'X-Kiana-Notice-Token':token}});
  const event=(key,kind='billing_due')=>hook('/event',eventKey,{account,kind,event:key});
  const preferences=(category,inbox=true)=>call('/settings',{...owner,method:'PUT',data:{category,inbox,email:true,push:false}});
  const tick=async()=>{
    const response=await fetch(origin+'/__scheduled?cron=*/15+*+*+*+*');
    assert.equal(response.status,200,await response.text());
  };
  assert.equal((await preferences('security',false)).status,400);
  assert.equal((await preferences('billing',false)).status,400);
  assert.equal((await preferences('action')).status,204);
  assert.equal((await preferences('billing')).status,204);
  assert.equal((await hook('/event','invalid',{account,kind:'billing_due',event:'x'})).status,404);
  const dst='fixture@example.invalid';
  const add=await call('/emails',{...owner,data:{address:dst}});
  assert.equal(add.status,202);
  const {id}=await add.json();
  assert.equal(sink.seen.length,1);
  const verification=sink.seen[0].record;
  assert.equal(verification.language,'zh-CN');
  const code=verification.text.match(/#verify=([A-Za-z0-9_-]{43})/)[1];
  assert.equal((await call('/emails/verify',{...stranger,data:{token:code}})).status,410);
  assert.equal((await event('raw-action-id-that-must-not-appear','invitation')).status,204);
  update(fixture,onceDue);
  await tick();
  assert.equal(sink.seen.length,1);
  assert.equal((await call('/emails/verify',{...owner,data:{token:code}})).status,204);
  assert.equal((await call('/emails/verify',{...owner,data:{token:code}})).status,410);
  assert.equal((await call('/emails',{...owner,method:'PUT',data:{id}})).status,204);
  update(fixture,"UPDATE console_preferences SET language='en'; INSERT INTO console_preferences(account_id,language) SELECT id,'en' FROM accounts ON CONFLICT(account_id) DO UPDATE SET language='en'".replace("FROM accounts ON","FROM accounts WHERE 1 ON"));

  const firstEvent='raw-billing-id-that-must-not-appear';
  for(const key of [firstEvent,firstEvent,'another-event-in-the-same-bucket']) {
    assert.equal((await event(key)).status,204);
  }
  const inbox=await (await call('?category=billing',owner)).json();
  assert.equal(inbox.items.length,2);
  assert.equal((await call('/read',{...stranger,data:{id:inbox.items[0].id}})).status,404);
  assert.equal((await call('/read',{...owner,data:{id:inbox.items[0].id}})).status,204);
  update(fixture,onceDue);
  sink.fail();
  await tick();
  assert.equal(sink.seen.length,2);
  const retrying=await (await call('/settings',owner)).json();
  assert.ok(retrying.delivery.some(row=>row.result==='temporary'));
  update(fixture,onceDue);
  await tick();
  await tick();
  assert.equal(sink.seen.length,3);
  assert.equal(sink.seen[1].id,sink.seen[2].id);
  const delivery=sink.seen[2].record;
  assert.equal(delivery.to,dst);
  assert.equal(delivery.language,'en');
  assert.doesNotMatch(JSON.stringify(delivery),/raw-billing|another-event|#verify=|fixture-only-/);

  assert.equal((await hook('/mail-callback',callbackKey,{address_id:id,kind:'complaint'})).status,204);
  const suppressed=await (await call('/settings',owner)).json();
  assert.equal(suppressed.emails[0].blockedReason,'complaint');
  assert.equal(suppressed.emails[0].billing,0);
  assert.equal((await call('/emails',{...owner,method:'DELETE',data:{id}})).status,204);
  assert.equal((await call('/emails',{...owner,data:{address:dst}})).status,409);
});

test('mail is disabled by default and expired deliveries do not reach a provider',{timeout:120000},async t=>{
  const fixture=await startCloud(t,{},undefined,true);
  const owner=await fixture.browser(116);
  const account=(await (await fixture.send('/api/auth/status',owner)).json()).accountId;
  const configuration=await (await fixture.send(prefix+'/settings',owner)).json();
  assert.equal(configuration.mailEnabled,false);
  const unavailable=await fixture.send(prefix+'/emails',{...owner,data:{address:'fixture@example.invalid'}});
  assert.equal(unavailable.status,503);
  update(fixture,`INSERT INTO notice_delivery(account_id,category,channel,closed_at,due_at)
    VALUES('${account}','billing','email',1,1)`);
  assert.equal((await fetch(fixture.origin+'/__scheduled?cron=*/15+*+*+*+*')).status,200);
  const latest=await (await fixture.send(prefix+'/settings',owner)).json();
  assert.ok(latest.delivery.some(row=>row.result==='expired'));
});

test('quiet zone survives old client saves and reschedules only quiet-delayed jobs', {timeout:120000}, async t=>{
  const fixture=await startCloud(t,{},undefined,true);
  const owner=await fixture.browser(117);
  const account=(await (await fixture.send('/api/auth/status',owner)).json()).accountId;
  const save=data=>fixture.send(prefix+'/settings',{...owner,method:'PUT',data});
  assert.equal((await save({start:1320,end:480,offset:-240,mode:'local',timezone:'America/New_York'})).status,204);
  const first=await (await fixture.send(prefix+'/settings',owner)).json();
  assert.equal(first.quiet.timezone,'America/New_York');
  assert.ok(first.quiet.nextStart>0 && first.quiet.nextEnd>0);
  assert.equal((await save({start:1320,end:480,offset:-300})).status,409);
  assert.equal((await (await fixture.send(prefix+'/settings',owner)).json()).quiet.timezone,'America/New_York');
  assert.equal((await save({start:1320,end:480,offset:0,mode:'local',timezone:'not/a-zone'})).status,400);
  const now=Date.now();
  update(fixture,`INSERT INTO notice_delivery(account_id,category,channel,closed_at,due_at,quiet_original_due)
    VALUES('${account}','action','email',${now-1000},${now+3600000},${now-500});
    INSERT INTO notice_delivery(account_id,category,channel,closed_at,due_at,quiet_original_due)
    VALUES('${account}','billing','email',1,${now+3600000},1)`);
  assert.equal((await save({start:null,end:null,offset:0,mode:'fixed'})).status,204);
  const rows=JSON.parse(update(fixture,`SELECT category,due_at,quiet_original_due,state FROM notice_delivery WHERE account_id='${account}' ORDER BY category`))[0].results;
  assert.ok(rows[0].due_at>=now && rows[0].due_at<now+3600000);
  assert.equal(rows[0].quiet_original_due,null);
  assert.equal(rows[1].due_at,now+3600000);
  assert.equal(rows[1].state,'pending');
  assert.equal((await (await fixture.send(prefix+'/settings',owner)).json()).quiet.timezone,null);
});

test('concurrent sweeps do not duplicate a rescheduled email', {timeout:120000}, async t=>{
  const sink=await mailSink(t);
  const fixture=await startCloud(t,{KIANA_NOTICE_MAIL_URL:sink.origin,KIANA_NOTICE_MAIL_TOKEN:mailKey,
    KIANA_NOTICE_LOCAL_ORIGIN:'http://127.0.0.1:1234'},undefined,true);
  const owner=await fixture.browser(118);
  const account=(await (await fixture.send('/api/auth/status',owner)).json()).accountId;
  const now=Date.now();
  update(fixture,`INSERT INTO notice_preferences(account_id,category,inbox,email,push) VALUES('${account}','action',1,1,0);
    INSERT INTO notice_emails(account_id,id,address,created_at,verified_at,billing) VALUES('${account}','fixture','fixture@example.invalid',${now-1000},${now-1000},0);
    INSERT INTO notice_delivery(account_id,category,channel,closed_at,due_at,quiet_original_due) VALUES('${account}','action','email',${now-1000},${now+3600000},${now-500})`);
  const saved=await fixture.send(prefix+'/settings',{...owner,method:'PUT',data:{start:null,end:null,offset:0,mode:'fixed'}});
  assert.equal(saved.status,204);
  const tick=()=>fetch(fixture.origin+'/__scheduled?cron=*/15+*+*+*+*');
  const ticks=await Promise.all([tick(),tick()]);
  assert.deepEqual(ticks.map(r=>r.status),[200,200]);
  assert.equal(sink.seen.length,1);
});

test('opted-in progress email batches quiet windows and rechecks unread events', {timeout:240000}, async t=>{
  const sink=await mailSink(t);
  const fixture=await startCloud(t,{
    KIANA_NOTICE_MAIL_URL:sink.origin,
    KIANA_NOTICE_MAIL_TOKEN:mailKey,
    KIANA_NOTICE_LOCAL_ORIGIN:'http://127.0.0.1:1234',
  },undefined,true);
  const {send,browser,origin}=fixture;
  const owner=await browser(217,'/notices');
  const account=(await (await send('/api/auth/status',owner)).json()).accountId;
  const settings=data=>send(prefix+'/settings',{...owner,method:'PUT',data});
  assert.equal((await settings({category:'progress',inbox:true,email:true,push:false})).status,204);
  assert.equal((await settings({unread_progress_email:true})).status,204);
  update(fixture,`INSERT INTO notice_emails(account_id,id,address,created_at,verified_at)
    VALUES('${account}','fixture-unread','fixture-unread@example.invalid',1,1)`);
  const tick=async()=>assert.equal((await fetch(origin+'/__scheduled?cron=*/15+*+*+*+*')).status,200);
  const now=Date.now();
  const utcMinute=Math.floor(now/60000)%1440;
  assert.equal((await settings({start:(utcMinute+1439)%1440,end:(utcMinute+2)%1440,offset:0})).status,204);
  for(let i=1;i<=3;i++) update(fixture,`INSERT INTO notice_events(account_id,category,kind,source_id,at_ms,in_inbox)
    VALUES('${account}','progress','task_progress','fixture-${i}',${now-i*1800000},1)`);
  await tick();
  assert.equal(sink.seen.length,0);
  const inbox=await (await send(prefix+'?category=progress',owner)).json();
  for(const item of inbox.items.slice(0,2)) assert.equal((await send(prefix+'/read',{...owner,data:{id:item.id}})).status,204);
  assert.equal((await settings({start:null,end:null,offset:0})).status,204);
  await tick();
  assert.equal(sink.seen.length,1);
  await tick();
  assert.equal(sink.seen.length,1);
  // A late event in a frozen window is not consumed by the previous batch.
  update(fixture,`INSERT INTO notice_events(account_id,category,kind,source_id,at_ms,in_inbox)
    VALUES('${account}','progress','task_progress','fixture-late',${now-1800000},1)`);
  await tick();
  assert.equal(sink.seen.length,2);
  assert.notEqual(sink.seen[0].id,sink.seen[1].id);
});
