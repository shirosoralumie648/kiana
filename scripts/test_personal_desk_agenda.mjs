// Real local CLI and browser, disposable profiles, loopback provider only.
import assert from 'node:assert/strict';
import { execFile, spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdir, readdir, rename } from 'node:fs/promises';
import test from 'node:test';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';
import { promisify } from 'node:util';
import { fixture, textContent } from './personal_desk_fixture.mjs';

async function desk(t) {
  const run = await fixture(t,input=>{
    const body = textContent(input);
    if (body.includes('<personal-agenda ')) return '可以先核对取票的时间，再安排其他事项。';
    return '项目进度待核对。';
  });
  const agenda = command => run.cli('-p','/work agenda ' + command);
  return {...run,agenda};
}

test('offline tour isolates an already configured host and removes the temporary profile on exit', {
  timeout:120000, skip:!process.env.KIANA_PLAYWRIGHT || !process.env.KIANA_CHROME || process.platform === 'win32',
}, async t => {
  const {binary,env,cwd,cli,requests} = await fixture(t);
  const temp = join(env.HOME,'tour');
  await mkdir(temp);
  const tour = spawn('python3',[join(import.meta.dirname,'try_personal_desk.py'),'--kiana',binary],
    {cwd,env:{...env,TMPDIR:temp},stdio:['ignore','ignore','pipe']});
  const done = once(tour,'exit');
  let log = '';
  tour.stderr.setEncoding('utf8');
  tour.stderr.on('data', chunk=>{log+=chunk;});
  try {
    const urlPattern = /http:\/\/127\.0\.0\.1:\d+\/#([a-f0-9]{64})/;
    for (let n=0;n<600 && tour.exitCode==null && !urlPattern.test(log);n++) await delay(100);
    const found = urlPattern.exec(log);
    assert.ok(found,log.replace(/#[^\s]+/g,'[redacted]').slice(-400));
    const endpoint = new URL(found[0]).origin + '/api/desk';
    assert.equal((await fetch(endpoint)).status,401);
    const auth = {authorization:'Bearer ' + found[1]};
    const read = async () => (await fetch(endpoint,{headers:auth})).json();
    const {model,execution,portfolio} = await read();
    assert.equal(model,null);
    assert.equal(execution,null);
    assert.deepEqual(portfolio.projects,['gallery','journal']);
    const gallery = portfolio.tickets.find(row=>row.project==='gallery');
    const journal = portfolio.tickets.find(row=>row.project==='journal');
    assert.deepEqual(journal.waitingFor,[gallery.id]);
    const {chromium} = await import(pathToFileURL(process.env.KIANA_PLAYWRIGHT));
    const browser = await chromium.launch({headless:true,executablePath:process.env.KIANA_CHROME});
    t.after(()=>browser.close());
    const page = await browser.newPage({viewport:{width:1360,height:860},locale:'zh-CN'});
    const errors=[];
    page.on('pageerror',e=>errors.push(e.message));
    page.setDefaultTimeout(10000);
    await page.goto(found[0]);
    await page.waitForSelector('#connection.ready');
    const card = page.locator('details[data-id="' + journal.id + '"]');
    await card.locator('summary').click();
    assert.match(await card.innerText(),/等待前置/);
    const prerequisite = card.getByRole('button',{name:/查看前置 · gallery · 待接单/});
    assert.ok((await prerequisite.innerText()).includes(gallery.id));
    assert.ok((await prerequisite.innerText()).includes(gallery.objective));
    if (process.env.KIANA_DESK_SCREENSHOTS) {
      await page.screenshot({path:join(process.env.KIANA_DESK_SCREENSHOTS,'tour.png')});
    }
    const draft = page.locator('#composer textarea');
    await draft.fill('保留未发送的草稿');
    const upstream = page.locator('details[data-id="' + gallery.id + '"]');
    await prerequisite.click();
    assert.ok(await upstream.evaluate(el=>el.open && el.querySelector('summary')===document.activeElement));
    await page.setViewportSize({width:390,height:844});
    await page.locator('#projects-tab').click();
    await page.locator('#projects').getByText('journal',{exact:true}).click();
    assert.equal(await upstream.count(),0);
    await prerequisite.click();
    assert.equal(await page.locator('#projects [aria-pressed=true]').innerText(),'全部');
    assert.ok(await upstream.evaluate(el=>el.open && el.querySelector('summary')===document.activeElement));
    assert.ok(await page.locator('#briefs').evaluate(el=>el.scrollWidth<=el.clientWidth+1));
    await page.locator('#chat-tab').click();
    assert.equal(await draft.inputValue(),'保留未发送的草稿');
    await page.locator('#local-agenda').click();
    const row = page.locator('#settings-body .agenda-item').filter({hasText:'出发前取返程票'});
    await row.getByText('标为完成').click();
    await row.getByText('恢复待办').waitFor();
    assert.ok((await read()).portfolio.tickets.every(row=>row.state==='queued'));
    assert.deepEqual(errors,[]);
    await page.close();
  } finally {
    if (tour.exitCode==null) tour.kill('SIGINT');
    assert.deepEqual(await done,[0,null]);
  }
  assert.deepEqual(await readdir(temp),[]);
  assert.equal(JSON.parse(await cli('home','--json')).ready,false);
  assert.equal(requests.length,0);
});

test('errands need no project and enter only an explicit read-only agenda request', {
  timeout:120000,
}, async t => {
  const {agenda,cli,open,close,requests} = await desk(t);
  const created = await agenda('add 今天 出门取票 PRIVATE_TODAY');
  assert.match(created,/#1/);
  await agenda('add 明天 替换标签 PRIVATE_TOMORROW');
  await agenda('add - 收好凭证 PRIVATE_LATER');
  await agenda('done 3');
  assert.match(await agenda(''),/已完成.*PRIVATE_LATER/);
  await assert.rejects(agenda('add 2027-02-29 Bad'));
  assert.equal(requests.length,0);
  assert.deepEqual(JSON.parse(await cli('portfolio','--json')).tickets,[]);
  await cli('link','gallery');
  await cli('dispatch','gallery','PROJECT_ONLY','--accept','file:README.md exists');
  await cli('desk','-p','/work personal set 我的安排 MEMORY_ONLY');
  let web = await open();
  const send = async text => web.post('turn',{text,revision:(await web.read()).revision});
  assert.equal((await web.query('/api/agenda')).status,404);
  assert.equal((await send('我的安排 今天')).status,403);
  assert.equal((await web.post('settings',{action:'agenda',revision:0,version:4,change:{op:'remove',id:1}})).status,404);
  assert.equal(requests.length,0);
  await close();
  web = await open('--personal-settings');
  const data = async () => (await web.query('/api/agenda')).json();
  const list = await data();
  assert.equal(list.items.length,3);
  assert.equal(list.items[0].due,list.today);
  assert.equal(list.items.at(-1).due,null);
  assert.doesNotMatch(JSON.stringify(await web.read()),/PRIVATE_/);
  assert.doesNotMatch(JSON.stringify(await (await web.query('/api/settings')).json()),/PRIVATE_/);
  assert.equal(requests.length,0);
  assert.equal((await send('gallery 目前还有什么？')).status,202);
  await web.idle();
  assert.match(textContent(requests.at(-1)),/PROJECT_ONLY/);
  assert.doesNotMatch(textContent(requests.at(-1)),/PRIVATE_|MEMORY_ONLY/);
  assert.equal((await send('我的安排 今天，如何排序？')).status,202);
  await web.idle();
  const turn = requests.at(-1);
  assert.match(textContent(turn),/PRIVATE_TODAY/);
  assert.doesNotMatch(textContent(turn),/MEMORY_ONLY|PRIVATE_TOMORROW|PRIVATE_LATER|PROJECT_ONLY|项目进度待核对/);
  assert.equal(turn.tools?.length ?? 0,0);
  assert.equal((await send('gallery 现在呢？')).status,202);
  await web.idle();
  const other = requests.at(-1);
  assert.doesNotMatch(textContent(other),/PRIVATE_|先核对取票的时间|如何排序/);
  assert.ok(other.tools.some(t=>t.function.name==='dispatch_project'));
  assert.equal((await send('我的待办')).status,202);
  await web.idle();
  assert.match(textContent(requests.at(-1)),/PRIVATE_TOMORROW/);
  assert.doesNotMatch(textContent(requests.at(-1)),/PRIVATE_LATER|PROJECT_ONLY/);
  const revision=(await web.read()).revision;
  const payload = {action:'agenda',revision,version:list.version,change:{op:'change',id:1,due:null,text:'重新取票'}};
  assert.equal((await web.post('settings',{...payload,profile:'someone-else'})).status,400);
  assert.equal((await web.post('settings',payload,'https://unrelated.invalid')).status,403);
  assert.equal((await web.post('settings',payload)).status,200);
  assert.equal((await web.post('settings',payload)).status,409);
  assert.equal((await web.post('settings',{...payload,revision:(await web.read()).revision})).status,409);
  assert.equal((await data()).items.find(i=>i.id===1).text,'重新取票');
  await close();
  await agenda('remove 1');
  assert.doesNotMatch(await agenda(''), /重新取票|PRIVATE_TODAY/);
  assert.equal(requests.length,4);
  web = await open();
  assert.doesNotMatch(JSON.stringify(await web.read()),/PRIVATE_|如何排序|取票的时间|我的待办/);
});

test('a named private conversation returns after a project switch and stops at a correction', {
  timeout:120000,
}, async t => {
  let n = 0;
  const {cli,open,close,requests} = await fixture(t, req => {
    const prompt = JSON.stringify(req.messages.at(-1).content);
    return prompt.includes('私事') ? 'PRIVATE_REPLY_' + (++n) : 'PUBLIC_REPLY';
  });
  const run = text => cli('-p',text);
  await cli('link','gallery');
  await cli('dispatch','gallery','PROJECT_ONLY','--accept','file:README.md exists');
  await run('/work personal set 出行 PRIVATE_TRAIN_1');
  await run('/work personal set 出行预算 PRIVATE_COST');
  const ask = async text => {
    await run(text);
    const req = requests.at(-1);
    assert.equal(req.tools?.length ?? 0,0);
    assert.doesNotMatch(textContent(req),/PROJECT_ONLY|PUBLIC_REPLY|linkedProjects|dispatch_project:/);
    return textContent(req);
  };
  const first = await ask('私事 出行 FIRST_QUESTION，出行预算待定。');
  assert.match(first,/PRIVATE_TRAIN_1/);
  assert.doesNotMatch(first,/PRIVATE_COST/);
  await run('gallery 进展如何？');
  assert.match(textContent(requests.at(-1)),/PROJECT_ONLY/);
  assert.doesNotMatch(textContent(requests.at(-1)),/PRIVATE_|FIRST_QUESTION/);
  const other = await ask('私事：出行预算，准备多少钱？');
  assert.match(other,/PRIVATE_COST/);
  assert.doesNotMatch(other,/PRIVATE_TRAIN|FIRST_QUESTION|PRIVATE_REPLY/);
  await run('/work personal set 出行预算 PRIVATE_COST_2');
  let web = await open();
  const send = async text => web.post('turn',{text,revision:(await web.read()).revision});
  assert.equal((await send('私事 出行 现在呢？')).status,403);
  assert.doesNotMatch(JSON.stringify(await web.read()),/PRIVATE_|FIRST_QUESTION/);
  await close();
  web = await open('--personal-settings');
  assert.equal((await send('私事 出行 那几点出门？')).status,202);
  const state = await web.idle();
  assert.equal(state.problem,null);
  const resumed = textContent(requests.at(-1));
  assert.match(resumed,/FIRST_QUESTION/);
  assert.match(resumed,/PRIVATE_REPLY_1/);
  assert.match(resumed,/PRIVATE_TRAIN_1/);
  assert.doesNotMatch(resumed,/PROJECT_ONLY|PUBLIC_REPLY|PRIVATE_COST|PRIVATE_REPLY_2/);
  await close();
  await run('继续');
  assert.doesNotMatch(textContent(requests.at(-1)),/PRIVATE_|FIRST_QUESTION|PROJECT_ONLY/);
  for (let i=0;i<5;i++) await ask('私事 出行 TOPIC_NOTE_' + i);
  const bounded = await ask('私事 出行 RETIRED_QUESTION');
  assert.match(bounded,/TOPIC_NOTE_1/);
  assert.match(bounded,/TOPIC_NOTE_4/);
  assert.doesNotMatch(bounded,/FIRST_QUESTION|TOPIC_NOTE_0/);
  await run('/work personal until 2 出行 PRIVATE_TRAIN_2');
  const revised = await ask('私事 出行 REVISED_QUESTION');
  assert.match(revised,/PRIVATE_TRAIN_2/);
  assert.doesNotMatch(revised,/PRIVATE_TRAIN_1|PRIVATE_REPLY|RETIRED_QUESTION|TOPIC_NOTE/);
  await run('/work personal forget 出行');
  const deleted = await ask('私事 出行 gallery 还记得吗？');
  assert.match(deleted,/check_saved_topic/);
  assert.doesNotMatch(deleted,/PRIVATE_|REVISED_QUESTION/);
  await run('/work personal set 出行 PRIVATE_TRAIN_2');
  assert.doesNotMatch(await ask('私事 出行 重新开始'),/REVISED_QUESTION|PRIVATE_REPLY/);
  web = await open('--personal-settings');
  assert.doesNotMatch(JSON.stringify(await web.read()),/PRIVATE_|FIRST_QUESTION|REVISED_QUESTION|TOPIC_NOTE/);
});

test('an unsolicited project call during agenda review cannot create a ticket or a draft', {
  timeout:120000,
}, async t => {
  let attempted = false;
  const {cli,open,requests} = await fixture(t, input => {
    if (attempted) return '不做项目变更。';
    attempted = true;
    return {name:'dispatch_project',args:{
      project:'gallery', objective:'PRIVATE_ERRAND', acceptance_criteria:['file:README.md exists'],
    }};
  });
  await cli('link','gallery');
  await cli('-p','/work agenda add 今天 PRIVATE_ERRAND');
  const web = await open('--personal-settings');
  const {revision} = await web.read();
  assert.equal((await web.post('turn',{text:'我的安排 今天，看看 gallery 有哪些待办',revision})).status,202);
  const view = await web.idle();
  assert.ok(attempted);
  assert.match(textContent(requests[0]),/PRIVATE_ERRAND/);
  assert.ok(requests.every(r=>(r.tools?.length ?? 0)===0));
  assert.equal(view.draft,false);
  assert.equal(view.deviceDraft,false);
  assert.deepEqual(view.portfolio.tickets,[]);
  assert.deepEqual(JSON.parse(await cli('portfolio','--json')).tickets,[]);
});

test('small-screen agenda uses a separate editor, rechecks saved edits and drafts without sending', {
  timeout:120000,skip:!process.env.KIANA_PLAYWRIGHT && 'set KIANA_PLAYWRIGHT to playwright/index.mjs',
}, async t => {
  const {agenda,open,requests} = await desk(t);
  await agenda('add 今天 出发前取票');
  await agenda('add 明天 整理相册');
  const web = await open('--personal-settings');
  const {chromium} = await import(pathToFileURL(process.env.KIANA_PLAYWRIGHT));
  const browser = await chromium.launch({headless:true,executablePath:process.env.KIANA_CHROME});
  t.after(()=>browser.close());
  const page = await browser.newPage({viewport:{width:375,height:812},isMobile:true,hasTouch:true,locale:'zh-CN'});
  page.setDefaultTimeout(13000);
  const errors=[];
  page.on('pageerror',e=>errors.push(e.message));
  await page.goto(web.url);
  await page.waitForSelector('#connection.ready');
  await page.locator('#settings').click();
  await page.locator('#tab-agenda').click();
  const body=page.locator('#settings-body');
  await body.getByText('出发前取票',{exact:true}).waitFor();
  assert.equal(await page.locator('#settings-panel').evaluate(d=>d.scrollWidth<=d.clientWidth+1),true);
  if(process.env.KIANA_DESK_SCREENSHOTS) {
    await page.screenshot({path:join(process.env.KIANA_DESK_SCREENSHOTS,'agenda.png')});
  }
  const click = name=>body.getByRole('button',{name,exact:true}).click();
  await click('新增安排');
  await body.locator('input[type=text]').fill('核对回程时间');
  await body.locator('input[type=date]').fill('2028-02-29');
  await click('保存安排');
  const row=body.locator('.agenda-item').filter({hasText:'核对回程'});
  await row.getByText('更正',{exact:true}).click();
  await body.locator('input[type=text]').fill('核对回程车次');
  await click('保存更正');
  await row.getByText('核对回程车次',{exact:true}).waitFor();
  await row.getByText('标为完成').click();
  await row.getByText('恢复待办').click();
  await row.getByText('标为完成').waitFor();
  await row.getByText('删除',{exact:true}).click();
  await row.getByText('确认删除').click();
  await row.waitFor({state:'detached'});
  await click('让管家排优先级');
  assert.match(await page.locator('#composer textarea').inputValue(),/^我的安排/);
  assert.doesNotMatch(await page.locator('body').textContent(),/出发前取票|核对回程/);
  assert.equal(requests.length,0);
  await page.locator('#send').click();
  await page.getByText('可以先核对取票',{exact:false}).waitFor();
  assert.equal(requests.length,1);
  assert.doesNotMatch(textContent(requests[0]),/核对回程/);
  assert.match(textContent(requests[0]),/出发前取票/);
  assert.deepEqual(errors,[]);
});

async function unconfigured(t) {
  const run = await fixture(t);
  const {env, binary, cwd} = run;
  const models = join(env.KIANA_CODING_AGENT_DIR,'models.json');
  await rename(models,models + '.fixture');
  const settings = join(env.KIANA_CODING_AGENT_DIR,'settings.json');
  await rename(settings,settings + '.fixture');
  function command(...args) {
    const pending = promisify(execFile)(binary,['--offline',...args],{cwd,env,timeout:30000});
    pending.child.stdin.end();
    return pending;
  }
  return {...run, command, configure:() => rename(models + '.fixture',models)};
}

test('first run keeps local records available before selection and never saves a rejected draft', {
  timeout:120000,
}, async t => {
  const {cli,open,close,command,configure,requests} = await unconfigured(t);
  const guidance = output => {
    assert.match(output,/kiana auth login --provider PROVIDER/);
    assert.match(output,/kiana --list-models/);
    assert.doesNotMatch(output,/\/login|providers\.md|models\.md|PRIVATE_DRAFT/);
  };
  guidance((await command('--list-models')).stdout);
  for (const args of [['work'],['--app','agent']]) {
    await assert.rejects(command(...args,'-p','PRIVATE_DRAFT'),error => {
      assert.equal(error.code,1);
      guidance(error.stderr);
      return true;
    });
  }
  await cli('-p','/work agenda add 明天 出发前取票');
  await cli('-p','/work personal set 旅行 周五出发');
  let web = await open('--personal-settings');
  const before = await web.read();
  assert.equal(before.model,null);
  assert.equal((await (await web.query('/api/settings')).json()).runtime.model,null);
  const refused = await web.post('turn',{revision:before.revision,text:'PRIVATE_DRAFT'});
  assert.equal(refused.status,412);
  assert.doesNotMatch(await refused.text(),/PRIVATE_DRAFT/);
  const after = await web.read();
  assert.equal(after.revision,before.revision);
  assert.deepEqual(after.messages,[]);
  assert.equal(after.pending,null);
  assert.doesNotMatch(JSON.stringify(after),/PRIVATE_DRAFT|周五出发|出发前取票/);
  assert.match(await (await web.query('/api/agenda')).text(),/出发前取票/);
  assert.equal(requests.length,0);
  await close();
  await configure();
  assert.match((await command('--list-models')).stdout,/fixture\s+pm-test/);
  web = await open('--model','fixture/pm-test');
  const selected = await web.read();
  assert.equal(selected.model,'pm-test');
  assert.equal((await web.post('turn',{revision:selected.revision,text:'你好'})).status,202);
  await web.idle();
  assert.equal(requests.length,1);
  assert.doesNotMatch(textContent(requests[0]),/PRIVATE_DRAFT|周五出发|出发前取票/);
});

test('a small screen offers local actions, setup instructions and a draft before login', {
  timeout:120000,skip:!process.env.KIANA_PLAYWRIGHT && 'set KIANA_PLAYWRIGHT to playwright/index.mjs',
}, async t => {
  const {cli,open,requests} = await unconfigured(t);
  await cli('-p','/work agenda add 明天 出发前取票');
  const web = await open('--personal-settings');
  const {chromium} = await import(pathToFileURL(process.env.KIANA_PLAYWRIGHT));
  const browser = await chromium.launch({headless:true,executablePath:process.env.KIANA_CHROME});
  t.after(()=>browser.close());
  const page = await browser.newPage({viewport:{width:390,height:844},locale:'zh-CN'});
  page.setDefaultTimeout(10000);
  const errors=[];
  page.on('pageerror',e=>errors.push(e.message));
  const capture = async name => {
    if (process.env.KIANA_DESK_SCREENSHOTS) {
      await page.screenshot({path:join(process.env.KIANA_DESK_SCREENSHOTS,name + '.png')});
    }
  };
  await page.goto(web.url);
  await page.waitForSelector('#connection.ready');
  assert.equal(await page.locator('#suggestions').isVisible(),false);
  assert.equal(await page.locator('body').evaluate(b=>b.scrollWidth<=b.clientWidth+1),true);
  assert.doesNotMatch(await page.locator('#model').textContent(),/unknown/);
  await capture('local-start');
  await page.locator('#model-guide').click();
  const body=page.locator('#settings-body');
  await body.getByText('选择对话模型',{exact:true}).waitFor();
  assert.deepEqual(await body.locator('code').allTextContents(),[
    'kiana auth login --provider PROVIDER','kiana --list-models','kiana work --web --model PROVIDER/MODEL_ID',
  ]);
  assert.equal(await page.locator('#settings-panel').evaluate(p=>p.scrollWidth<=p.clientWidth+1),true);
  await capture('model-guide');
  await page.locator('#settings-close').click();
  await page.locator('#local-agenda').click();
  await body.getByText('出发前取票',{exact:true}).waitFor();
  await page.locator('#settings-close').click();
  const input = page.locator('#composer textarea');
  await input.fill('PRIVATE_DRAFT');
  assert.equal(await page.locator('#send').isDisabled(),true);
  await input.press('Enter');
  await page.locator('#notice').filter({hasText:'尚未发送'}).waitFor();
  await page.locator('#model').click();
  await body.getByText('选择对话模型',{exact:true}).waitFor();
  await page.locator('#settings-close').click();
  assert.equal(await input.inputValue(),'PRIVATE_DRAFT');
  assert.equal((await web.read()).revision,0);
  assert.equal(requests.length,0);
  assert.deepEqual(errors,[]);
});
