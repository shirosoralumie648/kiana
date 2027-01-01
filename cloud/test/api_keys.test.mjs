import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {setTimeout as delay} from 'node:timers/promises';
import {test} from 'node:test';
import {fileURLToPath} from 'node:url';
import {setup} from './model_fixture.mjs';

const endpoint='/api/account/keys';
const chat='/v1/chat/completions';
const say=(text='hello',stream=false)=>({model:'sky-chat',messages:[{role:'user',content:text}],stream});
const create=(name,fields={})=>({action:'create',name,expiresAt:Date.now()+3600000,...fields});

async function consoleUser(f,user) {
  const session=await f.browser(user,'/keys');
  assert.equal(session.location,'/keys');
  const {accountId}=await (await f.send('/api/auth/status',session)).json();
  const options={cookie:session.cookie,headers:{'X-Kiana-Account':accountId}};
  const edit=data=>f.send(endpoint,{...options,data});
  const change=async data=>{
    const r=await edit(data);
    assert.equal(r.status,200,'key operation '+data.action);
    assert.match(r.headers.get('cache-control'),/no-store/);
    return r.json();
  };
  const list=async()=> (await (await f.send(endpoint,options)).json()).keys;
  return {session,options,edit,change,list};
}

test('script credentials are owner-bound, scoped, audited and rotatable', {timeout:140000}, async t=>{
  const f=await setup(t,50);
  const owner=await consoleUser(f,61),other=await consoleUser(f,62);
  const key=await owner.change(create('builder',{models:['sky-chat'],dailyLimit:4}));
  assert.match(key.key,/^kiana_sk_v1_[A-Za-z0-9_-]{43}$/u);
  const auth={token:key.key};
  assert.equal((await f.send(endpoint,{...owner.session,data:create('missing binding')})).status,403);
  assert.equal((await owner.edit(create('unknown',{models:['nonexistent']}))).status,400);
  assert.equal((await owner.edit(create('past',{expiresAt:1}))).status,400);
  assert.equal((await owner.edit(create('zero',{dailyLimit:0}))).status,400);
  assert.deepEqual(await other.list(),[]);
  assert.equal((await other.edit({action:'delete',id:key.id})).status,404);
  for (const path of ['/api/pm','/api/pm/approvals','/api/devices','/api/backups',
      '/api/mesh/relay','/api/auth/status','/api/auth/device/start','/api/account/export',
      '/api/account/security',endpoint,'/api/usage','/api/usage/quota','/api/requests']) {
    assert.equal((await f.send(path,{...auth,...owner.options})).status,403,path);
  }
  assert.equal((await f.send('/api/auth/device/start',{...auth,data:{}})).status,403);
  assert.equal((await f.send('/api/pm',{...owner.session,headers:{'x-api-key':key.key}})).status,403);
  assert.equal((await f.send(chat,{...auth,data:say(),headers:{'x-goog-api-key':key.key}})).status,401);
  assert.equal((await f.send('/v1/responses',{...auth,data:{model:'sky-responses',input:'hi'}})).status,403);
  assert.equal(f.calls.length,0);
  const first=await f.send(chat,{...auth,data:say()});
  assert.equal(first.status,200);
  await first.json();
  const active=(await owner.list())[0];
  assert.equal(active.allowWebSearch,0);
  assert.equal(active.today,1);
  assert.equal(active.month,1);
  assert.ok(active.lastUsedAt>=active.createdAt);
  assert.ok(key.key.startsWith(active.prefix));
  assert.equal(JSON.stringify(active).includes(key.key),false);
  assert.equal(JSON.stringify(f.calls).includes(key.key),false);
  const rotated=await owner.change({action:'rotate',id:key.id,overlapMs:1800});
  assert.notEqual(rotated.id,key.id);
  assert.equal((await f.send(chat,{...auth,data:say()})).status,200);
  assert.equal((await owner.edit({action:'rotate',id:key.id,overlapMs:1})).status,409);
  const stream=await f.send(chat,{token:rotated.key,data:say('SLOW_FIRST_FIXTURE',true)});
  assert.equal(stream.status,200);
  await owner.change({action:'disable',id:rotated.id});
  assert.match(await stream.text(),/\[DONE\]/u);
  assert.equal((await f.send(chat,{token:rotated.key,data:say()})).status,401);
  await delay(1900);
  assert.equal((await f.send(chat,{...auth,data:say()})).status,401);
  await owner.change({action:'delete',id:key.id});
  const audit=await (await f.send('/api/account/security',owner.session)).json();
  for(const kind of ['api_key_created','api_key_rotated','api_key_disabled','api_key_deleted'])
    assert.ok(audit.events.some(event=>event.kind===kind),kind);
  const searchKey=await owner.change(create('searcher',{allowWebSearch:true}));
  const searchRotated=await owner.change({action:'rotate',id:searchKey.id,overlapMs:1});
  const searchList=(await owner.list()).find(item=>item.id===searchRotated.id);
  assert.equal(searchList.allowWebSearch,1);
  assert.equal(JSON.stringify(searchKey).includes('allowWebSearch'),false);
  assert.equal((await owner.edit(create('bad search',{allowWebSearch:'yes'}))).status,400);
  await owner.change({action:'delete',id:searchRotated.id});
  const logs=await (await f.send('/api/requests?key='+key.id,owner.session)).json();
  assert.equal(logs.rows.length,3);
  assert.ok(logs.rows.every(row=>row.apiKeyId===key.id&&row.source==='api_key'));
  assert.deepEqual((await (await f.send('/api/requests?key='+key.id,other.session)).json()).rows,[]);
  const exported=await Promise.all(['usage','security','settings'].map(async section=>
    (await f.send('/api/account/export?section='+section,owner.session)).text()));
  const output=JSON.stringify([audit,logs,exported,f.log(),await owner.list()]);
  for (const value of [key.key,rotated.key]) assert.equal(output.includes(value),false);
});

