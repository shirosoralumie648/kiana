// Local CLI, browser and provider-wire integration. No account or real model.
// Set KIANA_PLAYWRIGHT to the optional playwright/index.mjs for browser runs.
import assert from 'node:assert/strict';
import { unlink, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import test from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';
import { fixture, planningFixture, textContent } from './personal_desk_fixture.mjs';

test('the local desk retains one PM and never exposes terminal, token, tool or project control', {timeout:120000}, async t => {
  const {cli,open,close,requests} = await fixture(t);
  await cli('link','gallery');
  await cli('desk','-p','/work personal set 旅行 PRIVATE_FACT');
  let web = await open();
  const page = await web.query('/');
  assert.equal(page.status,200);
  assert.match(page.headers.get('content-security-policy'),/frame-ancestors 'none'/);
  assert.ok(!(await page.text()).includes(new URL(web.url).hash.slice(1)));
  assert.equal((await web.query('/api/desk',{headers:{}})).status,401);
  assert.equal((await web.query('/api/desk?token=discard')).status,403);
  for (const route of ['/work','/rpc','/terminal','/api/approval']) {
    assert.equal((await web.query(route)).status,404);
  }
  const send = (revision,text) => web.post('turn',{revision,text});
  assert.equal((await web.post('turn',{revision:0,text:'hello'},'https://unrelated.invalid')).status,403);
  assert.equal((await web.post('turn',{revision:0,text:'hello',cwd:'bad'})).status,400);
  for (const text of [' ', '/work take x', ' :work personal', '!whoami']) {
    assert.equal((await send(0,text)).status,400);
  }
  const empty = await web.read();
  assert.equal(empty.revision,0);
  assert.equal(empty.execution,null);
  assert.equal(empty.channel,false);
  assert.equal((await web.query('/api/outbox')).status,404);
  assert.equal((await web.post('batch/preview',{revision:0, ids:[]})).status,404);
  assert.equal((await web.post('batch/start',{token:'x'})).status,404);
  assert.equal((await web.post('decision/preview',{revision:0, ids:[]})).status,404);
  assert.equal((await web.post('decision/reply',{token:'x', answer:'继续'})).status,404);
  assert.equal(empty.messages.length,0);
  assert.deepEqual(empty.portfolio.projects,['gallery']);
  assert.doesNotMatch(JSON.stringify(empty),/PRIVATE_|DUMMY_SECRET|personal-workspace|profile_id/);
  assert.equal(requests.length,0);
  const first = '给 gallery 安排一次检查 WEB_DISPATCH';
  assert.equal((await send(0,first)).status,202);
  assert.equal((await send(0,first)).status,409);
  let state = await web.idle();
  assert.equal(state.problem,null);
  assert.equal(state.messages.length,1);
  assert.equal(state.dispatch,true);
  assert.equal(state.portfolio.tickets.length,0);
  const draft = await (await web.post('dispatch',{action:'preview',revision:state.revision})).json();
  assert.equal(draft.policy,null);
  const resolve = {action:'resolve',choice:'start',token:draft.token,revision:draft.revision};
  assert.equal((await web.post('dispatch',resolve)).status,409);
  const againDraft = await (await web.post('dispatch',{action:'preview',revision:state.revision})).json();
  assert.equal((await web.post('dispatch',{...resolve,token:againDraft.token,choice:'queue'})).status,200);
  state = await web.read();
  assert.equal(state.portfolio.tickets.length,1);
  assert.equal(state.portfolio.tickets[0].state,'queued');
  assert.equal(requests.length,2);
  const tools = requests[0].tools.map(t => t.function.name);
  assert.ok(tools.includes('dispatch_project'));
  assert.ok(!tools.some(tool => ['task','read','write','bash','peek_source','verify_submission','update_plan'].includes(tool)));
  assert.match(JSON.stringify(requests[0].messages.at(-1).content),/WEB_DISPATCH/);
  assert.equal(requests[1].messages.at(-1).role,'tool');
  assert.ok(textContent(requests[0]).includes('independent management desk'));
  assert.equal((await send(state.revision,'旅行安排')).status,202);
  state = await web.idle();
  assert.equal(state.messages.at(-1)[1],'PRIVATE_RESPONSE');
  assert.match(textContent(requests.at(-1)),/PRIVATE_FACT/);
  assert.match(JSON.stringify(requests.at(-1).messages.at(-1).content),/旅行安排/);
  assert.equal(requests.at(-1).tools?.length ?? 0,0);
  assert.doesNotMatch(textContent(requests.at(-1)),/WEB_DISPATCH/);
  assert.equal((await send(state.revision,'SLOW_TURN')).status,202);
  const busy = await web.read();
  assert.equal(busy.pending,'SLOW_TURN');
  assert.equal((await web.post('stop',{revision:state.revision})).status,409);
  assert.equal((await web.post('stop',{revision:busy.revision})).status,202);
  assert.match((await web.idle()).problem,/已请求停止/);
  await close();
  assert.equal(JSON.parse(await cli('portfolio','--json')).tickets.length,1);
  await cli('desk','-p','再看 gallery CLI_MARKER');
  assert.match(textContent(requests.at(-1)),/WEB_DISPATCH/);
  assert.doesNotMatch(textContent(requests.at(-1)),/PRIVATE_RESPONSE|PRIVATE_FACT|SLOW_TURN/);
  web = await open();
  const again = await web.read();
  assert.equal(again.messages[0][0],first);
  assert.equal(again.messages.at(-1)[0],'再看 gallery CLI_MARKER');
  assert.doesNotMatch(JSON.stringify(again),/PRIVATE_|SLOW_TURN|DUMMY_SECRET|personal-workspace/);
});

test('browser approval is scoped to the launch, the visible brief and a single confirmation', {timeout:120000}, async t => {
  const {cli,open,requests,initProject,linkOther} = await fixture(t);
  await initProject();
  await cli('link','gallery');
  await linkOther();
  await cli('dispatch','gallery','核对说明文档','--accept','file:README.md exists');
  await cli('dispatch','billing','核对账单','--accept','file:billing.md exists');
  const web = await open('--project-dir','.');
  const snapshot = await web.read();
  assert.deepEqual(snapshot.execution.projects,['gallery']);
  const id = alias => snapshot.portfolio.tickets.find(t => t.project === alias).id;
  const ids = [id('gallery')];
  const preview = (fields={}) => web.post('batch/preview',{revision:0,ids,...fields});
  const run = token => web.post('batch/start',{token});
  assert.equal((await preview({cwd:'.'})).status,400);
  assert.equal((await preview({ids:[id('billing')]})).status,409);
  assert.equal((await preview({ids:[...ids,...ids]})).status,409);
  assert.equal((await preview({revision:1})).status,409);
  assert.equal((await preview({ids:[]})).status,400);
  const a = await (await preview()).json();
  assert.equal(a.jobs[0].project,'gallery');
  assert.equal(a.jobs[0].objective,'核对说明文档');
  assert.deepEqual(a.jobs[0].checks,['file:README.md exists']);
  assert.doesNotMatch(JSON.stringify(a),/kiana-web-|review_key|personal-workspace|DUMMY_SECRET|PRIVATE_/);
  const b = await (await preview()).json();
  assert.equal((await run(a.token)).status,409);
  assert.equal(requests.length,0);
  await cli('charter','gallery','--revision','0','--goal','明确维护边界');
  assert.equal((await run(b.token)).status,409);
  assert.equal(requests.length,0);
  await cli('cancel',ids[0]);
  await cli('dispatch','gallery','修订后的任务','--accept','file:README.md exists');
  const item = (await web.read()).portfolio.tickets.find(t => t.project === 'gallery' && !t.outdated);
  const c = await (await preview({ids:[item.id]})).json();
  assert.equal(c.jobs[0].charter.goal,'明确维护边界');
  assert.equal((await web.post('batch/start',{token:c.token, command:'other'})).status,400);
  assert.equal((await run(c.token)).status,202);
  assert.equal((await run(c.token)).status,409);
  for(let i=0;i<180;i++) {
    const state = await web.read();
    if (!state.execution.running.length) {
      assert.equal(state.execution.completed,true);
      assert.equal(state.portfolio.tickets.find(t => t.id === item.id).state,'accepted');
      assert.equal(state.portfolio.tickets.find(t => t.project === 'billing').state,'queued');
      assert.equal((await run(c.token)).status,409);
      assert.equal(requests.filter(r => r.tools?.some(t => t.function.name === 'read')).length,2);
      return;
    }
    await delay(150);
  }
  assert.fail('confirmed project did not finish');
});

const playwright = process.env.KIANA_PLAYWRIGHT;
test('two Chrome viewports share a turn and display the receiving project receipts', {
  timeout: 120000, skip: !playwright && 'set KIANA_PLAYWRIGHT to playwright/index.mjs',
}, async t => {
  const {chromium} = await import(pathToFileURL(playwright));
  const {cli, open, requests, initProject} = await fixture(t);
  await initProject();
  await cli('link','gallery');
  await cli('charter','gallery','--revision','0','--goal','让家庭照片可以长期归档',
    '--constraint','保留原始文件','--constraint','禁止公开分享相册','--protect','README.md');
  await cli('dispatch','gallery','检查相册项目的说明文档','--accept','file:README.md exists');
  const tickets = async () => JSON.parse(await cli('portfolio','--json')).tickets;
  const id = (await tickets())[0].id;
  await cli('take',id);
  assert.equal((await tickets())[0].state,'accepted');
  const worker = requests.find(r => r.tools?.some(t => t.function.name === 'read'));
  assert.match(textContent(worker),/保留原始文件/);
  assert.match(textContent(worker),/禁止公开分享相册/);
  await cli('dispatch','gallery','整理本周用户反馈，标出影响导出的事项','--accept','file:feedback.md exists');
  const upstream = (await tickets()).find(t => t.state === 'queued').id;
  await cli('dispatch','gallery','确认下一版的发布清单','--after',upstream,'--accept','file:release.md exists');
  const web = await open();
  const browser = await chromium.launch({headless:true,executablePath:process.env.KIANA_CHROME});
  t.after(() => browser.close());
  const errors = [];
  const makePage = async (width,height,isMobile) => {
    const page = await browser.newPage({viewport:{width,height},isMobile,hasTouch:isMobile,locale:'zh-CN'});
    page.on('pageerror',error => errors.push(error.message));
    await page.route('**/*', route => {
      if (new URL(route.request().url()).origin === web.origin) route.continue();
      else { errors.push('unexpected external request'); route.abort(); }
    });
    await page.goto(web.url);
    await page.waitForSelector('#connection.ready',{timeout:9000});
    assert.equal(page.url(),web.origin + '/');
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth),true);
    return page;
  };
  const screenshot = async (page,file) => {
    const path = process.env.KIANA_DESK_SCREENSHOTS;
    if (path) await page.screenshot({path:join(path,file + '.png')});
  };
  const desktop = await makePage(1360,860,false);
  const mobile = await makePage(390,844,true);
  await screenshot(desktop,'desktop');
  await screenshot(mobile,'phone');
  assert.equal(await desktop.locator('.state.accepted').count(),1);
  assert.equal(await desktop.locator('.state.queued').count(),1);
  assert.equal(await desktop.locator('.state.waiting').count(),1);
  await desktop.locator('.state.queued').click();
  assert.ok((await desktop.locator('details[open]').innerText()).includes('kiana work take ' + upstream));
  await desktop.locator('.state.queued').click();
  await desktop.locator('textarea').fill('今天先看哪个项目？');
  await desktop.locator('textarea').press('Enter');
  await desktop.getByText('建议先整理相册项目的用户反馈。发布清单的核对要等这项工作通过验收。').waitFor({timeout:10000});
  await mobile.locator('#refresh').click();
  await mobile.getByText('建议先整理相册项目的用户反馈。发布清单的核对要等这项工作通过验收。').waitFor();
  await mobile.locator('#projects-tab').click();
  await mobile.locator('.state.accepted').click();
  assert.match(await mobile.locator('details[open]').innerText(),/验收版本/);
  assert.match(await mobile.locator('details[open]').innerText(),/file:README.md exists/);
  assert.match(await mobile.locator('details[open]').innerText(),/检查结果 · 通过/);
  assert.match(await mobile.locator('details[open]').innerText(),/交付结论 · 该次版本已通过验收/);
  assert.match(await mobile.locator('details[open]').innerText(),/第 1 项 · 通过 · file:README.md exists/);
  assert.doesNotMatch(await mobile.locator('details[open]').innerText(),/kiana work take/);
  await mobile.locator('details[open] .ask').scrollIntoViewIfNeeded();
  await screenshot(mobile,'receipts');
  await mobile.locator('details[open] .ask').click();
  assert.equal(await mobile.locator('textarea').inputValue(),'只读：委托 ' + id + ' 进展如何？');
  await mobile.locator('#send').click();
  await mobile.getByText('相册项目的 README.md 已通过文件存在检查，内容还需要另行审阅。').waitFor({timeout:10000});
  assert.ok(textContent(requests.at(-1)).includes(id));
  assert.equal(requests.at(-1).tools?.length ?? 0,0);
  await desktop.locator('#refresh').click();
  await desktop.getByText('相册项目的 README.md 已通过文件存在检查，内容还需要另行审阅。').waitFor();
  await desktop.locator('.state.waiting').click();
  await screenshot(desktop,'conversation');
  await screenshot(mobile,'follow-up');
  await desktop.locator('#projects').getByText('gallery',{exact:true}).click();
  await desktop.locator('.charter summary').click();
  assert.match(await desktop.locator('.charter').innerText(),/让家庭照片可以长期归档/);
  assert.match(await desktop.locator('.charter').innerText(),/禁止公开分享相册/);
  await screenshot(desktop,'charter');
  await cli('charter','gallery','--revision','1','--goal','优先整理现有数据');
  await desktop.locator('#refresh').click();
  await desktop.getByText('优先整理现有数据').waitFor();
  assert.equal(await desktop.locator('.state.outdated').count(),3);
  assert.equal(await desktop.locator('.state.accepted').count(),0);
  assert.match(await desktop.locator('#summary').innerText(),/0 项已验收.*3 项已过期/);
  await desktop.locator('[data-id="' + id + '"] summary').click();
  assert.match(await desktop.locator('[data-id="' + id + '"]').innerText(),/原状态 · 已验收/);
  await screenshot(desktop,'outdated');
  await desktop.locator('#lock').click();
  assert.equal(await desktop.locator('#messages').textContent(),'');
  assert.equal(await desktop.locator('#briefs').textContent(),'');
  assert.ok(await desktop.locator('#offline').isVisible());
  assert.deepEqual(errors,[]);
});

