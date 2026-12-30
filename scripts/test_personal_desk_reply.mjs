// Read the answer in the receiving project. No answer text belongs in the
// desk's automatic status, conversation, approval, or next provider request.
import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { mkdir, readFile, readdir, unlink, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';
import { promisify } from 'node:util';
import { fixture } from './personal_desk_fixture.mjs';

const answer = '相册编号为 73931。\n文档中保留了 <b>原文</b> 标记。';
// The album number is a standalone token. A timestamp or opaque ID can
// contain the same digits without carrying any text from the private reply.
const marker = /\b73931\b|PRIVATE_REPO_CONTENT/;
const options = {timeout:120000};

test('privacy checks distinguish the album number from digits in receipt metadata', () => {
  assert.match(answer,marker);
  assert.match(JSON.stringify({text:'73931'}),marker);
  assert.match('PRIVATE_REPO_CONTENT',marker);
  assert.doesNotMatch(JSON.stringify({startedAtMs:1797690073931}),marker);
});

async function project(t, response = answer) {
  const run = await fixture(t, input => {
    const names = input.tools?.map(tool => tool.function.name) ?? [];
    if (names.includes('dispatch_project')) return '已核对项目状态。';
    if (!names.includes('read')) return JSON.stringify({action:'dispatch',steps:['核对相册说明']});
    if (!input.messages.some(message => message.role === 'tool')) {
      return {name:'read',args:{path:'README.md'}};
    }
    return response;
  });
  const {cli,initProject,env,cwd,binary} = run;
  await initProject();
  await cli('link','gallery');
  await run.linkOther();
  const other = join(env.HOME,'second-project');
  const portfolio = async () => JSON.parse(await cli('portfolio','--json')).tickets;
  const dispatch = async (criterion = 'file:README.md exists') => {
    await cli('dispatch','gallery','请读取说明并告诉我相册编号','--accept',criterion);
    return (await portfolio()).find(ticket => ticket.state === 'queued').id;
  };
  const id = await dispatch();
  const ticket = async () => (await portfolio()).find(row => row.id === id);
  const take = async () => {
    assert.doesNotMatch(await cli('take',id),marker);
    const row = await ticket();
    assert.equal(row.state,'accepted');
    assert.doesNotMatch(JSON.stringify(row),marker);
    return row.receipt;
  };
  async function execute(args, dir = cwd) {
    const op = promisify(execFile)(binary,['--offline',...args],{env,cwd:dir,timeout:30000});
    op.child.stdin.end();
    return (await op).stdout;
  }
  return {...run,id,other,ticket,take,dispatch,execute};
}

test('the original project can show an accepted reply without passing it into Personal PM',options,async t => {
  const {cli,other,id,take,ticket,env,requests,execute,dispatch} = await project(t);
  await assert.rejects(cli('result',id));
  const receipt = await take();
  const n = requests.length;
  assert.ok(n >= 2);
  await assert.rejects(execute(['work','result',id],other));
  const desk = join(env.KIANA_CODING_AGENT_DIR,'http-daemon','personal-workspace');
  await mkdir(desk,{recursive:true,mode:0o700});
  await assert.rejects(execute(['work','result',id],desk), error => {
    assert.doesNotMatch(error.stdout + error.stderr,marker);
    return error.code !== 0;
  });
  await assert.rejects(cli('result',randomUUID()));
  await assert.rejects(cli('result',id,'--reply-stdin','123'));
  const row = JSON.parse(await cli('result',id));
  const {workId,workUid,runId,progress} = receipt;
  assert.deepEqual(row,{id,workId,workUid,runId,revision:progress.revision,project:'gallery',text:answer,truncated:false});
  const site = await execute(['--app','work','-p','/work result ' + id]);
  assert.match(site,/执行者答复/);
  assert.ok(site.includes(answer));
  assert.equal(requests.length,n);
  assert.deepEqual((await ticket()).receipt,receipt);
  const file = join(env.KIANA_CODING_AGENT_DIR,'http-daemon','personal-pm','portfolio.json');
  assert.doesNotMatch(await readFile(file,'utf8'),marker);
  await cli('-p','只读：gallery 进展如何？');
  assert.ok(requests.length > n);
  assert.doesNotMatch(JSON.stringify(requests.slice(n)),marker);
  const failed = await dispatch('file:missing.md exists');
  await assert.rejects(cli('take',failed));
  const rejected = JSON.parse(await cli('portfolio','--json')).tickets.find(r=>r.id===failed);
  assert.ok(['needs_review','failed'].includes(rejected.state));
  const pending = JSON.parse(await cli('result',failed));
  assert.deepEqual(pending,{id:failed,project:'gallery',workId:rejected.receipt.workId,
    workUid:rejected.receipt.workUid,runId:rejected.receipt.runId,revision:rejected.receipt.progress.revision,
    text:answer,truncated:false,state:rejected.state,accepted:false,
    notice:rejected.receipt.lifecycle === 'rejected' ? '尚未通过验收，项目已拒绝本次交付。':'尚未通过验收，请核对执行记录。'});
  await assert.rejects(execute(['work','result',failed],other));
  assert.doesNotMatch(JSON.stringify(rejected),marker);
  assert.deepEqual(JSON.parse(await cli('result',id)),row);
  const count = requests.length;
  for (const name of ['models.json','settings.json']) await unlink(join(env.KIANA_CODING_AGENT_DIR,name));
  assert.deepEqual(JSON.parse(await cli('result',id)),row);
  await cli('unlink','gallery');
  await assert.rejects(cli('result',id));
  assert.equal(requests.length,count);
});

test('missing or mismatched local entries never fall back to Worker history or change acceptance',options,async t => {
  const {cli,id,take,ticket,env,requests} = await project(t,answer + Array.from({length:4000},(_,i)=>String.fromCharCode(0x4e00+i)).join(''));
  const receipt = await take();
  const count = requests.length;
  const result = JSON.parse(await cli('result',id));
  assert.ok(result.truncated);
  assert.ok(result.text.startsWith(answer));
  assert.ok(Buffer.byteLength(result.text) <= 8192);
  assert.ok(Buffer.byteLength(result.text) >= 8190);
  assert.doesNotMatch(result.text,/\uFFFD/);
  const tag = 'kiana.work.handoff_reply.v1';
  const files = await readdir(env.HOME,{recursive:true});
  let checked = 0;
  for (const name of files.filter(name => name.endsWith('.jsonl'))) {
    const path = join(env.HOME,name);
    const original = await readFile(path,'utf8');
    if (!original.includes(tag)) continue;
    checked++;
    const replace = async change => {
      const lines = original.split('\n').map(line => {
        if (!line.includes(tag)) return line;
        const entry = JSON.parse(line);
        assert.equal(entry.data.runId,receipt.runId);
        change(entry);
        return JSON.stringify(entry);
      });
      await writeFile(path,lines.join('\n'));
      await assert.rejects(cli('result',id));
    };
    await replace(entry => {entry.data.runId = randomUUID();});
    await replace(entry => {entry.data.text = 'bad\u202eoutput';});
    await replace(entry => {entry.customType = 'old.unavailable';});
    await writeFile(path,original);
  }
  assert.equal(checked,1);
  assert.deepEqual((await ticket()).receipt,receipt);
  assert.deepEqual(JSON.parse(await cli('result',id)),result);
  assert.equal(requests.length,count);
});

test('the web query requires the authorized directory, origin, current revision and exact Run',options,async t => {
  const {id,take,open,close,cwd,other,requests} = await project(t);
  const {runId} = await take();
  const count = requests.length;
  let web = await open('--personal-settings');
  const post = (extra = {},origin) => web.post('project-result',{revision:0,id,runId,...extra},origin);
  assert.equal((await post()).status,404);
  await close();
  web = await open('--project-dir',other,'--source-dir',cwd);
  assert.equal((await post()).status,409);
  await close();
  web = await open('--project-dir',cwd);
  assert.equal((await post({},'https://other.invalid')).status,403);
  assert.equal((await post({path:cwd})).status,400);
  assert.equal((await post({project:'gallery'})).status,400);
  assert.equal((await post({id:'invalid'})).status,400);
  assert.equal((await post({id:randomUUID()})).status,409);
  assert.equal((await post({revision:7})).status,409);
  assert.equal((await post({runId:randomUUID()})).status,409);
  const read = await post();
  assert.equal(read.status,200);
  assert.match(read.headers.get('cache-control'),/no-store/);
  assert.equal((await read.json()).text,answer);
  assert.doesNotMatch(JSON.stringify(await web.read()),marker);
  assert.equal(requests.length,count);
});

test('only the requesting page shows plain text and clears it on close or disconnect',{
  ...options,skip:!process.env.KIANA_PLAYWRIGHT && 'set KIANA_PLAYWRIGHT to playwright/index.mjs',
},async t => {
  const {id,take,open,cwd,requests} = await project(t);
  await take();
  const count = requests.length;
  const web = await open('--project-dir',cwd);
  const {chromium} = await import(pathToFileURL(process.env.KIANA_PLAYWRIGHT));
  const browser = await chromium.launch({headless:true,executablePath:process.env.KIANA_CHROME});
  t.after(()=>browser.close());
  const context = await browser.newContext({viewport:{width:390,height:844},isMobile:true,hasTouch:true,locale:'zh-CN'});
  context.setDefaultTimeout(12000);
  const errors = [],reads = [];
  async function connect() {
    const page = await context.newPage();
    page.on('pageerror',e=>errors.push(e.message));
    page.on('request',r=>{if (r.url().endsWith('/api/project-result')) reads.push(page);});
    await page.goto(web.url);
    await page.waitForSelector('#connection.ready');
    await page.locator('#projects-tab').click();
    await page.locator('details[data-id="' + id + '"] summary').click();
    return page;
  }
  const page = await connect(),other = await connect();
  const show = page.locator('.show-reply');
  const body = page.locator('#reply-body');
  assert.equal(reads.length,0);
  await show.click();
  await page.locator('#reply-body:has-text("73931")').waitFor();
  assert.equal(await body.textContent(),answer);
  assert.equal(await body.locator('b').count(),0);
  assert.equal(await page.locator('#project-reply').evaluate(d=>d.scrollWidth <= d.clientWidth + 1),true);
  assert.equal(reads.length,1);
  assert.equal(reads[0],page);
  if (process.env.KIANA_DESK_SCREENSHOTS) {
    await page.screenshot({path:join(process.env.KIANA_DESK_SCREENSHOTS,'reply.png')});
  }
  await other.locator('#refresh').click();
  assert.doesNotMatch(await other.content(),marker);
  assert.doesNotMatch(JSON.stringify(await web.read()),marker);
  await page.locator('#reply-close').click();
  assert.equal(await body.textContent(),'');
  // A delayed project read must not repopulate the page after dismissal.
  await page.evaluate(()=>{
    const send = window.fetch;
    window.fetch = async function (url,options) {
      if (url !== '/api/project-result') return send.call(this,url,options);
      window.fetch = send;
      const response = await send.call(this,url,options);
      await response.clone().text();
      await new Promise(resolve=>{window.releaseProjectReply = resolve;});
      return response;
    };
  });
  await show.click();
  await page.waitForFunction(()=>typeof window.releaseProjectReply === 'function');
  await page.keyboard.press('Escape');
  await page.locator('#project-reply').waitFor({state:'hidden'});
  assert.equal(await body.textContent(),'');
  await page.evaluate(async ()=>{
    window.releaseProjectReply();
    delete window.releaseProjectReply;
    await new Promise(resolve=>setTimeout(resolve,0));
  });
  assert.equal(await body.textContent(),'');
  await show.click();
  await page.locator('#reply-body:has-text("73931")').waitFor();
  await page.locator('#lock').evaluate(button=>button.click());
  assert.equal(await body.textContent(),'');
  assert.equal(await page.locator('#project-reply').isVisible(),false);
  assert.equal(reads.length,3);
  assert.equal(requests.length,count);
  assert.deepEqual(errors,[]);
});