test('a key cap and the account cap are atomic for 100 concurrent calls', {timeout:140000}, async t=>{
  const f=await setup(t,6);
  const user=await consoleUser(f,64);
  const k=await user.change(create('limited',{dailyLimit:4}));
  const k2=await user.change(create('usage reader',{usageRead:true}));
  const send=async token=>{
    const r=await f.send(chat,{token,data:say()});
    const body=await r.json();
    return r.ok?'ok':(body.error.code??body.error);
  };
  const outcomes=await Promise.all(Array.from({length:100},()=>send(k.key)));
  assert.equal(outcomes.filter(value=>value==='ok').length,4);
  assert.equal(outcomes.filter(value=>value==='api_key_limit').length,96);
  assert.equal(await send(k2.key),'ok');
  assert.equal((await f.send('/api/usage',{token:k2.key})).status,200);
  assert.equal((await f.send('/api/usage/quota',{token:k2.key})).status,200);
  assert.equal((await f.send('/api/usage/quota/soft',{token:k2.key,method:'PUT',data:{}})).status,403);
  assert.equal(await send(k2.key),'ok');
  assert.equal(await send(k2.key),'kiana_daily_limit');
  assert.equal(f.calls.length,6);
});

test('official OpenAI Chat and Responses, Anthropic and Gemini SDKs use the same scoped key',
  {timeout:140000,skip:!process.env.KIANA_SDK_PYTHON},async t=>{
    const f=await setup(t,10);
    const user=await consoleUser(f,65);
    const key=await user.change(create('SDK test'));
    const script=fileURLToPath(new URL('./hosted_sdk_clients.py',import.meta.url));
    const child=spawn(process.env.KIANA_SDK_PYTHON,['-B',script,f.origin],{
      env:{PATH:process.env.PATH,NO_PROXY:'*',PYTHONUTF8:'1'},stdio:['pipe','pipe','pipe'],timeout:60000});
    let output='';
    child.stdout.on('data',s=>{output+=s;});
    child.stderr.on('data',s=>{output+=s;});
    child.stdin.end(key.key);
    const [status]=await once(child,'close');
    assert.equal(status,0,output.replaceAll(key.key,'[redacted]').slice(-1400));
    assert.equal(f.calls.length,4);
    assert.equal(JSON.stringify(f.calls).includes(key.key),false);
  });