test('web batch preview requires a current human confirmation and respects dependency order', {
  timeout: 120000, skip: !playwright && 'set KIANA_PLAYWRIGHT to playwright/index.mjs',
}, async t => {
  const {chromium} = await import(pathToFileURL(playwright));
  const {cli,open,requests,initProject} = await fixture(t);
  await initProject();
  await cli('link','gallery');
  await cli('charter','gallery','--revision','0','--goal','让家庭照片可以长期归档',
    '--constraint','保留原始文件','--constraint','禁止公开分享相册','--protect','README.md');
  await cli('dispatch','gallery','核对相册的说明文档','--accept','file:README.md exists');
  const list = async () => JSON.parse(await cli('portfolio','--json')).tickets;
  const first = (await list())[0].id;
  await cli('dispatch','gallery','复查发布清单中的说明文件','--after',first,'--accept','file:README.md exists');
  const web = await open('--project-dir','.');
  const browser = await chromium.launch({headless:true,executablePath:process.env.KIANA_CHROME});
  t.after(() => browser.close());
  const page = await browser.newPage({viewport:{width:1300,height:860},locale:'zh-CN'});
  const errors = [];
  page.on('pageerror',error => errors.push(error.message));
  page.setDefaultTimeout(12000);
  await page.goto(web.url);
  await page.waitForSelector('#connection.ready');
  const selected = page.locator('.selectable input');
  assert.equal(await selected.count(),2);
  await selected.nth(0).check();
  await selected.nth(1).check();
  await page.locator('#review').click();
  await page.locator('#approval[open]').waitFor();
  assert.equal(await page.locator('#approval .job').count(),2);
  assert.match(await page.locator('#approval .job').first().innerText(),/第 1 批.*gallery[\s\S]*核对相册的说明文档/);
  assert.match(await page.locator('#approval .job').last().innerText(),/第 2 批.*gallery[\s\S]*禁止公开分享相册/);
  if (process.env.KIANA_DESK_SCREENSHOTS) {
    await page.screenshot({path:join(process.env.KIANA_DESK_SCREENSHOTS,'approval.png')});
  }
  await page.locator('#cancel-review').click();
  assert.ok((await list()).every(t => t.state === 'queued'));
  assert.equal(requests.length,0);
  await page.locator('#review').click();
  await page.locator('#approval[open]').waitFor();
  assert.equal((await web.post('turn',{revision:0,text:'另一页更新了安排'})).status,202);
  await web.idle();
  await page.locator('#confirm').click();
  await page.getByText(/请核对项目和依赖/).waitFor();
  assert.ok((await list()).every(t => t.state === 'queued'));
  assert.equal(requests.length,1);
  await page.locator('#review').click();
  await page.locator('#confirm').click();
  await page.getByText('上一批委托均已验收。').waitFor({timeout:45000});
  assert.equal(await page.locator('.state.accepted').count(),2);
  const after = await list();
  assert.ok(after.every(t => t.state === 'accepted' && t.receipt.progress.checks === 'passed'));
  assert.equal(new Set(after.map(t => t.receipt.progress.workspaceRevision)).size,1);
  assert.deepEqual(errors,[]);
});

