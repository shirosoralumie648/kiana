// Real local tools and Work ledger, scripted model decisions. Only writes to
// a disposable Git checkout. The PM never receives the Worker's file body.
import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {writeFileSync} from 'node:fs';
import {readFile, readdir, stat, writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import test from 'node:test';
import {fixture, textContent} from './personal_desk_fixture.mjs';

test('a budget flag cannot send a Work command to the model as ordinary chat', async t => {
  const {binary,cwd,env,requests,cli} = await fixture(t,() => 'LITERAL_REPLY');
  const run = args => {
    const child = promisify(execFile)(binary,['--offline',...args],{cwd,env,timeout:30000});
    child.child.stdin.end();
    return child;
  };
  const budget = ['--max-turns','5'];
  for (const args of [
    [...budget,'work','link','gallery'],
    ['work',...budget,'dispatch','gallery','PRIVATE_COMMAND'],
    ['--model','fixture/pm-test','work','portfolio','--json'],
  ]) {
    await assert.rejects(run(args),e => e.code === 2 && /kiana work <command>/.test(e.stderr));
  }
  assert.equal(JSON.parse(await cli('home','--json')).ready,false);
  const agenda = await run([...budget,'work','-p','/work agenda']);
  assert.match(agenda.stdout,/个人安排/);
  assert.deepEqual(JSON.parse(await cli('portfolio','--json')).projects,[]);
  assert.equal(requests.length,0);
  for (const literal of [['-p','work'],['-p','--','work']]) {
    assert.match((await run([...budget,...literal])).stdout,/LITERAL_REPLY/);
  }
  assert.equal(requests.length,2);
  for (const req of requests) {
    assert.ok(req.tools.some(tool => tool.function.name === 'read'));
    assert.doesNotMatch(textContent(req),/PRIVATE_COMMAND/);
  }
});

test('direct Agent can write in the chosen checkout without provisioning a Personal PM', async t => {
  const path = 'standalone.json';
  const {cli,binary,cwd,env,initProject,requests} = await fixture(t, query =>
    query.messages.some(m => m.role === 'tool') ? 'DIRECT_COMPLETE' :
      {name:'write',args:{path,content:JSON.stringify({mode:'standalone'})}});
  await initProject();
  const launch = promisify(execFile)(binary,['--offline','--app','agent','-p','Create standalone.json'],
    {cwd,env,timeout:30000});
  launch.child.stdin.end();
  assert.match((await launch).stdout,/DIRECT_COMPLETE/);
  assert.deepEqual(JSON.parse(await readFile(join(cwd,path),'utf8')),{mode:'standalone'});
  assert.equal(requests.length,2);
  const names = requests[0].tools.map(tool => tool.function.name);
  assert.ok(names.includes('write'));
  assert.ok(names.includes('update_plan'));
  assert.ok(!names.includes('dispatch_project'));
  assert.equal(JSON.parse(await cli('home','--json')).ready,false);
});

test('personal and project Work name the same roles they grant tools to', async t => {
  const {binary,cwd,env,requests,cli,initProject} = await fixture(t,() => 'ROLE_OK');
  await initProject();
  await cli('link','gallery');
  await cli('-p','/work personal set 出行 私人行程 PRIVATE_ITINERARY');
  await cli('-p','/work agenda add 明天 PRIVATE_AGENDA');
  await cli('-p','DESK_ONLY_TURN 请解释你的职责');
  const project = promisify(execFile)(binary,['--offline','--app','work','-p','出行 SITE_ONLY_TURN 请解释你的职责'],
    {cwd,env,timeout:30000});
  project.child.stdin.end();
  assert.match((await project).stdout,/ROLE_OK/);
  await cli('-p','DESK_RETURN 请解释你的职责');
  assert.equal(requests.length,3);
  const tools = request => request.tools.map(tool => tool.function.name);
  for (const desk of [requests[0],requests[2]]) {
    assert.match(textContent(desk),/Personal PM at their independent management desk/);
    assert.doesNotMatch(textContent(desk),/SITE_ONLY_TURN|the Project PM for this workspace/);
    assert.ok(tools(desk).includes('dispatch_project'));
    assert.ok(!tools(desk).some(name => ['task','read','write','peek_source'].includes(name)));
  }
  const site = requests[1];
  assert.match(textContent(site),/the Project PM for this workspace/);
  assert.match(textContent(site),/Project PM Home/);
  assert.doesNotMatch(JSON.stringify(site),
    /Personal PM Home|Personal PM only|the user's Personal PM|PRIVATE_ITINERARY|PRIVATE_AGENDA|DESK_ONLY_TURN/);
  assert.ok(tools(site).includes('task'));
  assert.ok(!tools(site).some(name => ['dispatch_project','read','write'].includes(name)));
});

test('a reply cut off after dispatch directs the user to check the surviving handoff', async t => {
  const {cli,requests} = await fixture(t);
  await cli('link','gallery');
  await assert.rejects(cli('--max-turns','1','-p','请交给 gallery 核对说明 WEB_DISPATCH'),
    error => error.code === 1 && /kiana work portfolio/.test(error.stderr));
  const tickets = JSON.parse(await cli('portfolio','--json')).tickets;
  assert.equal(tickets.length,1);
  assert.equal(tickets[0].state,'queued');
  assert.ok(tickets[0].takeHint.includes('kiana work take ' + tickets[0].id));
  assert.ok((await cli('portfolio')).includes(tickets[0].takeHint));
  assert.equal(requests.length,1);
});

test('a user can review a project without granting a new dispatch, including an unsolicited call', {
  timeout:60000,
}, async t => {
  let attempted = false;
  const {cli,requests} = await fixture(t, () => {
    if (attempted) return '已查看。';
    attempted = true;
    return {name:'dispatch_project',args:{
      project:'gallery',objective:'UNEXPECTED_ORDER',acceptance_criteria:['file:README.md exists'],
    }};
  });
  await cli('link','gallery');
  await cli('dispatch','gallery','EXISTING_ORDER','--accept','file:README.md exists');
  for (const question of ['gallery 的进展如何？不要派工。','只读：gallery 看看现有委托']) {
    const start = requests.length;
    await cli('-p',question);
    assert.ok(requests.length>start);
    for (const req of requests.slice(start)) {
      assert.equal(req.tools?.length ?? 0,0);
      assert.match(textContent(req),/EXISTING_ORDER/);
    }
  }
  assert.ok(attempted);
  const {tickets} = JSON.parse(await cli('portfolio','--json'));
  assert.deepEqual(tickets.map(t => t.objective),['EXISTING_ORDER']);
  await cli('-p','把下一步交给 gallery');
  assert.ok(requests.at(-1).tools.some(t => t.function.name === 'dispatch_project'));
});

test('a private Work changes the discussion without turning the desk into an execution project', {
  timeout:75000,
}, async t => {
  let attempted = false;
  const {cli,binary,cwd,env,requests} = await fixture(t, query => {
    if (!attempted && textContent(query).includes('PRIVATE_READING')) {
      attempted = true;
      return {name:'task',args:{task:'Unexpected local worker',description:'No local execution'}};
    }
    return '已核对讨论范围。';
  });
  const names = request => request.tools.map(tool => tool.function.name);
  await cli('link','gallery');
  await cli('-p','/work create 读书计划');
  await cli('-p','PRIVATE_READING 整理读书计划');
  assert.ok(attempted);
  for (const request of requests) {
    assert.match(textContent(request),/discussing a private Work/);
    // A private Work can retrieve its own archived tool observations. It
    // still cannot read a project checkout, launch a worker or dispatch it.
    assert.ok(names(request).every(name=>[
      'AskUserQuestion','edit_workbench','peek_artifact','update_plan','wait','send_message_to_user',
    ].includes(name)), JSON.stringify(names(request)));
  }
  assert.deepEqual(JSON.parse(await cli('portfolio','--json')).tickets,[]);
  await cli('-p','/work home');
  await cli('-p','gallery 进展如何');
  assert.ok(names(requests.at(-1)).includes('dispatch_project'));
  assert.doesNotMatch(textContent(requests.at(-1)),/PRIVATE_READING/);
  const project = promisify(execFile)(binary,['--offline','--app','work','-p','检查项目进度'],
    {cwd,env,timeout:30000});
  project.child.stdin.end();
  await project;
  assert.ok(names(requests.at(-1)).includes('task'));
  assert.ok(!names(requests.at(-1)).includes('dispatch_project'));
  assert.doesNotMatch(textContent(requests.at(-1)),/PRIVATE_READING/);
});

test('integration cannot use an upstream checkout changed between two approved waves', {
  timeout:90000,
}, async t => {
  let changed = false;
  const {cli,cwd,initProject,linkOther,requests,binary:binaryPath,env:profile} = await fixture(t, query => {
    // The upstream worker is already independently accepted when wave two
    // first asks the model. A different local writer edits that checkout.
    if (!changed && textContent(query).includes('READ_SECOND')) {
      writeFileSync(join(cwd,'README.md'),'PRIVATE_CHANGED_UPSTREAM');
      changed = true;
    }
    return query.messages.some(m => m.role === 'tool') ? 'Done' :
      {name:'read',args:{path:'README.md'}};
  });
  const other = join(cwd,'..','second-project');
  await initProject();
  await initProject(other);
  await cli('link','gallery');
  await linkOther();
  const list = async () => JSON.parse(await cli('portfolio','--json')).tickets;
  const queue = async (alias,label,...after) => {
    const task = 'Read README.md ' + label;
    await cli('dispatch',alias,task,'--accept','file:README.md exists',...after.flatMap(id => ['--after',id]));
    return (await list()).find(ticket => ticket.objective === task).id;
  };
  const a = await queue('gallery','READ_FIRST');
  const b = await queue('billing','READ_SECOND',a);
  const c = await queue('billing','READ_COMBINED',a,b);
  assert.equal((await list()).find(ticket => ticket.id === c).takeHint,null);
  const command = ['run','--json',c,other,b,other,a,cwd];
  const result = await cli(...command).then(stdout => ({code:0,stdout}), error => error);
  assert.equal(changed,true);
  const {jobs} = JSON.parse(result.stdout);
  assert.deepEqual(jobs.map(j => j.wave),[3,2,1]);
  assert.deepEqual(jobs.map(j => j.result),['check_upstream','verified','verified']);
  assert.deepEqual(jobs.map(j => j.sourceProjects),[['gallery'],['gallery'],[]]);
  assert.equal(result.code,1);
  const waiting = (await list()).find(ticket => ticket.id === c);
  assert.equal(waiting.state,'queued');
  assert.match(waiting.takeHint,/gallery.*--source-dir/);
  assert.ok(!waiting.takeHint.includes(cwd));
  for (const query of requests) {
    assert.doesNotMatch(textContent(query),/READ_COMBINED|PRIVATE_CHANGED_UPSTREAM/);
  }
  // Retrying only the pending step must not bypass checks on the earlier
  // projects. Missing, wrong and stale sources cannot trigger a model call.
  const count = requests.length;
  await assert.rejects(cli('run','--preview',c,other),/--source-dir/);
  const take = (...args) => {
    const child = promisify(execFile)(binaryPath,['--offline','work','take',c,...args],
      {cwd:other,env:profile,timeout:30000});
    child.child.stdin.end();
    return child;
  };
  await assert.rejects(take(),{code:3});
  await assert.rejects(take('--source-dir',other),{code:3});
  await assert.rejects(take('--source-dir',cwd),{code:3});
  const competing = await queue('gallery','READ_AGAIN');
  await assert.rejects(cli('run','--preview',c,other,competing,cwd),/same wave/);
  assert.equal(requests.length,count);
  await writeFile(join(cwd,'README.md'),'PRIVATE_REPO_CONTENT');
  const report = await cli('run','--json','--source-dir',cwd,c,other);
  const [resumed] = JSON.parse(report).jobs;
  assert.equal(resumed.result,'verified');
  assert.doesNotMatch(report,/kiana-web-|PRIVATE_CHANGED_UPSTREAM/);
  assert.equal((await list()).find(ticket => ticket.id === competing).state,'queued');
});

test('separate invocations cannot claim an upstream writer and a dependent at the same time', {
  timeout:90000,
}, async t => {
  let hold;
  const {cli,cwd,initProject,linkOther,requests} = await fixture(t, async query => {
    if (hold && textContent(query).includes(hold.label)) {
      hold.notify();
      await hold.resume;
    }
    return query.messages.some(m => m.role === 'tool') ? 'Done' :
      {name:'read',args:{path:'README.md'}};
  });
  const other = join(cwd,'..','second-project');
  await initProject();
  await initProject(other);
  await cli('link','gallery');
  await linkOther();
  const tickets = async () => JSON.parse(await cli('portfolio','--json')).tickets;
  await cli('dispatch','gallery','Read README.md source','--accept','file:README.md exists');
  const source = (await tickets())[0].id;
  await cli('take',source);
  for (const writerFirst of [false,true]) {
    const name = 'Read README.md in ' + (writerFirst ? 'WRITER_RUN' : 'FOLLOWER_RUN');
    await cli('dispatch','gallery',name,'--accept','file:README.md exists');
    await cli('dispatch','billing',name,'--accept','file:README.md exists','--after',source);
    const pair = (await tickets()).filter(t => t.state === 'queued');
    const writer = pair.find(t => t.project === 'gallery').id;
    const follower = pair.find(t => t.project === 'billing').id;
    const startWriter = () => cli('take',writer);
    const startFollower = () => cli('run','--source-dir',cwd,follower,other);
    let notify, release;
    const entered = new Promise(resolve => {notify=resolve;});
    const resume = new Promise(resolve => {release=resolve;});
    hold = {label:name,notify,resume};
    const active = writerFirst ? startWriter() : startFollower();
    try {
      await Promise.race([entered,active.then(() => assert.fail('did not observe running worker'))]);
      const count = requests.length;
      hold = null;
      if (writerFirst) {
        await assert.rejects(cli('report','gallery','--json'),{code:2});
        await assert.rejects(startFollower(),error => error.code === 1 && /check_upstream/.test(error.stdout));
      } else {
        await assert.rejects(startWriter(),{code:3});
      }
      assert.equal(requests.length,count);
      const status = await tickets();
      assert.equal(status.find(t => t.id === (writerFirst ? follower : writer)).state,'queued');
    } finally {
      release();
      await active;
    }
    await (writerFirst ? startFollower() : startWriter());
    assert.ok((await tickets()).every(ticket => ticket.state === 'accepted'));
  }
});

test('desk to Project PM to a real Worker write, checks, report and invalidated follow-up', {timeout:90000}, async t => {
  const path = 'intake.json';
  const marker = 'TEST_WORKER_VALUE';
  const criteria = ['file_written:' + path, 'file:' + path + ' json-valid',
    'file:' + path + ' json-exact:' + JSON.stringify({id:marker})];
  const assigned = {project:'gallery',objective:'持续维护相册导入流程，第一阶段写入 intake.json 并核对格式',
    acceptance_criteria:criteria,deliverable:'清单文件',out_of_scope:[]};
  const plans = [];
  const workers = [];
  const {cli, initProject, cwd, env, requests} = await fixture(t, query => {
    const names = query.tools?.map(tool => tool.function.name) ?? [];
    const done = query.messages.some(m => m.role === 'tool');
    if (names.includes('dispatch_project')) {
      if (textContent(query).includes('CHECK_RECEIPT')) return '收到项目的阶段回执。';
      return done ? '已派给 gallery。' : {name:'dispatch_project',args:assigned};
    }
    if (names.includes('write')) {
      workers.push(query);
      return done ? '已写入相册清单。' : {name:'write',args:{path,content:JSON.stringify({id:marker})}};
    }
    plans.push(query);
    return JSON.stringify({action:'dispatch',steps:['检查项目约束','写入清单并核对结果']});
  });
  await initProject();
  await cli('link','gallery');
  await cli('charter','gallery','--revision','0','--goal','长期保存家庭照片','--constraint','保留原始素材',
    '--constraint','禁止公开分享','--protect','README.md');
  const tickets = async () => JSON.parse(await cli('portfolio','--json')).tickets;
  await cli('desk','-p','委托 gallery 持续维护相册导入流程，第一阶段写入 intake.json 并检查写入和格式。');
  assert.equal(workers.length,0);
  assert.equal(plans.length,0);
  await assert.rejects(readFile(join(cwd,path)), {code:'ENOENT'});
  const [queued] = await tickets();
  assert.equal(queued.state,'queued');
  assert.deepEqual(queued.acceptanceCriteria,criteria);
  assert.match(await cli('take',queued.id),/Handoff .*accepted/);
  assert.equal(plans.length,1);
  assert.equal(plans[0].tools?.length ?? 0,0);
  assert.match(textContent(plans[0]),/保留原始素材/);
  assert.match(textContent(plans[0]),/禁止公开分享/);
  assert.ok(workers.length >= 2);
  for (const request of workers) {
    const names = request.tools.map(tool => tool.function.name);
    assert.ok(names.includes('read') && names.includes('write'));
    assert.ok(!names.some(name => [
      'update_plan','AskUserQuestion','EnterPlanMode','ExitPlanMode','dispatch_project','task',
      'wait','send_message_to_user',
    ].includes(name)));
  }
  assert.match(textContent(workers[0]),/写入清单并核对结果/);
  assert.match(textContent(workers[0]),/禁止公开分享/);
  assert.match(textContent(workers[0]),/The host checks the files after you finish/);
  assert.match(textContent(workers[0]),/Leave the acceptance decision to the host/);
  assert.doesNotMatch(textContent(workers[0]),/For each authorized tests_passed/);
  assert.deepEqual(JSON.parse(await readFile(join(cwd,path),'utf8')),{id:marker});
  await assert.rejects(readFile(join(env.KIANA_CODING_AGENT_DIR,'http-daemon','personal-workspace',path)),{code:'ENOENT'});
  const home = join(env.KIANA_CODING_AGENT_DIR,'http-daemon');
  const histories = (await readdir(home,{recursive:true})).filter(file => file.endsWith('handoff-writes.v1.json'));
  if (process.platform === 'win32') {
    assert.deepEqual(histories,[]);
  } else {
    assert.equal(histories.length,1);
    const local = join(home,histories[0]);
    assert.equal((await stat(local)).mode & 0o077,0);
    const raw = await readFile(local,'utf8');
    assert.doesNotMatch(raw,/TEST_WORKER_VALUE|intake\.json/);
    const history = JSON.parse(raw);
    assert.equal(history.version,1);
    assert.equal(history.proofs.length,1);
    assert.equal(history.proofs[0].created,true);
    assert.ok(!JSON.stringify(await tickets()).includes(history.proofs[0].receipt.signature_hex));
    assert.ok(!JSON.stringify(requests).includes(history.proofs[0].receipt.signature_hex));
  }
  const [finished] = await tickets();
  assert.equal(finished.state,'accepted');
  const {progress} = finished.receipt;
  assert.equal(finished.delivery,'该次版本已通过验收');
  assert.equal(progress.checks,'passed');
  assert.deepEqual(progress.checkResults,[
    {family:'file_written',status:'passed'},
    {family:'file_json_valid',status:'passed'},
    {family:'file_json_exact',status:'passed'},
  ]);
  assert.equal(progress.milestones,2);
  assert.ok(progress.toolCalls >= 1);
  assert.ok(progress.planningRevision);
  assert.notEqual(progress.planningRevision,progress.workspaceRevision);
  const beforeCheck = requests.length;
  const checked = JSON.parse(await cli('check', finished.receipt.workUid, '--json'));
  assert.equal(checked.ok, true);
  assert.equal(checked.acceptance.length,criteria.length + 1);
  assert.deepEqual(checked.acceptance.slice(0,criteria.length).map(c => [c.criterion, c.status]), criteria.map(c => [c,'holds']));
  const protectedFile = checked.acceptance.at(-1);
  assert.match(protectedFile.criterion,/^must-not-1 · 意图 v\d+ · protect-file:README\.md$/);
  assert.equal(protectedFile.status,'holds');
  assert.equal(progress.prohibitions[0].outcome,'unchanged');
  assert.equal(finished.coverage.find(row=>row.clause)?.status,'verified');
  assert.equal(requests.length,beforeCheck);
  await cli('desk','-p','gallery 的第一阶段进度 CHECK_RECEIPT');
  const report = textContent(requests.at(-1));
  assert.match(report,/accepted/);
  assert.match(report,/passed/);
  assert.match(report,/file_json_valid/);
  assert.match(report,/file_json_exact/);
  assert.ok(!report.includes(marker));
  assert.ok(!report.includes(cwd));
  await cli('dispatch','gallery','再次检查清单','--accept','file:intake.json json-valid','--after',queued.id);
  const next = (await tickets()).find(ticket => ticket.state === 'queued');
  const count = requests.length;
  await writeFile(join(cwd,path),'{}');
  await assert.rejects(cli('take',next.id),/project changed|checkout|prerequisite/i);
  assert.equal(requests.length,count);
  assert.equal((await tickets()).find(ticket => ticket.id === next.id).state,'queued');
});

test('valid JSON with the wrong value fails delivery and the PM gets no file body', {
  timeout:90000,
}, async t => {
  const {cli,initProject,requests,cwd} = await fixture(t, query => {
    const tools = query.tools?.map(tool => tool.function.name) ?? [];
    if (textContent(query).includes('只读：gallery')) return '待核对。';
    if (!tools.includes('write')) return JSON.stringify({action:'dispatch',steps:['按约定写入并核对']});
    return query.messages.some(m => m.role === 'tool') ? '格式和内容全部正确。' :
      {name:'write',args:{path:'manifest.json',content:'{"ready":false,"id":"ACTUAL_PRIVATE"}'}};
  });
  await initProject();
  await cli('link','gallery');
  const exact = 'file:manifest.json json-exact:{"ready":true,"id":"EXPECTED_PRIVATE"}';
  await cli('dispatch','gallery','写入 manifest.json，用约定内容验收。',
    '--accept','file:manifest.json json-valid','--accept',exact);
  const current = async () => JSON.parse(await cli('portfolio','--json')).tickets[0];
  const {id} = await current();
  await assert.rejects(cli('take',id));
  assert.deepEqual(JSON.parse(await readFile(join(cwd,'manifest.json'),'utf8')),{ready:false,id:'ACTUAL_PRIVATE'});
  const ticket = await current();
  assert.equal(ticket.state,'needs_review');
  assert.equal(ticket.receipt.lifecycle,'rejected');
  assert.deepEqual(ticket.receipt.progress.checkResults,[
    {family:'file_json_valid',status:'passed'},
    {family:'file_json_exact',status:'failed'},
  ]);
  const beforeCheck = requests.length;
  await assert.rejects(cli('check', ticket.receipt.workUid, '--ci'), error => {
    const checked = JSON.parse(error.stdout);
    assert.equal(checked.ok, false);
    assert.deepEqual(checked.acceptance.map(c => c.status),['holds','failed']);
    return error.code === 1;
  });
  assert.equal(requests.length,beforeCheck);
  assert.match(await cli('-p','/work portfolio'),/第 2 项 · JSON 内容精确匹配 · 未通过/);
  await cli('reconcile',id);
  assert.equal((await current()).state,'needs_review');
  await cli('-p','只读：gallery 的交付检查通过了吗？');
  const report = textContent(requests.at(-1));
  assert.match(report,/file_json_exact/);
  assert.match(report,/未通过验收/);
  assert.doesNotMatch(report,/ACTUAL_PRIVATE|EXPECTED_PRIVATE|格式和内容全部正确/);
});

async function pytestCommand(cwd,env,file) {
  for (const executable of ['pytest-3','pytest']) {
    try {
      await promisify(execFile)(executable,['--version'],{cwd,env,timeout:15000});
      return executable + ' -p no:cacheprovider -q ' + file;
    } catch (err) {
      if (err.code !== 'ENOENT') throw err;
    }
  }
}

async function albumProject(t,answerFile) {
  const number = '073931';
  let command, text = 'Submitted', correct = false;
  const setup = await fixture(t,query=>{
    if (!query.tools?.some(tool=>tool.function.name==='read')) {
      return JSON.stringify({action:'dispatch',steps:['核对说明中的编号']});
    }
    const calls = query.messages.filter(message=>message.role==='tool');
    if (!calls.length) return {name:'read',args:{path:'README.md'}};
    if (!answerFile) return text;
    if (calls.length === 1) {
      const id = /Album number: ([0-9]+)/.exec(calls[0].content)?.[1];
      return {name:'write',args:{path:'answer.json',content:JSON.stringify({id:correct?id:id?.slice(1)})}};
    }
    if (calls.length === 2) return {name:'bash',args:{command}};
    return text;
  });
  const {initProject,cli,cwd,env} = setup;
  await initProject();
  const git = async args=>(await promisify(execFile)('git',args,{cwd,env,timeout:15000})).stdout;
  const verifier = 'album_answer.py';
  await writeFile(join(cwd,verifier),await readFile(new URL('../docs/wiki/examples/album_answer.py',import.meta.url)));
  await writeFile(join(cwd,'README.md'),'Album number: ' + number + '\n');
  await writeFile(join(cwd,'.gitignore'),'__pycache__/\n');
  await git(['add',verifier,'README.md','.gitignore']);
  await git(['-c','user.email=test@example.org','-c','user.name=Test','commit','-qm','Freeze album source']);
  if (answerFile) command = await pytestCommand(cwd,env,verifier);
  await cli('link','gallery');
  const tickets = async ()=>JSON.parse(await cli('portfolio','--json')).tickets;
  return {...setup,number,git,command,tickets,respond(value,valid=false){text=value;correct=valid;}};
}

test('a read-only answer can be compared with the project source even when the reply omits the value',
  {timeout:120000},async t=>{
  const {cli,cwd,env,number,requests,tickets,respond,git} = await albumProject(t,false);
  for (const value of ['Submitted',number]) {
    respond(value);
    await cli('dispatch','gallery','读取 README.md，只答相册编号。不要修改文件。',
      '--accept','file:README.md exists');
    const {id} = (await tickets()).find(row=>row.state==='queued');
    await cli('take',id,'--permission-mode','read-only');
    const count = requests.length;
    const result = await cli('result',id);
    assert.equal(JSON.parse(result).text,value);
    const verify = (key,reply) => {
      const check = promisify(execFile)('python3',['-I','-B','album_answer.py',key],{cwd,env,timeout:15000});
      check.child.stdin.end(reply);
      return check;
    };
    if (value === number) assert.match((await verify(id,result)).stdout,/答复与项目说明一致/);
    else await assert.rejects(verify(id,result),err=>err.code===1 && err.stdout.includes(number));
    await assert.rejects(verify(id+'x',result),err=>err.code===2 && !err.stdout.includes(number));
    await assert.rejects(verify(id,JSON.stringify({...JSON.parse(result),truncated:true})),{code:2});
    await assert.rejects(verify(id,JSON.stringify({...JSON.parse(result),accepted:false})),{code:2});
    assert.equal((await tickets()).find(row=>row.id===id).state,'accepted');
    assert.equal(await git(['status','--porcelain','-uall']),'');
    assert.equal(requests.length,count);
  }
});

test('a project-owned check rejects a plausible but wrong answer without disclosing the source to the PM',
  {timeout:150000},async t=>{
  for (const valid of [false,true]) {
    const {cli,cwd,number,command,requests,tickets,respond,git} = await albumProject(t,true);
    if (!command) return t.skip('Requires pytest-3 or pytest on PATH');
    respond('Submitted',valid);
    await cli('dispatch','gallery','读取 README.md 的相册编号，保留前导零。交付只含 id 字符串的 answer.json 并运行测试。',
      '--accept','file_written:answer.json','--accept','file:answer.json json-valid','--accept','tests_passed:'+command);
    const {id} = (await tickets())[0];
    const run = cli('take',id,'--permission-mode','default','--allow','Write(./answer.json)',
      '--allow','Bash('+command+')');
    if (valid) await run;
    else await assert.rejects(run);
    const [row] = await tickets();
    assert.equal(row.state,valid?'accepted':'needs_review');
    assert.deepEqual(row.receipt.progress.checkResults.map(c=>c.status),['passed','passed',valid?'passed':'failed']);
    assert.equal(await git(['status','--porcelain','-uall']),'?? answer.json\n');
    const exported = JSON.parse(await readFile(join(cwd,'answer.json'),'utf8'));
    assert.deepEqual(exported,{id:valid?number:number.slice(1)});
    assert.ok(!JSON.stringify(row).includes(number.slice(1)));
    const count = requests.length;
    const reply = JSON.parse(await cli('result',id));
    assert.equal(reply.text,'Submitted');
    assert.equal(reply.runId,row.receipt.runId);
    if (valid) assert.equal(reply.accepted,undefined);
    else {
      assert.equal(reply.accepted,false);
      assert.equal(reply.state,'needs_review');
      assert.match(reply.notice,/尚未通过验收/);
      assert.equal((await tickets())[0].state,'needs_review');
    }
    await cli('dispatch','gallery','复核相册交付','--accept','file:answer.json exists','--after',id);
    const next = (await tickets()).find(ticket=>ticket.state==='queued');
    assert.deepEqual(next.waitingFor,valid?[]:[id]);
    if (!valid) {
      await assert.rejects(cli('take',next.id));
      assert.equal((await tickets()).find(ticket=>ticket.id===next.id).state,'queued');
    }
    assert.equal(requests.length,count);
    await cli('-p','只读：gallery 的三项检查都通过了吗？');
    assert.ok(requests.length > count);
    assert.ok(!JSON.stringify(requests.slice(count)).includes(number.slice(1)));
  }
});

test('a mixed contract still requires the actual authorized test and a passing result', {
  timeout:120000,
}, async t => {
  let command;
  const workers = [];
  const {cli,initProject,cwd,env} = await fixture(t,query=>{
    if (!query.tools?.some(tool=>tool.function.name==='bash')) {
      return JSON.stringify({action:'dispatch',steps:['核对说明并执行约定的测试']});
    }
    workers.push(query);
    if (query.messages.some(m=>m.role==='tool')) return '已通过全部检查。';
    return {name:'bash',args:{command}};
  });
  await initProject();
  command = await pytestCommand(cwd,env,'test_readme.py');
  if (!command) return t.skip('Requires pytest-3 or pytest on PATH');
  // Python bytecode is not a deliverable. Freeze the repository's cache
  // policy before the run so the test itself does not change the revision.
  await writeFile(join(cwd,'.gitignore'),'__pycache__/\n');
  await writeFile(join(cwd,'test_readme.py'),[
    'from pathlib import Path',
    'def test_contents():',
    '    assert Path("README.md").read_text() == "PRIVATE_REPO_CONTENT"',
  ].join('\n') + '\n');
  const git = args=>promisify(execFile)('git',args,{cwd,env,timeout:15000});
  await git(['add','test_readme.py','.gitignore']);
  await git(['-c','user.email=test@example.org','-c','user.name=Test','commit','-qm','Freeze test']);
  await cli('link','gallery');
  const tickets = async () => JSON.parse(await cli('portfolio','--json')).tickets;
  for (const scenario of ['no-grant','pass','fail']) {
    const good = scenario === 'pass';
    if (scenario === 'fail') await writeFile(join(cwd,'README.md'),'CHANGED');
    await cli('dispatch','gallery','核对说明并运行指定测试。','--accept','file:README.md exists',
      '--accept','tests_passed:' + command);
    const {id} = (await tickets()).find(row=>row.state==='queued');
    const before = workers.length;
    const grant = scenario === 'no-grant' ? [] : ['--allow','Bash(' + command + ')'];
    const attempt = cli('take',id,'--permission-mode','default',...grant);
    if (good) await attempt;
    else await assert.rejects(attempt);
    const row = (await tickets()).find(ticket=>ticket.id===id);
    assert.match(textContent(workers[before]),/For each authorized tests_passed/);
    assert.equal(row.state,good?'accepted':'needs_review');
    if (scenario === 'no-grant') {
      assert.equal(workers.length,before+1);
      assert.equal(row.receipt.progress.stopReason,'permission_denied');
      assert.equal(row.receipt.progress.toolCalls,0);
      assert.equal(row.receipt.progress.checkResults[1].status,'unverified');
      continue;
    }
    assert.equal(workers.length,before+2);
    assert.match(textContent(workers.at(-1)),good?/1 passed/:/1 failed/);
    assert.equal(row.receipt.progress.toolCalls,1);
    assert.deepEqual(row.receipt.progress.checkResults,[
      {family:'file_exists',status:'passed'},
      {family:'tests_passed',status:good?'passed':'failed'},
    ]);
  }
});

test('a failed Run reports ordered checks without copying private test details to PM chat', {
  timeout:90000,
}, async t => {
  const {cli,initProject,requests,cwd} = await fixture(t, query => {
    const tools = query.tools?.map(t => t.function.name) ?? [];
    if (tools.includes('dispatch_project')) return '仍需复核。';
    if (!tools.includes('read')) return JSON.stringify({action:'dispatch',steps:['检查已有文件和格式']});
    return query.messages.some(m => m.role === 'tool') ? '检查完成，一切都通过。'
      : {name:'read',args:{path:'README.md'}};
  });
  await initProject();
  await cli('link','gallery');
  await cli('dispatch','gallery','检查文件并报告。',
    '--accept','file:README.md exists','--accept','file:README.md json-valid',
    '--accept','tests_passed:PRIVATE_TEST_COMMAND');
  const current = async () => JSON.parse(await cli('portfolio','--json')).tickets[0];
  const {id} = await current();
  await assert.rejects(cli('take',id));
  const worker = requests.find(q=>q.tools?.some(tool=>tool.function.name==='read'));
  assert.match(textContent(worker),/For each authorized tests_passed/);
  assert.match(textContent(worker),/For verification use only the agreed test commands/);
  assert.doesNotMatch(textContent(worker),/The host checks the files after you finish/);
  const ticket = await current();
  assert.equal(ticket.state,'needs_review');
  const {progress} = ticket.receipt;
  assert.equal(progress.checks,'failed');
  assert.deepEqual(progress.checkResults,[
    {family:'file_exists',status:'passed'},
    {family:'file_json_valid',status:'failed'},
    {family:'tests_passed',status:'unverified'},
  ]);
  assert.match(await cli('portfolio'),/第 2 项 · 未通过 +file:README.md json-valid/);
  assert.match(await cli('-p','/work portfolio'),/第 3 项 · 测试命令 · 尚未验证/);
  await cli('reconcile',id);
  assert.deepEqual((await current()).receipt.progress.checkResults,progress.checkResults);
  await cli('-p','gallery 的检查结果如何？');
  const report = textContent(requests.at(-1));
  assert.match(report,/checkResults/);
  assert.match(report,/file_json_valid/);
  assert.doesNotMatch(report,/PRIVATE_REPO_CONTENT|PRIVATE_TEST_COMMAND|invalid JSON|一切都通过/);
  assert.ok(!report.includes(cwd));
});

test('the PM can explain why a budget-capped worker is rejected even when the file check passes', {
  timeout:90000,
}, async t => {
  const {cli,open,initProject,requests} = await fixture(t, query => {
    if (query.tools?.some(tool => tool.function.name === 'read')) {
      return {name:'read',args:{path:'README.md'}};
    }
    return '仍需核对。';
  });
  await initProject();
  await cli('link','gallery');
  await cli('dispatch','gallery','读取说明文件。','--accept','file:README.md exists');
  const ticket = async () => JSON.parse(await cli('portfolio','--json')).tickets[0];
  const {id} = await ticket();
  await assert.rejects(cli('take',id,'--max-turns','1'));
  const failed = await ticket();
  assert.equal(failed.receipt.progress.checks,'passed');
  assert.equal(failed.receipt.progress.stopReason,'turn_capped');
  assert.equal(failed.receipt.lifecycle,'rejected');
  assert.equal(failed.state,'needs_review');
  assert.match(failed.delivery,/未通过验收.*轮数上限/);
  const beforeReview = requests.length;
  const [selected] = JSON.parse(await cli('portfolio',id,'--json')).tickets;
  assert.equal(selected.id,id);
  const {workId,workUid,runId} = selected.receipt;
  const shown = JSON.parse(await cli('show',String(workId),'--json'));
  assert.equal(shown.workUid,workUid);
  assert.deepEqual(shown.runs.map(run => run.runId),[runId]);
  await assert.rejects(cli('check',workUid,'--json'), error => {
    const report = JSON.parse(error.stdout);
    assert.equal(report.ok,false);
    assert.ok(report.failures.some(f => f.code === 'run_not_succeeded'));
    return error.code === 1;
  });
  assert.match(await cli('reconcile',id),/needs_review/);
  assert.equal((await ticket()).receipt.lifecycle,'rejected');
  assert.equal(requests.length,beforeReview);
  assert.match(await cli('portfolio'),/未通过验收.*轮数上限/);
  assert.match(await cli('-p','/work portfolio'),/未通过验收.*轮数上限/);
  await cli('-p','gallery 进展如何？');
  const wire = textContent(requests.at(-1));
  assert.match(wire,/未通过验收.*轮数上限/);
  assert.doesNotMatch(wire,/PRIVATE_REPO_CONTENT|session budget exhausted/);
  const web = await open();
  assert.equal((await web.read()).portfolio.tickets[0].delivery,failed.delivery);
});

test('a confirmed prohibition stays open when all listed checks passed but need human review', async t => {
  const {cli,initProject} = await fixture(t);
  await initProject();
  await cli('link','gallery');
  await cli('charter','gallery','--revision','0','--goal','长期保存家庭照片','--must-not','禁止公开分享');
  await cli('dispatch','gallery','README.md 必须存在','--accept','file:README.md exists');
  const ticket = async () => JSON.parse(await cli('portfolio','--json')).tickets[0];
  const initial = await ticket();
  await assert.rejects(cli('take',initial.id));
  const after = await ticket();
  assert.equal(after.state,'needs_review');
  assert.equal(after.receipt.lifecycle,'submitted');
  assert.equal(after.receipt.progress.checks,'passed');
  assert.equal(after.receipt.progress.prohibitions.length,1);
  const [finding] = after.receipt.progress.prohibitions;
  assert.equal(finding.clauseId,'must-not-1');
  assert.equal(finding.outcome,'manual');
  const clause = after.coverage.find(row=>row.clause===`must-not-1 · 意图 v${finding.intent}`);
  assert.equal(clause.requirement,'禁止事项 · 禁止公开分享');
  assert.equal(clause.status,'manual');
  assert.equal(clause.label,'请你核对');
  assert.match(clause.reason,/独立复核/);
});