test('key settings work on a narrow display and forget the one-time secret',
  {timeout:140000,skip:!process.env.KIANA_PLAYWRIGHT},async t=>{
    const f=await setup(t);
    const owner=await consoleUser(f,72);
    const {chromium}=await import(process.env.KIANA_PLAYWRIGHT);
    const browser=await chromium.launch(process.env.KIANA_CHROME?{executablePath:process.env.KIANA_CHROME}:{});
    t.after(()=>browser.close());
    const context=await browser.newContext({viewport:{width:320,height:780}});
    const [name,value]=owner.session.cookie.split('=');
    await context.addCookies([{name,value,url:f.origin}]);
    const page=await context.newPage();
    const errors=[];
    page.on('pageerror',err=>errors.push(err.name));
    page.on('dialog',dialog=>dialog.accept());
    await page.goto(f.origin+'/settings');
    await page.locator('#manage-keys').click();
    await page.locator('[name=name]').fill('Browser CI');
    await page.locator('[name=models]').fill('sky-chat');
    await page.locator('[name=limit]').fill('12');
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    await page.locator('#create-key button').click();
    await page.locator('#reveal[open]').waitFor();
    assert.equal(await page.evaluate(()=>{
      const key=document.getElementById('secret').textContent;
      return key.startsWith('kiana_sk_v1_')&&!JSON.stringify([localStorage,sessionStorage]).includes(key);
    }),true);
    await page.locator('#reveal form button').click();
    await page.waitForFunction(()=>document.getElementById('secret').textContent==='');
    await page.locator('#key-list a').click();
    await page.waitForLoadState('load');
    assert.deepEqual(errors,[]);
    const keyId=(await owner.list())[0].id;
    assert.equal(new URL(page.url()).searchParams.get('key'),keyId);
    assert.equal(await page.locator('#key').inputValue(),keyId);
    await page.goto(f.origin+'/keys');
    await page.getByRole('button',{name:'轮换'}).click();
    await page.locator('#rotate-key [name=hours]').fill('0');
    // Close the reveal before the replacement list arrives. The old key must
    // no longer offer actions, even if that request is still in flight.
    const previous=Promise.withResolvers();
    const submit=Promise.withResolvers();
    const refresh=Promise.withResolvers();
    let first=true;
    await page.route('**'+endpoint,async route=>{
      if(route.request().method()==='POST')await submit.promise;
      else if(first){first=false;await previous.promise;}
      else await refresh.promise;
      await route.continue();
    });
    const keyRequest=method=>page.waitForRequest(req=>req.url()===f.origin+endpoint&&req.method()===method);
    try {
      // A refresh started on tab focus must not re-enable the old buttons
      // when its response arrives during a rotation.
      const stale=keyRequest('GET');
      await page.evaluate(()=>document.dispatchEvent(new Event('visibilitychange')));
      const oldRequest=await stale;
      const rotation=keyRequest('POST');
      await page.locator('#rotate-key button[type=submit]').click();
      await rotation;
      previous.resolve();
      await (await oldRequest.response()).finished();
      await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))));
      assert.equal(await page.locator('#key-list button:enabled').count(),0);
      assert.equal(await page.locator('#create-key button').isDisabled(),true);
      submit.resolve();
      await page.locator('#reveal[open]').waitFor();
      await page.locator('#reveal form button').click();
      await page.waitForFunction(()=>document.getElementById('secret').textContent==='');
      assert.equal(await page.locator('#key-list button').count(),0);
      assert.equal(await page.locator('#create-key button').isDisabled(),true);
    } finally {
      previous.resolve();
      submit.resolve();
      refresh.resolve();
    }
    await page.getByRole('button',{name:'停用'}).click();
    await page.getByText('Browser CI · 已停用',{exact:true}).waitFor();
    await page.getByRole('button',{name:'删除'}).first().click();
    await page.waitForFunction(()=>document.querySelectorAll('#key-list article').length===1);
    assert.deepEqual(errors,[]);
  });