test('settings are read-only by default and exact versions guard personal edits', {timeout:90000}, async t => {
  const {open,close,cli,requests} = await fixture(t);
  await assert.rejects(cli('desk','--personal-settings','-p','test'), /--personal-settings requires/);
  await assert.rejects(cli('--web','--device-handoffs'), /pm-sync\.json/);
  const fact = {action:'remember', revision:0, version:0, topic:'旅行', text:'PRIVATE_FIRST', days:7};
  let web = await open();
  const read = async path => (await web.query('/api/' + path)).json();
  const change = async patch => (await web.post('settings',patch)).status;
  const info = await read('settings');
  assert.equal(info.editable,false);
  assert.equal(info.runtime.model.api,'openai-completions');
  assert.equal(typeof info.runtime.model.adapter.supportsStrictTools,'boolean');
  assert.deepEqual(info.runtime.telemetry.exportSignals,[]);
  assert.equal(info.runtime.telemetry.installReportPolicy,'offline');
  assert.equal(info.runtime.telemetry.attributionSource,'environment');
  assert.equal(info.runtime.telemetry.attributionEnabled,false);
  assert.deepEqual(info.runtime.telemetry.attributionHeaders,[]);
  assert.equal((await web.query('/api/memory')).status,404);
  assert.equal(await change(fact),404);
  await close();
  web = await open('--personal-settings');
  assert.equal((await read('settings')).editable,true);
  for (const route of ['/api/settings','/api/memory']) {
    assert.equal((await web.query(route,{headers:{}})).status,401);
  }
  assert.equal((await web.post('settings',fact,'https://unrelated.invalid')).status,403);
  assert.equal(await change({...fact, path:'extra'}),400);
  assert.equal(await change({...fact, action:'connect'}),400);
  assert.equal(await change({...fact,days:0}),409);
  assert.equal(await change({...fact,topic:'个人\n'}),409);
  assert.equal(await change({...fact,text:' '}),409);
  assert.equal(await change(fact),200);
  const saved = await read('memory');
  assert.equal(saved.version,1);
  assert.equal(saved.topics[0].text,'PRIVATE_FIRST');
  assert.ok(saved.topics[0].expiresAt > Date.now());
  assert.doesNotMatch(JSON.stringify([await read('settings'),await web.read()]),
    /PRIVATE_|DUMMY_SECRET|personal-workspace|profile_id|127\.0\.0\.1/);
  assert.equal(await change(fact),409);
  assert.equal(await change({...fact,revision:1}),409);
  const prefs = {action:'preferences',revision:1,version:0,inbox:5,report:'brief'};
  assert.equal(await change({...prefs,report:'hello'}),400);
  assert.equal(await change({...prefs,inbox:25}),409);
  assert.equal(await change(prefs),200);
  assert.equal(await change({...prefs,revision:2}),409);
  assert.equal((await web.read()).portfolio.preferences.inbox,5);
  assert.equal(requests.length,0);
  assert.equal(await change({...fact,revision:2, version:1, text:'PRIVATE_UPDATE'}),200);
  assert.equal((await web.post('turn',{revision:3,text:'旅行安排 SLOW_TURN'})).status,202);
  const forget = {action:'forget', version:2, topic:'旅行'};
  assert.equal(await change({...forget,revision:4}),409);
  const state = await web.idle();
  assert.match(textContent(requests.at(-1)),/PRIVATE_UPDATE/);
  assert.match(textContent(requests.at(-1)),/report-style.{1,4}brief/);
  assert.doesNotMatch(textContent(requests.at(-1)),/PRIVATE_FIRST/);
  assert.equal(await change({...forget,revision:state.revision}),200);
  assert.deepEqual((await read('memory')).topics,[]);
  await close();
  await cli('desk','-p','旅行安排');
  assert.doesNotMatch(textContent(requests.at(-1)),/PRIVATE_/);
  assert.match(await cli('desk','-p','/work profile'),/brief/);
});

