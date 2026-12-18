// One explicit comparison in the receiving checkout, never a new verdict.
import assert from 'node:assert/strict';
import test from 'node:test';
import { execFile } from 'node:child_process';
import { chmod, mkdir, readFile, rename, unlink, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { promisify } from 'node:util';
import { fixture, textContent } from './personal_desk_fixture.mjs';

async function accepted(t) {
  const run = await fixture(t);
  const {cli,initProject} = run;
  await initProject();
  await cli('link','gallery');
  await run.linkOther();
  const portfolio = async () => JSON.parse(await cli('portfolio','--json'));
  await cli('dispatch','gallery','核对相册说明','--accept','file:README.md exists');
  const id = (await portfolio()).tickets[0].id;
  await cli('take',id);
  const ticket = async () => (await portfolio()).tickets.find(ticket => ticket.id === id);
  const original = await ticket();
  assert.equal(original.state,'accepted');
  return {...run,id,ticket,original};
}

test('a site report compares Git versions without editing the verdict or sending checkout data', {
  timeout:100000,
}, async t => {
  const {cli,binary,env,cwd,ticket,id,original,requests} = await accepted(t);
  const count = requests.length;
  const report = async () => JSON.parse(await cli('report','gallery','--json'));
  const same = await report();
  assert.equal(same.project,'gallery');
  assert.equal(same.results.length,1);
  assert.equal(same.results[0].id,id);
  assert.equal(same.results[0].status,'same');
  assert.ok(same.observedAtMs >= original.updatedAtMs);
  assert.doesNotMatch(JSON.stringify(same),/README|billing|git:|PRIVATE_|\/tmp\//);
  await assert.rejects(cli('report','billing'));
  await assert.rejects(cli('report','gallery','--cwd',cwd));
  const attempt = promisify(execFile)(binary,['--offline','work','report','gallery'],{
    cwd:join(env.HOME,'second-project'),env,timeout:30000,
  });
  attempt.child.stdin.end();
  await assert.rejects(attempt);
  const file = join(cwd,'PRIVATE_LOCAL_CHANGE');
  await writeFile(file,'PRIVATE_FILE_CONTENT');
  // No periodic inspection or automatic mutation on portfolio reads.
  assert.equal((await ticket()).siteCheck.status,'same');
  const changed = await report();
  assert.equal(changed.results[0].status,'changed');
  const reviewed = await ticket();
  assert.deepEqual(reviewed.siteCheck,{observedAtMs:changed.observedAtMs,status:'changed'});
  assert.deepEqual(reviewed.receipt,original.receipt);
  assert.equal(reviewed.updatedAtMs,original.updatedAtMs);
  assert.equal(reviewed.state,'accepted');
  assert.match(await cli('portfolio'),/版本已变化/);
  assert.equal(requests.length,count);
  await cli('-p','gallery 的交付还是上次的版本吗？');
  const evidence = textContent(requests.at(-1));
  assert.match(evidence,/siteCheck/);
  assert.match(evidence,/changed/);
  assert.ok(evidence.includes(String(changed.observedAtMs)));
  assert.doesNotMatch(evidence,/PRIVATE_|billing/);
  await cli('-p','billing 需要做什么？');
  assert.doesNotMatch(textContent(requests.at(-1)),/siteCheck|PRIVATE_|gallery/);
  // A missing checkout cannot silently leave a green comparison visible.
  await rename(join(cwd,'.git'),join(cwd,'.testing-away'));
  assert.equal((await report()).results[0].status,'unknown');
  assert.equal((await ticket()).siteCheck.status,'unknown');
  await rename(join(cwd,'.testing-away'),join(cwd,'.git'));
  await unlink(file);
  assert.equal((await report()).results[0].status,'same');
  await cli('dispatch','gallery','下一次交付','--after',id,'--accept','file:README.md exists');
  const next = JSON.parse(await cli('portfolio','--json')).tickets.find(row=>row.state==='queued');
  await cli('take',next.id);
  assert.equal((await ticket()).siteCheck ?? null,null);
  assert.equal((await report()).results.length,2);
  await cli('charter','gallery','--revision','0','--goal','相册第二版');
  assert.equal((await ticket()).outdated,true);
  assert.equal((await ticket()).siteCheck ?? null,null);
  await assert.rejects(report());
});

test('a Git caller cannot redirect a site report to another checkout via its environment', {
  timeout:70000,
}, async t => {
  const {binary,cwd,env,ticket,original,requests} = await accepted(t);
  const count = requests.length;
  const other = join(env.HOME,'second-project');
  // Simulate a hook in a separate checkout of exactly the recorded version.
  await promisify(execFile)('git',['clone','--quiet','--local',cwd,other],{env,timeout:15000});
  const work = async () => {
    const proc = promisify(execFile)(binary,['--offline','work','report','gallery','--json'],{
      cwd,timeout:25000,env:{...env,GIT_DIR:join(other,'.git'),GIT_WORK_TREE:other,
        GIT_INDEX_FILE:join(other,'.git','index'),GIT_COMMON_DIR:join(other,'.git')},
    });
    proc.child.stdin.end();
    return JSON.parse((await proc).stdout).results[0].status;
  };
  await writeFile(join(cwd,'real-change.txt'),'the registered project has changed');
  assert.equal(await work(),'changed');
  await unlink(join(cwd,'real-change.txt'));
  await writeFile(join(other,'foreign-change.txt'),'unrelated');
  assert.equal(await work(),'same');
  assert.deepEqual((await ticket()).receipt,original.receipt);
  assert.equal(requests.length,count);
});

test('a browser can request a comparison only for an explicitly authorized project', {
  timeout:100000,skip:!process.env.KIANA_PLAYWRIGHT && 'set KIANA_PLAYWRIGHT to playwright/index.mjs',
}, async t => {
  const {open,close,requests,cwd,id,ticket,original} = await accepted(t);
  const count = requests.length;
  let web = await open('--personal-settings');
  const post = (fields,origin)=>web.post('site-check',{revision:0,project:'gallery',...fields},origin);
  assert.equal((await post({})).status,404);
  await close();
  web = await open('--project-dir',cwd);
  assert.equal((await post({project:'billing'})).status,403);
  assert.equal((await post({path:cwd})).status,400);
  assert.equal((await post({},'https://other.invalid')).status,403);
  assert.equal((await post({revision:200})).status,409);
  assert.equal((await ticket()).siteCheck ?? null,null);
  await writeFile(join(cwd,'PRIVATE_PENDING_FILE'),'content');
  const {chromium} = await import(pathToFileURL(process.env.KIANA_PLAYWRIGHT));
  const browser = await chromium.launch({headless:true,executablePath:process.env.KIANA_CHROME});
  t.after(()=>browser.close());
  const page = await browser.newPage({viewport:{width:390,height:844},isMobile:true,hasTouch:true,locale:'zh-CN'});
  page.setDefaultTimeout(12000);
  const errors=[];
  page.on('pageerror',e=>errors.push(e.message));
  await page.goto(web.url);
  await page.waitForSelector('#connection.ready');
  await page.locator('#projects-tab').click();
  const card = page.locator('details[data-id="' + id + '"]');
  await card.locator('summary').click();
  const review=card.getByRole('button',{name:'核对项目版本',exact:true});
  await review.click();
  await card.locator('summary').getByText('版本已变化',{exact:false}).waitFor();
  assert.equal(await page.locator('body').evaluate(b=>b.scrollWidth<=b.clientWidth+1),true);
  if(process.env.KIANA_DESK_SCREENSHOTS) {
    await page.screenshot({path:join(process.env.KIANA_DESK_SCREENSHOTS,'site-check.png')});
  }
  assert.equal((await post({})).status,409);
  const data=await web.read();
  assert.doesNotMatch(JSON.stringify(data),/PRIVATE_|\/tmp\//);
  assert.equal(data.portfolio.tickets[0].siteCheck.status,'changed');
  await unlink(join(cwd,'PRIVATE_PENDING_FILE'));
  await review.click();
  await card.getByText('版本一致',{exact:false}).first().waitFor();
  assert.equal((await ticket()).siteCheck.status,'same');
  assert.deepEqual((await ticket()).receipt,original.receipt);
  assert.equal(requests.length,count);
  assert.deepEqual(errors,[]);
});

test('a slow observer cannot replace a later site report and never holds the ledger lock across Git', {
  timeout:90000, skip:process.platform === 'win32' && 'temporary POSIX Git wrapper',
}, async t => {
  const {binary,cwd,env,cli,ticket,requests} = await accepted(t);
  const count = requests.length;
  const wrapper = join(env.HOME,'test-git');
  await mkdir(wrapper);
  const ready = join(wrapper,'ready');
  const release = join(wrapper,'release');
  const executable = join(wrapper,'git');
  await writeFile(executable, `#!/bin/sh
if [ "$1" = rev-parse ] && [ "$2" = --show-toplevel ]; then
  echo observed > "$READY"
  n=0
  while [ ! -e "$RELEASE" ]; do
    n=$((n+1))
    if [ "$n" -ge 200 ]; then exit 1; fi
    sleep 0.05
  done
fi
PATH="$ORIGINAL_PATH"
export PATH
exec git "$@"
`);
  await chmod(executable,0o700);
  const late=promisify(execFile)(binary,['--offline','work','report','gallery','--json'],{
    cwd,timeout:25000,env:{...env,PATH:wrapper + ':' + env.PATH,ORIGINAL_PATH:env.PATH,READY:ready,RELEASE:release},
  });
  late.child.stdin.end();
  const outcome = late.then(() => null, e => e.code);
  try {
    for(let i=0;i<250 && !await readFile(ready).catch(()=>null);i++) {
      await new Promise(resolve=>setTimeout(resolve,25));
    }
    assert.match(await readFile(ready,'utf8'),/observed/);
    const latest = JSON.parse(await cli('report','gallery','--json'));
    assert.equal(latest.results[0].status,'same');
    await writeFile(join(cwd,'later-file'),'not part of the reviewed version');
    await writeFile(release,'');
    assert.equal(await outcome,2);
    assert.deepEqual((await ticket()).siteCheck,{observedAtMs:latest.observedAtMs,status:'same'});
    assert.match(await cli('report','gallery'),/版本已变化/);
    assert.equal(requests.length,count);
  } finally {
    await writeFile(release,'');
    await outcome;
  }
});
