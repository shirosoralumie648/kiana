import { test } from 'node:test';
import assert from 'node:assert/strict';
import { startCloud } from './fixture.mjs';

test('phone pairs only after explicit review and cannot approve twice',
      {skip: !process.env.KIANA_PLAYWRIGHT, timeout:150000},async t=>{
  const cloud=await startCloud(t);
  const { chromium }=await import(process.env.KIANA_PLAYWRIGHT);
  const chrome=await chromium.launch({executablePath:process.env.KIANA_CHROME,headless:true});
  t.after(()=>chrome.close());
  const ctx=await chrome.newContext({viewport:{width:360,height:740},isMobile:true,hasTouch:true});
  const p=await ctx.newPage();
  const errors=[];
  p.on('pageerror',e=>errors.push(e.message));
  const start=await cloud.send('/api/auth/device/start',{data:{persistent:true,name:'开发电脑',os:'linux'}});
  const {verification_uri_complete, device_code, user_code}=await start.json();
  await p.goto(verification_uri_complete);
  await p.locator('#signin').tap();
  await p.locator('#review').waitFor({state:'visible'});
  assert.equal(await p.locator('#status').textContent(),user_code);
  assert.match(await p.locator('#device').textContent(),/开发电脑/);
  assert.equal(await p.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth),true);
  const poll=()=>cloud.send('/api/auth/device/poll',{data:{device_code}});
  assert.equal((await poll()).status,202);
  await p.locator('#approve').tap();
  await p.locator('#done').waitFor({state:'visible'});
  assert.equal((await poll()).status,200);
  assert.equal((await poll()).status,410);
  assert.ok(!(await p.content()).includes(device_code));
  await p.goto(cloud.origin+'/usage');
  await p.locator('#stats').waitFor({state:'visible'});
  assert.equal(await p.locator('#requests').textContent(),'0');
  assert.equal(await p.locator('#limit').textContent(),'100');
  await p.locator('#refresh').tap();
  await p.locator('#stats').waitFor({state:'visible'});
  assert.equal(await p.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth),true);
  const owner=await cloud.browser();
  const backup=await cloud.enroll(owner.cookie,'backup device');
  // This page intentionally has access only to timestamps.
  const stream='1'.repeat(64);
  const upload=await cloud.send('/api/backups/'+stream+'/0',{token:backup.token,method:'PUT',
    headers:{'content-type':'application/octet-stream','x-kiana-vault':'2'.repeat(64),
      'x-kiana-project':'3'.repeat(64),'x-kiana-previous':'0'.repeat(64),
      'x-kiana-tag':'4'.repeat(64),'x-kiana-final':'1'},
    body:Buffer.concat([Buffer.from('KBA1'),Buffer.alloc(64,5)])});
  assert.equal(upload.status,201);
  await p.getByRole('link',{name:'加密备份'}).tap();
  await p.locator('time').waitFor();
  assert.ok(Date.parse(await p.locator('time').getAttribute('datetime'))>0);
  assert.ok(!(await p.content()).includes(stream));
  assert.equal(await p.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth),true);
  assert.deepEqual(errors,[]);
});