test('two settings editors reject stale writes and clear fact text on dismissal', {
  timeout:90000, skip: !playwright && 'set KIANA_PLAYWRIGHT to playwright/index.mjs',
}, async t => {
  const {chromium} = await import(pathToFileURL(playwright));
  const {open,requests} = await fixture(t);
  const web = await open('--personal-settings');
  const browser = await chromium.launch({headless:true,executablePath:process.env.KIANA_CHROME});
  t.after(() => browser.close());
  const errors = [];
  const create = async (width,height) => {
    const page = await browser.newPage({viewport:{width,height}, locale:'zh-CN'});
    page.setDefaultTimeout(7000);
    const reads = [];
    page.on('pageerror',error => errors.push(error.message));
    await page.route('**/*', route => {
      const url = new URL(route.request().url());
      if (url.pathname === '/api/memory') reads.push(url);
      if (url.origin !== web.origin) {
        errors.push('unexpected external request');
        return route.abort();
      }
      return route.continue();
    });
    await page.goto(web.url);
    await page.locator('#settings').click();
    await page.getByText('接口适配',{exact:true}).waitFor();
    assert.equal(reads.length,0);
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth),true);
    return page;
  };
  const desktop = await create(1320,1120);
  const phone = await create(340,720);
  const path = process.env.KIANA_DESK_SCREENSHOTS;
  if (path) await desktop.screenshot({path:join(path,'runtime.png')});
  await desktop.locator('#tab-preferences').click();
  await desktop.getByLabel('汇报风格').selectOption('detailed');
  await desktop.getByLabel('每轮最多查看').fill('6');
  await desktop.getByText('保存偏好').click();
  await desktop.getByText('已保存在本机。').waitFor();
  for (const page of [desktop,phone]) {
    await page.locator('#tab-memory').click();
    await page.getByLabel('话题').fill('出行');
    await page.getByLabel('内容',{exact:true}).fill('周五十点出发');
  }
  await desktop.getByText('保存记忆').click();
  await desktop.getByText('周五十点出发',{exact:true}).waitFor();
  await phone.getByText('保存记忆').click();
  await phone.getByText('重新读取').click();
  await phone.getByText('周五十点出发',{exact:true}).waitFor();
  assert.equal(await phone.locator('#settings-body').evaluate(el => el.scrollWidth <= el.clientWidth),true);
  if (path) await phone.screenshot({path:join(path,'memory.png')});
  await phone.getByText('新增记忆',{exact:true}).click();
  await phone.getByLabel('话题').fill('草稿');
  await phone.getByText('取消',{exact:true}).click();
  await phone.getByText('更正',{exact:true}).click();
  await phone.getByLabel('内容',{exact:true}).fill('周五八点出发');
  await phone.getByText('保存更正').click();
  await phone.getByText('周五八点出发',{exact:true}).waitFor();
  await desktop.locator('#tab-runtime').click();
  assert.doesNotMatch(await desktop.content(),/周五十点出发/);
  await phone.getByText('聊这个话题',{exact:true}).click();
  assert.equal(await phone.locator('#composer textarea').inputValue(),'私事 出行 ');
  assert.doesNotMatch(await phone.content(),/周五八点出发/);
  await phone.locator('#settings').click();
  await phone.locator('#tab-memory').click();
  await phone.getByText('聊这个话题',{exact:true}).click();
  await phone.getByText('聊天框还有文字，请先处理原来的草稿。').waitFor();
  await phone.locator('#settings-close').click();
  assert.equal(await phone.locator('#composer textarea').inputValue(),'私事 出行 ');
  await desktop.locator('#tab-memory').click();
  await desktop.getByText('删除',{exact:true}).click();
  await desktop.getByText('确认删除').click();
  await desktop.getByText('已从本机个人记忆删除。').waitFor();
  await desktop.keyboard.press('Escape');
  await desktop.locator('#lock').click();
  assert.equal(await desktop.locator('#settings-body').innerHTML(),'');
  assert.equal(requests.length,0);
  assert.deepEqual(errors,[]);
});

