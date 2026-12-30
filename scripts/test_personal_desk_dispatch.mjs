// Real CLI and HTTP transport. The only synthetic part is the local model.
import assert from 'node:assert/strict';
import {readFile, writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import test from 'node:test';
import {pathToFileURL} from 'node:url';
import {fixture} from './personal_desk_fixture.mjs';

async function propose(web, text = '给 gallery 安排一次检查 WEB_DISPATCH') {
  const {revision} = await web.read();
  assert.equal((await web.post('turn',{revision,text})).status,202);
  const view = await web.idle();
  assert.equal(view.problem,null);
  assert.equal(view.dispatch,true);
  return preview(web);
}
async function preview(web,id,note) {
  const {revision} = await web.read();
  const response = await web.post('dispatch',{action:'preview',revision,id,note});
  assert.equal(response.status,200);
  return response.json();
}
function decide(web,{revision,token},choice = 'start') {
  return web.post('dispatch',{action:'resolve',revision,token,choice});
}
async function waitFor(web, predicate) {
  for (let i=0;i<150;i++) {
    const view = await web.read();
    if (predicate(view)) return view;
    await delay(200);
  }
  const last = await web.read();
  assert.fail('No expected transition: ' + JSON.stringify(last.portfolio.tickets.map(t => [t.state,t.delivery])));
}

test('one card authorizes one reviewed claim, reports survive restart and rework gets a new ID', {timeout:120000}, async t => {
  const {cli,initProject,requests,open,close,cwd} = await fixture(t);
  await initProject();
  await cli('link','gallery');
  let web = await open('--project-dir','.');
  const card = await propose(web);
  assert.equal(card.card.project,'gallery');
  assert.equal(card.policy.mode,'workspace');
  assert.ok(card.policy.projectPmBudget > 0);
  assert.ok(!JSON.stringify(card).includes(cwd));
  assert.equal((await web.read()).portfolio.tickets.length,0);
  const action = {action:'resolve',revision:card.revision,token:card.token,choice:'start'};
  assert.equal((await web.post('dispatch',{...action,project:'billing'})).status,400);
  assert.equal((await web.post('dispatch',action,'https://unrelated.invalid')).status,403);
  assert.equal((await decide(web,{...card,token:'wrong'})).status,409);
  assert.equal((await decide(web,card)).status,200);
  assert.equal((await decide(web,card)).status,409);
  const done = await waitFor(web,v=>v.portfolio.tickets[0]?.state==='accepted');
  const [first] = done.portfolio.tickets;
  assert.equal(done.progress.today,1);
  assert.equal(first.activity.reports.length,1);
  assert.equal(first.activity.reports[0].read,false);
  assert.ok(first.activity.startedAtMs >= first.createdAtMs);
  assert.ok(!JSON.stringify(done).includes('PRIVATE_REPO_CONTENT'));
  const count = requests.length;
  await close();
  web = await open('--project-dir','.');
  const after = await web.read();
  assert.deepEqual(after.portfolio.tickets[0].activity,first.activity);
  assert.equal(after.dispatch,false);
  assert.equal((await decide(web,card)).status,409);
  assert.equal((await web.post('dispatch',{action:'read',id:first.id,state:'accepted'})).status,200);
  const read = (await web.read()).portfolio.tickets[0];
  assert.equal(read.state,'accepted');
  assert.equal(read.activity.reports[0].read,true);
  assert.equal(requests.length,count);
  const again = await preview(web,first.id,'再次核对说明');
  assert.equal(again.card.parent,first.id);
  assert.equal((await web.read()).portfolio.tickets.length,1);
  assert.equal((await decide(web,again)).status,200);
  const rework = await waitFor(web,v => v.portfolio.tickets.some(r => r.id !== first.id && r.state === 'accepted'));
  const original = rework.portfolio.tickets.find(r=>r.id===first.id);
  assert.deepEqual(original,read);
  assert.equal(rework.portfolio.tickets.find(r=>r.id!==first.id).activity.parent,first.id);
});

test('a failed check appears once, survives reconnect and can be dismissed without accepting it', {timeout:90000}, async t => {
  const {initProject,cli,open,close,requests} = await fixture(t);
  await initProject();
  await cli('link','gallery');
  await cli('dispatch','gallery','确认文件','--accept','file:missing.txt exists');
  let web = await open('--project-dir','.');
  const {id} = (await web.read()).portfolio.tickets[0];
  const card = await preview(web,id);
  assert.equal((await decide(web,card)).status,200);
  const view = await waitFor(web,v=>v.portfolio.tickets[0].state==='needs_review');
  const [row] = view.portfolio.tickets;
  assert.equal(view.progress.action,1);
  assert.equal(row.receipt.progress.checkResults[0].status,'failed');
  assert.deepEqual(row.activity.reports.map(r=>r.state),['needs_review']);
  const before = requests.length;
  await close();
  web = await open('--project-dir','.');
  assert.deepEqual((await web.read()).portfolio.tickets[0].activity,row.activity);
  assert.equal((await web.post('dispatch',{action:'read',id,state:'accepted'})).status,409);
  assert.equal((await web.post('dispatch',{action:'read',id,state:'needs_review'})).status,200);
  const dismissed = await web.read();
  assert.equal(dismissed.progress.action,0);
  assert.equal(dismissed.portfolio.tickets[0].state,'needs_review');
  const followup = await preview(web,id,'补齐文件');
  assert.equal(followup.card.parent,id);
  assert.equal((await decide(web,followup,'discard')).status,200);
  assert.equal((await web.read()).portfolio.tickets.length,1);
  assert.equal(requests.length,before);
});

test('a v5 failure is reported once, read access preserves the file, retry links a separate ticket', {
  timeout:90000,
}, async t => {
  const {initProject,cli,open,close,env,requests} = await fixture(t);
  await initProject();
  await cli('link','gallery');
  await cli('dispatch','gallery','核对旧版说明','--accept','file:README.md exists');
  const path = join(env.KIANA_CODING_AGENT_DIR,'http-daemon','personal-pm','portfolio.json');
  const legacy = JSON.parse(await readFile(path,'utf8'));
  // Model the pre-v7 ledger after an early failure without a Run or receipt.
  assert.equal(legacy.version,8);
  legacy.version = 5;
  delete legacy.activity;
  for (const ticket of legacy.tickets) delete ticket.origin;
  const original = legacy.tickets[0];
  original.state = 'failed';
  const bytes = JSON.stringify(legacy);
  await writeFile(path,bytes);
  let web = await open('--project-dir','.');
  const view = await web.read();
  const {id} = original;
  const [row] = view.portfolio.tickets;
  assert.equal(view.progress.action,1);
  assert.equal(row.activity.startedAtMs,undefined);
  assert.deepEqual(row.activity.reports,[{state:'failed',atMs:original.updatedAtMs,read:false}]);
  await close();
  web = await open('--project-dir','.');
  assert.deepEqual((await web.read()).portfolio.tickets[0].activity,row.activity);
  const follow = await preview(web,id,'复查后再交付');
  assert.equal(follow.card.parent,id);
  assert.equal((await web.read()).portfolio.tickets.length,1);
  assert.equal(await readFile(path,'utf8'),bytes);
  assert.equal(requests.length,0);
  assert.equal((await decide(web,follow)).status,200);
  const done = await waitFor(web,v => v.portfolio.tickets.some(r => r.state === 'accepted'));
  assert.equal(done.portfolio.tickets.find(r=>r.id!==id).activity.parent,id);
  assert.equal(done.progress.action,1);
  assert.equal((await web.post('dispatch',{action:'read',id,state:'failed'})).status,200);
  assert.equal((await web.read()).progress.action,0);
  const migrated = JSON.parse(await readFile(path,'utf8'));
  assert.deepEqual(migrated.tickets[0],original);
  const retry = migrated.tickets.find(ticket=>ticket.id!==id);
  assert.equal(retry.origin[0].text,'复查后再交付');
  assert.ok(retry.receiptHistory.length > 0);
  // History alone needs v10. Execution evidence on either receipt raises it to v11.
  const receipts = [retry.receipt,...retry.receiptHistory.map(entry=>entry.receipt)];
  assert.ok(receipts.some(receipt=>receipt?.progress?.execution != null));
  assert.equal(migrated.version,11);
  assert.deepEqual(migrated.activity[id].reports,[{...row.activity.reports[0],read:true}]);
});

test('seven-day delivery history uses the acceptance time and leaves the full ledger intact', {
  timeout:60000,
}, async t => {
  const {initProject,cli,open,close,env,requests} = await fixture(t);
  await initProject();
  await cli('link','gallery');
  await cli('dispatch','gallery','核对说明','--accept','file:README.md exists');
  const {id} = JSON.parse(await cli('portfolio','--json')).tickets[0];
  await cli('take',id);
  const path = join(env.KIANA_CODING_AGENT_DIR,'http-daemon','personal-pm','portfolio.json');
  const ledger = JSON.parse(await readFile(path,'utf8'));
  const [event] = ledger.activity[id].reports;
  assert.equal(event.state,'accepted');
  const count = requests.length;
  // Advance the age of the actual verdict while keeping a newer ticket update.
  for (const days of [2,8]) {
    event.atMs = Date.now() - days * 86400000;
    ledger.tickets[0].createdAtMs = event.atMs - 2000;
    ledger.activity[id].startedAtMs = event.atMs - 1000;
    await writeFile(path,JSON.stringify(ledger));
    const web = await open();
    const state = await web.read();
    assert.equal(state.progress.today,0);
    assert.deepEqual(state.progress.items.map(i=>i.group),days === 2 ? ['delivered'] : []);
    assert.equal(state.portfolio.tickets[0].state,'accepted');
    assert.deepEqual(state.portfolio.tickets[0].activity.reports,[event]);
    assert.equal(requests.length,count);
    await close();
  }
});

test('a changed policy or charter invalidates a live review, no hidden enqueue', {timeout:90000}, async t => {
  const {cli,open,env} = await fixture(t);
  await cli('link','gallery');
  const web = await open('--project-dir','.');
  const first = await propose(web);
  const path = join(env.KIANA_CODING_AGENT_DIR,'settings.json');
  const settings = JSON.parse(await readFile(path));
  settings.workEngagement = {projectPmBudget:33000};
  await writeFile(path, JSON.stringify(settings));
  assert.equal((await decide(web,first)).status,409);
  settings.permissions = {mode:'bypass'};
  await writeFile(path, JSON.stringify(settings));
  const fresh = await preview(web);
  assert.equal(fresh.policy.projectPmBudget,33000);
  assert.match(fresh.permissionWarning,/跳过权限检查/);
  await cli('charter','gallery','--revision','0','--goal','新版目标');
  assert.equal((await decide(web,fresh)).status,409);
  assert.equal((await web.read()).portfolio.tickets.length,0);
});

test('the receiving process rejects stale limits and ticket reviews before claiming', {timeout:60000}, async t => {
  const {initProject,cli,requests,env} = await fixture(t);
  await initProject();
  await cli('link','gallery');
  await cli('dispatch','gallery','核对说明','--accept','file:README.md exists');
  const ticket = async () => JSON.parse(await cli('portfolio','--json')).tickets[0];
  const before = await ticket();
  const take = () => cli('take',before.id,'--pm-expect','0'.repeat(64));
  env.KIANA_INTERNAL_DISPATCH_LIMITS = '1'.repeat(64);
  await assert.rejects(take(),error => {
    assert.match(error.stderr,/执行权限或预算已改变/);
    assert.ok(!error.stderr.includes(env.KIANA_INTERNAL_DISPATCH_LIMITS));
    return true;
  });
  delete env.KIANA_INTERNAL_DISPATCH_LIMITS;
  await assert.rejects(take(),/changed during review/);
  assert.deepEqual(await ticket(),before);
  assert.equal(requests.length,0);
});

test('queue with a dependency requires separate confirmation after acceptance', {timeout:120000}, async t => {
  let prior;
  const {initProject,cli,open,requests} = await fixture(t, request => {
    const names = request.tools?.map(tool => tool.function.name) ?? [];
    const replied = request.messages.some(m=>m.role==='tool');
    if (names.includes('dispatch_project') && !replied) {
      return {name:'dispatch_project',args:{project:'gallery',objective:'复核第二份说明',
        acceptance_criteria:['file:README.md exists'],deliverable:'核对报告',out_of_scope:[],after:[prior]}};
    }
    if (names.includes('read') && !replied) return {name:'read',args:{path:'README.md'}};
    return '核对说明文件';
  });
  await initProject();
  await cli('link','gallery');
  await cli('dispatch','gallery','核对第一份说明','--accept','file:README.md exists');
  prior = JSON.parse(await cli('portfolio','--json')).tickets[0].id;
  const web = await open('--project-dir','.');
  const card = await propose(web);
  assert.equal(card.deferred,true);
  assert.equal((await decide(web,card)).status,200);
  const follower = (await web.read()).portfolio.tickets.find(r=>r.id!==prior);
  assert.deepEqual(follower.waitingFor,[prior]);
  await cli('take',prior);
  const n = requests.length;
  const ready = await waitFor(web, v => v.progress.items.some(i=>i.id===follower.id && i.group==='action'));
  assert.equal(ready.portfolio.tickets.find(r=>r.id===follower.id).state,'queued');
  const launch = await preview(web,follower.id);
  assert.equal(launch.deferred,false);
  assert.equal(requests.length,n);
  assert.equal((await decide(web,launch)).status,200);
  await waitFor(web,v=>v.progress.today===2);
});

test('unregistered projects have a registration hint and no launch or queue capability', {timeout:60000}, async t => {
  const {open} = await fixture(t);
  const web = await open();
  const card = await propose(web);
  assert.equal(card.card.linked,false);
  assert.equal(card.policy,null);
  assert.equal((await decide(web,card)).status,409);
  assert.equal((await decide(web,await preview(web),'queue')).status,409);
  assert.equal((await web.read()).portfolio.tickets.length,0);
});

test('owner browser confirms a visible card, opens the live timeline and acknowledges the report', {
  timeout:120000, skip: !process.env.KIANA_PLAYWRIGHT && 'set KIANA_PLAYWRIGHT to playwright/index.mjs',
}, async t => {
  const {chromium} = await import(pathToFileURL(process.env.KIANA_PLAYWRIGHT));
  const {initProject,cli,open} = await fixture(t);
  await initProject();
  await cli('link','gallery');
  const web = await open('--project-dir','.');
  const browser = await chromium.launch({headless:true,executablePath:process.env.KIANA_CHROME});
  t.after(()=>browser.close());
  const page = await browser.newPage({viewport:{width:390,height:844}});
  const errors = [];
  page.on('pageerror',e=>errors.push(e.message));
  await page.goto(web.url);
  await page.locator('#composer textarea').fill('给 gallery 安排一次检查 WEB_DISPATCH SHOW_COVERAGE');
  await page.locator('#send').click();
  await page.locator('#dispatch-review').click();
  await page.locator('#dispatch-body').getByText('执行权限与预算').waitFor();
  const details = page.locator('#dispatch-body details');
  await details.getByText('已有检查，待执行 · README.md 必须存在',{exact:true}).waitFor();
  await details.getByText('未覆盖 · manifest.json 中 ready 必须为 true',{exact:true}).click();
  await details.getByText(/建议用 json-exact/).waitFor();
  if (process.env.KIANA_DESK_SCREENSHOTS) await page.screenshot({path:join(process.env.KIANA_DESK_SCREENSHOTS,'dispatch.png')});
  assert.equal((await web.read()).portfolio.tickets.length,0);
  await page.locator('#dispatch-actions').getByText('开始',{exact:true}).click();
  await page.locator('#messages .delivery').getByText('收下').waitFor();
  await page.locator('#composer textarea').fill('只读，下一项安排？');
  await page.locator('#send').click();
  await page.locator('#messages article:last-child .answer:not(.wait)').waitFor();
  assert.equal(await page.locator('#messages article.delivery').count(),1);
  assert.match(await page.locator('#messages article:last-child').textContent(),/下一项安排/);
  await page.locator('#progress-toggle').click();
  await page.locator('#dispatch-body button').first().click();
  await page.locator('#dispatch-body').getByText('时间线').waitFor();
  const evidence = details.filter({hasText:'已验证 · README.md 必须存在'});
  await evidence.locator('summary').click();
  await evidence.getByText(/file:README\.md exists/).waitFor();
  const ticket = (await web.read()).portfolio.tickets[0];
  assert.ok(ticket.receipt.runId);
  const text = await evidence.innerText();
  assert.ok(text.includes(ticket.receipt.runId));
  assert.match(text,/file_exists · passed/);
  await details.getByText('未覆盖 · manifest.json 中 ready 必须为 true',{exact:true}).waitFor();
  assert.deepEqual(ticket.checks,['file:README.md exists']);
  await page.locator('#dispatch-actions').getByText('收下').click();
  await page.locator('#messages article.delivery').waitFor({state:'detached'});
  assert.equal((await web.read()).portfolio.tickets[0].state,'accepted');
  assert.deepEqual(errors,[]);
});

async function approvalFixture(t) {
  const actions = [];
  const setup = await fixture(t, query => {
    const tools = query.tools?.map(tool => tool.function.name) || [];
    const replied = query.messages.some(m=>m.role==='tool');
    if (tools.includes('dispatch_project')) {
      return replied ? '请核对派工卡' : {name:'dispatch_project',args:{
        project:'gallery',objective:'核对现场说明',acceptance_criteria:['file:README.md exists'],
        deliverable:'核对报告',out_of_scope:[]
      }};
    }
    if (tools.includes('read')) {
      actions.push(query);
      return replied ? '审查完毕' : {name:'bash',args:{command:'printf OWNER_REVIEWED'}};
    }
    return JSON.stringify({action:'dispatch',steps:['核对说明']});
  });
  const {env,initProject,cli,open} = setup;
  env.KIANA_WORK_APPROVAL_TIMEOUT_MS='20000';
  const path = join(env.KIANA_CODING_AGENT_DIR,'settings.json');
  const config = JSON.parse(await readFile(path,'utf8'));
  await initProject();
  await cli('link','gallery');
  const web = await open('--project-dir','.');
  // Keep PM proposal permissions independent of the project execution policy.
  config.permissions = {mode:'default'};
  await writeFile(path,JSON.stringify(config));
  assert.equal((await decide(web,await propose(web))).status,200);
  const snapshot = await waitFor(web, v=>v.approvals.length===1);
  const [card] = snapshot.approvals;
  const {requestId,ticketId,runId,workId} = card;
  assert.ok(requestId && ticketId && runId && workId && card.allowOnce && card.allowTicket);
  assert.equal(snapshot.portfolio.tickets[0].id,ticketId);
  assert.match(card.summary,/OWNER_REVIEWED/);
  assert.ok(!JSON.stringify(card).includes(env.HOME));
  return {...setup,actions,web,answer:{requestId,ticketId,decision:'once'}};
}

test('owner approval is bound to its live request and accepts exactly one answer', {timeout:90000}, async t=>{
  const {web,answer} = await approvalFixture(t);
  const post = (patch={},origin)=>web.post('approvals',{...answer,...patch},origin);
  assert.equal((await post({},'https://unrelated.invalid')).status,403);
  assert.equal((await post({ticketId:'unrelated'})).status,409);
  assert.equal((await post({decision:'deny',reason:'  '})).status,409);
  assert.equal((await post({token:'extra'})).status,400);
  const answers = await Promise.all([post(),post()]);
  assert.deepEqual(answers.map(r=>r.status).sort(),[200,409]);
  const view = await waitFor(web,v=>v.portfolio.tickets[0].state==='accepted');
  assert.deepEqual(view.approvals,[]);
  assert.equal((await post()).status,409);
});

test('owner browser reopens a pending request and rejects it with a reason', {
  timeout:90000, skip:!process.env.KIANA_PLAYWRIGHT,
}, async t=>{
  const {open,close,answer} = await approvalFixture(t);
  await close();
  const web = await open('--project-dir','.');
  const {chromium} = await import(pathToFileURL(process.env.KIANA_PLAYWRIGHT));
  const browser = await chromium.launch({headless:true,executablePath:process.env.KIANA_CHROME});
  t.after(()=>browser.close());
  const p = await browser.newPage({viewport:{width:390,height:844}});
  p.setDefaultTimeout(10000);
  const errors=[];
  p.on('pageerror',e=>errors.push(e.message));
  await p.goto(web.url);
  await p.locator('#progress-toggle').filter({hasText:'需要你 1'}).click();
  await p.locator('#dispatch-body button').filter({hasText:'需要审批'}).click();
  await p.locator('#dispatch-body').getByText(/OWNER_REVIEWED/).waitFor();
  assert.equal((await web.read()).approvals[0].requestId,answer.requestId);
  const reject = p.getByRole('button',{name:'拒绝并说明'});
  await reject.click();
  await p.getByText(/请填写拒绝说明/).waitFor();
  await p.getByLabel('拒绝说明',{exact:true}).fill('请使用已有记录');
  const posted = p.waitForResponse(r=>r.url()===web.origin+'/api/approvals');
  await reject.click();
  assert.equal((await posted).status(),200);
  await waitFor(web,v=>v.approvals.length===0);
  assert.equal((await web.post('approvals',answer)).status,409);
  assert.deepEqual(errors,[]);
});