test('a version-only source cannot receive work and must still match when answering a project PM', {
  timeout:120000,
}, async t => {
  let plans = 0;
  const {cli,cwd,open,initProject,linkOther,requests} = await fixture(t, query => {
    if (query.tools?.some(tool => tool.function.name === 'read')) {
      return query.messages.some(m => m.role === 'tool') ? 'Done' :
        {name:'read',args:{path:'README.md'}};
    }
    plans++;
    return JSON.stringify(plans === 1 ?
      {action:'escalate',category:'scope',reason:'请确认本次只核对说明文件。'} :
      {action:'dispatch',steps:['核对说明文件']});
  });
  const other = join(cwd,'..','second-project');
  await initProject();
  await initProject(other);
  await cli('link','gallery');
  await linkOther();
  const list = async () => JSON.parse(await cli('portfolio','--json')).tickets;
  await cli('dispatch','billing','Read README.md','--accept','file:README.md exists');
  const upstream = (await list())[0].id;
  await cli('run',upstream,other);
  await cli('charter','gallery','--revision','0','--goal','长期维护相册');
  await cli('dispatch','gallery','持续维护相册，第一阶段核对 README.md','--accept',
    'file:README.md exists','--after',upstream);
  await cli('dispatch','billing','Review text','--accept','file:README.md exists');
  const rows = await list();
  const follower = rows.find(row => row.project === 'gallery').id;
  const forbidden = rows.find(row => row.project === 'billing' && row.state === 'queued').id;
  const web = await open('--project-dir','.','--source-dir',other);
  assert.deepEqual((await web.read()).execution.projects,['gallery']);
  const preview = (kind,id) => web.post(kind + '/preview',{revision:0,ids:[id]});
  const wait = async () => {
    for (let i=0;i<200;i++) {
      const view = await web.read();
      if (!view.execution.running.length) return view.execution.completed;
      await delay(120);
    }
    assert.fail('project did not settle');
  };
  assert.equal((await preview('batch',forbidden)).status,409);
  const plan = await (await preview('batch',follower)).json();
  assert.deepEqual(plan.jobs[0].sourceProjects,['billing']);
  assert.equal((await web.post('batch/start',{token:plan.token})).status,202);
  assert.equal(await wait(),false);
  assert.equal(plans,1);
  const before = requests.length;
  const issue = join(other,'untracked.txt');
  const answer = async text => {
    const question = await (await preview('decision',follower)).json();
    assert.deepEqual(question.jobs[0].sourceProjects,['billing']);
    assert.doesNotMatch(JSON.stringify(question),/second-project|kiana-web-/);
    assert.equal((await web.post('decision/reply',{token:question.token,answer:text})).status,202);
    return wait();
  };
  await writeFile(issue,'PRIVATE_EXTERNAL_CHANGE');
  assert.equal(await answer('PRIVATE_INVALID_REPLY'),false);
  assert.equal(requests.length,before);
  assert.equal((await list()).find(t => t.id === follower).state,'needs_review');
  await unlink(issue);
  assert.equal(await answer('确认核对说明文件。'),true);
  assert.equal(plans,2);
  assert.equal((await list()).find(t => t.id === follower).state,'accepted');
  assert.equal((await list()).find(t => t.id === forbidden).state,'queued');
  for (const query of requests) {
    assert.doesNotMatch(textContent(query),/PRIVATE_INVALID_REPLY|PRIVATE_EXTERNAL_CHANGE/);
  }
});

test('project questions are opt-in, single-use and kept out of the PM transcript and snapshots', {timeout:120000}, async t => {
  const {open,close,linkOther,id,plans,workers,initial,status} = await planningFixture(t);
  await linkOther();
  const other = await open('--project-dir','../second-project');
  assert.equal((await other.post('decision/preview',{ids:[id],revision:0})).status,409);
  await close();
  const web = await open('--project-dir','.');
  const overview = await web.read();
  const preview = (more = {}) => web.post('decision/preview',{ids:[id],revision:overview.revision,...more});
  const reply = (token,answer,extra = {}) => web.post('decision/reply',{token,answer,...extra});
  const after = async () => {
    for (let i=0;i<240;i++) {
      const view = await web.read();
      assert.doesNotMatch(JSON.stringify(view), /PRIVATE_|DUMMY_SECRET|personal-workspace/);
      assert.deepEqual(view.messages,[]);
      if (!view.execution.running.length) return view;
      await delay(120);
    }
    assert.fail('project did not settle after the answer');
  };
  assert.equal((await preview({ids:[]})).status,400);
  assert.equal((await preview({ids:[id,id]})).status,400);
  assert.equal((await preview({cwd:'.'})).status,400);
  assert.equal((await preview({revision:23})).status,409);
  const review = await preview();
  assert.equal(review.status,200);
  const first = await review.json();
  assert.match(first.question,/PRIVATE_QUESTION_1/);
  assert.deepEqual(Object.keys(first).sort(),['jobs','question','token']);
  assert.equal(first.jobs.length,1);
  assert.equal(first.jobs[0].id,id);
  assert.deepEqual(first.jobs[0].checks,initial.acceptanceCriteria);
  assert.deepEqual(first.jobs[0].charter.mustNot,['protect-file:README.md']);
  assert.ok(first.jobs[0].charter.constraints.includes('禁止公开相册'));
  assert.doesNotMatch(JSON.stringify(await web.read()),/PRIVATE_|DUMMY_SECRET/);
  assert.equal((await web.post('batch/start',{token:first.token})).status,409);
  for (const value of [' ', '旅'.repeat(257), 'a\nb', '\t']) {
    assert.equal((await reply(first.token,value)).status,400);
  }
  assert.equal((await reply(first.token,'确认',{id,project:'gallery'})).status,400);
  assert.equal(plans.length,1);
  assert.equal((await reply(first.token,'PRIVATE_VALID_1')).status,202);
  assert.equal((await reply(first.token,'PRIVATE_DUPLICATE')).status,409);
  const waiting = await after();
  assert.equal(waiting.execution.completed,false);
  assert.equal(plans.length,2);
  assert.match(textContent(plans[1]),/PRIVATE_VALID_1/);
  assert.doesNotMatch(textContent(plans[1]),/PRIVATE_DUPLICATE/);
  assert.equal(workers.length,0);
  const second = await (await preview()).json();
  assert.match(second.question,/PRIVATE_QUESTION_2/);
  assert.notEqual(second.token,first.token);
  assert.equal((await reply(second.token,'PRIVATE_VALID_2')).status,202);
  const finished = await after();
  assert.equal(finished.execution.completed,true);
  assert.equal(finished.portfolio.tickets[0].state,'accepted');
  assert.equal((await status()).receipt.workUid,initial.receipt.workUid);
  assert.equal((await preview()).status,409);
  assert.equal(plans.length,3);
  assert.equal(workers.length,2);
  assert.match(textContent(plans[2]),/PRIVATE_VALID_1/);
  assert.match(textContent(plans[2]),/PRIVATE_VALID_2/);
});

test('two Chrome windows share one planning decision but never each other’s open question or draft', {
  timeout:120000, skip:!playwright && 'set KIANA_PLAYWRIGHT to playwright/index.mjs',
}, async t => {
  const prompts = ['只处理旅行相册，还是也包括家庭相册？','清单需要包含原始文件名吗？'];
  const {open,id,plans,workers,status} = await planningFixture(t,n => prompts[n-1]);
  const web = await open('--project-dir','.');
  const {chromium} = await import(pathToFileURL(playwright));
  const browser = await chromium.launch({headless:true,executablePath:process.env.KIANA_CHROME});
  t.after(() => browser.close());
  const errors = [];
  const load = async (width,height,isMobile) => {
    const page = await browser.newPage({viewport:{width,height},isMobile,hasTouch:isMobile,locale:'zh-CN'});
    page.setDefaultTimeout(18000);
    page.on('pageerror',error => errors.push(error.message));
    await page.goto(web.url);
    await page.waitForSelector('#connection.ready');
    await page.locator('#projects-tab').evaluate(el => el.click());
    await page.locator('details[data-id="' + id + '"] summary').click();
    return page;
  };
  const a = await load(1320,860,false);
  const b = await load(390,844,true);
  const show = async (page,n) => {
    await page.locator('.decision').click();
    await page.locator('#approval[open]').waitFor();
    assert.equal(await page.locator('.question p').textContent(),prompts[n-1]);
    assert.match(await page.locator('#approval .job').innerText(),/禁止公开相册/);
    assert.equal(await page.locator('#answer').inputValue(),'');
    assert.equal(await page.locator('#confirm').isDisabled(),true);
    assert.ok(await page.evaluate(() => document.querySelector('#approval').scrollWidth <= innerWidth));
  };
  await show(a,1);
  await a.locator('#answer').fill('这一条不应提交给项目 PM');
  assert.doesNotMatch(await b.locator('body').innerText(),/只处理旅行相册|不应提交/);
  await show(b,1);
  await b.locator('#answer').fill('旅'.repeat(257));
  assert.equal(await b.locator('#confirm').isDisabled(),true);
  await b.locator('#answer').fill('只处理旅行相册，先核对清单。');
  if (process.env.KIANA_DESK_SCREENSHOTS) {
    await b.screenshot({path:join(process.env.KIANA_DESK_SCREENSHOTS,'decision.png')});
  }
  await a.locator('#confirm').click();
  await a.getByText(/请重新查看问题/).waitFor();
  assert.equal(plans.length,1);
  assert.equal(await a.locator('#answer').inputValue(),'');
  await b.locator('#confirm').click();
  await b.getByText(/上一批有未确认项/).waitFor({timeout:30000});
  assert.equal(plans.length,2);
  assert.equal(workers.length,0);
  await show(b,2);
  await b.locator('#answer').fill('不用，保持约定的 JSON 格式。');
  await b.locator('#confirm').click();
  await b.locator('.state.accepted').waitFor({timeout:45000});
  await a.locator('.state.accepted').waitFor({timeout:14000});
  assert.ok((await status()).receipt.progress.checks === 'passed');
  assert.equal(plans.length,3);
  assert.equal(workers.length,2);
  assert.match(textContent(plans[2]),/只处理旅行相册，先核对清单/);
  assert.doesNotMatch(textContent(plans[2]),/不应提交/);
  for (const page of [a,b]) {
    assert.equal(await page.locator('.question').count(),0);
    assert.equal(await page.locator('#answer').inputValue(),'');
    assert.equal(await page.locator('.decision').count(),0);
    assert.doesNotMatch(await page.locator('body').innerText(),/清单需要包含|只处理旅行相册/);
  }
  assert.deepEqual(errors,[]);
});

async function privateDesk(t, example = false) {
  const {cli,open,close,requests} = await fixture(t, input => {
    if (!textContent(input).includes('<personal-facts')) return '这一轮不使用个人记忆。';
    if (input.messages.some(m => m.role === 'tool')) return '委托草稿已经准备好，等待你核对。';
    return {name:'dispatch_project',args:{
      project:'gallery',
      objective:example ? '将旅行相册的整理时间标为周五上午，在清单中检查日期。' : 'PRIVATE_DRAFT 检查本次相册',
      acceptance_criteria:['file:manifest.json json-valid'], deliverable:'清单文件', out_of_scope:[]
    }};
  });
  await cli('link','gallery');
  await cli('desk','-p','/work personal set 旅行 仅供参考的旅行信息 SOURCE_ONLY');
  const web = await open('--personal-settings');
  const query = '请把旅行安排交给 gallery 处理';
  return {cli,open,close,requests,web,query};
}

test('a memory-assisted draft requires a local user decision before it can join the portfolio', {timeout:120000}, async t => {
  const {cli,web,query,requests,open,close} = await privateDesk(t);
  const turn = async text => {
    const {revision} = await web.read();
    assert.equal((await web.post('turn',{revision,text})).status,202);
    return web.idle();
  };
  const preview = async () => {
    const view = await turn(query);
    assert.equal(view.draft,true);
    assert.deepEqual(view.portfolio.tickets,[]);
    assert.doesNotMatch(JSON.stringify(view),/SOURCE_ONLY|PRIVATE_DRAFT/);
    const response = await web.post('brief',{action:'preview',revision:view.revision});
    assert.equal(response.status,200);
    const draft = await response.json();
    assert.equal(draft.project,'gallery');
    assert.equal(draft.objective,'PRIVATE_DRAFT 检查本次相册');
    assert.deepEqual(draft.checks,['file:manifest.json json-valid']);
    assert.doesNotMatch(JSON.stringify(draft),/SOURCE_ONLY|DUMMY_SECRET/);
    assert.ok(!JSON.stringify(requests).includes(draft.key));
    assert.ok(!JSON.stringify(await web.read()).includes(draft.key));
    return {key:draft.key,revision:view.revision};
  };
  const send = fields => web.post('brief',{action:'send',...fields});
  const first = await preview();
  assert.equal((await send({...first,objective:'modified'})).status,400);
  assert.equal((await send({...first,key:'bad'})).status,409);
  assert.equal((await web.post('brief',{action:'send',...first},'https://unrelated.invalid')).status,403);
  const changed = await turn('另一件事');
  assert.equal(changed.draft,false);
  assert.equal((await send({...first,revision:changed.revision})).status,409);
  assert.doesNotMatch(textContent(requests.at(-1)),/SOURCE_ONLY|PRIVATE_DRAFT/);
  const second = await preview();
  assert.notEqual(first.key,second.key);
  assert.equal((await web.post('brief',{action:'discard',...second})).status,200);
  assert.equal((await send(second)).status,409);
  const third = await preview();
  const changedFact = await web.post('settings',{revision:third.revision,action:'remember',topic:'旅行',text:'已改期',version:1});
  assert.equal(changedFact.status,200);
  assert.equal((await send({...third,revision:(await web.read()).revision})).status,409);
  assert.deepEqual((await web.read()).portfolio.tickets,[]);
  const fourth = await preview();
  await cli('charter','gallery','--revision','0','--goal','先核对范围');
  assert.equal((await send(fourth)).status,409);
  const fifth = await preview();
  await close();
  const reopened = await open();
  assert.equal((await reopened.read()).draft,false);
  assert.equal((await reopened.post('brief',{action:'send',key:fifth.key,revision:0})).status,409);
  assert.deepEqual((await reopened.read()).portfolio.tickets,[]);
  assert.doesNotMatch(JSON.stringify(await reopened.read()),/SOURCE_ONLY|PRIVATE_DRAFT/);
});

test('the Chrome draft dialog only queues the displayed proposal, without executing or exposing unselected facts', {
  timeout:120000,skip:!playwright && 'set KIANA_PLAYWRIGHT to playwright/index.mjs',
}, async t => {
  const {web,query,requests} = await privateDesk(t,true);
  const {chromium} = await import(pathToFileURL(playwright));
  const browser = await chromium.launch({headless:true,executablePath:process.env.KIANA_CHROME});
  t.after(() => browser.close());
  const page = await browser.newPage({viewport:{width:390,height:844},isMobile:true,hasTouch:true,locale:'zh-CN'});
  const errors=[];
  page.on('pageerror',e => errors.push(e.message));
  page.setDefaultTimeout(17000);
  await page.goto(web.url);
  await page.waitForSelector('#connection.ready');
  await page.locator('#composer textarea').fill(query);
  await page.locator('#send').click();
  await page.locator('#draft-review').click();
  await page.locator('#draft[open]').waitFor();
  assert.match(await page.locator('#draft-content').textContent(),/gallery.*周五上午.*file:manifest.json json-valid/);
  assert.doesNotMatch(await page.locator('body').innerText(),/SOURCE_ONLY/);
  assert.equal((await web.read()).portfolio.tickets.length,0);
  if (process.env.KIANA_DESK_SCREENSHOTS) {
    await page.screenshot({path:join(process.env.KIANA_DESK_SCREENSHOTS,'draft.png')});
  }
  await page.locator('#draft-close').click();
  assert.equal(await page.locator('#draft-content').textContent(),'');
  await page.locator('#draft-review').click();
  await page.locator('#draft-send').click();
  await page.locator('#draft-review').waitFor({state:'hidden'});
  const result = await web.read();
  assert.equal(result.draft,false);
  assert.equal(result.portfolio.tickets.length,1);
  assert.equal(result.portfolio.tickets[0].state,'queued');
  assert.match(result.portfolio.tickets[0].objective,/周五上午/);
  assert.equal(result.portfolio.tickets[0].receipt,null);
  assert.doesNotMatch(JSON.stringify(result.portfolio),/SOURCE_ONLY/);
  assert.equal(requests.length,2);
  assert.deepEqual(errors,[]);
});
