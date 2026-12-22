// Replays the historical Work timeline channel against the TypeScript fixture.
// The current account service is exercised by cloud/test/pm_*.test.mjs.
import assert from 'node:assert/strict';
import { execFile, spawn } from 'node:child_process';
import { once } from 'node:events';
import { setTimeout as delay } from 'node:timers/promises';
import { createHmac, randomBytes, randomUUID } from 'node:crypto';
import { existsSync } from 'node:fs';
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';
import { promisify } from 'node:util';
import { fixture, textContent } from './personal_desk_fixture.mjs';

const root = resolve(import.meta.dirname, '..');
const cloud = resolve(process.env.KIANA_CLOUD_DIR ?? join(root, 'cloud'));
const legacyModules = ['worker/src/self_host/server.ts', 'web/src/api.ts'];
const missing = legacyModules.filter(file => !existsSync(join(cloud, file)));
if (missing.length) {
  throw new Error(
    `Historical Work timeline fixture missing in ${cloud}: ${missing.join(', ')}. ` +
    'Set KIANA_CLOUD_DIR to the legacy TypeScript checkout to replay this suite. ' +
    'For the current Rust account service, use the PM tests under cloud/test/.',
  );
}
const binary = resolve(process.env.KIANA_TEST_BIN ?? join(root, 'target/debug/kiana'));
const call = promisify(execFile);
const load = file => import(pathToFileURL(join(cloud, file)).href);

function issueTestToken(secret, account) {
  const encode = value => Buffer.from(JSON.stringify(value)).toString('base64url');
  const token = [encode({ alg: 'HS256', typ: 'JWT' }), encode({
    aud: 'kiana-worker', sub: account, role: 'controller', exp: Math.floor(Date.now() / 1000) + 300,
    jti: randomUUID(),
  })].join('.');
  return [token, createHmac('sha256', secret).update(token).digest('base64url')].join('.');
}

async function device(directory, name, token, channel) {
  const home = join(directory, name);
  const agent = join(home, 'agent');
  const cwd = join(home, 'project');
  await mkdir(agent, { recursive: true, mode: 0o700 });
  await mkdir(cwd);
  const env = {
    PATH: process.env.PATH, HOME: home, USERPROFILE: home, TERM: 'xterm-256color', FORCE_COLOR: '0',
    KIANA_CODING_AGENT_DIR: agent, KIANA_CONTINUITY_DIR: join(home, 'continuity'),
    KIANA_PACKAGE_DIR: join(root, 'crates/kiana-coding-agent/tests/fixtures/package_root'),
    KIANA_OFFLINE: '1', KIANA_TELEMETRY: '0',
  };
  const cli = async (...args) => {
    const pending = call(binary, ['--offline', 'work', ...args], { cwd, env, timeout: 25_000 });
    // Noninteractive Kiana also consumes piped prompt data until EOF.
    pending.child.stdin.end();
    return (await pending).stdout;
  };
  const desk = input => cli('desk', '-p', '/work ' + input);
  await desk('profile');
  const { profileId } = JSON.parse(await cli('home', '--json'));
  assert.ok(profileId);
  const connect = endpoint => writeFile(join(agent, 'pm-sync.json'), JSON.stringify({
    enabled: true, endpoint, token, device_id: name, label: name,
    desk: { profile_id: profileId, channel },
  }), { mode: 0o600 });
  return { cli, desk, agent, env, cwd, connect, profileId };
}

async function openOutbox(device) {
  const child = spawn(binary,['--offline','work','desk','--web'],{
    cwd:device.cwd,env:device.env,stdio:['ignore','ignore','pipe'],
  });
  const exit = once(child,'exit');
  let log = '';
  child.stderr.setEncoding('utf8');
  child.stderr.on('data',piece => {log += piece;});
  try {
    for (let n=0;n<240;n++) {
      const address = log.match(/http:\/\/127\.0\.0\.1:\d+\/#[a-f0-9]{64}/)?.[0];
      if (address) {
        const url = new URL(address);
        const headers = {authorization:'Bearer ' + url.hash.slice(1)};
        const desk = await (await fetch(url.origin+'/api/desk',{headers})).json();
        assert.equal(desk.channel,true);
        assert.equal(desk.portfolio.tickets.length,0);
        assert.equal((await fetch(url.origin+'/api/outbox')).status,401);
        const res = await fetch(url.origin+'/api/outbox',{headers});
        assert.equal(res.status,200);
        return (await res.json()).text;
      }
      if (child.exitCode != null) break;
      await delay(50);
    }
    assert.fail('sender desk did not open');
  } finally {
    child.kill('SIGINT');
    const timer = setTimeout(() => child.kill('SIGKILL'),10000);
    await exit;
    clearTimeout(timer);
  }
}

async function testProvider(t, receiver, rendezvous) {
  // The model is a fixture. The CLI, read tool, work ledger and independent
  // verifier run normally in the receiving project.
  let requests = 0;
  const model = createServer(async (req, res) => {
    const body = [];
    for await (const chunk of req) body.push(chunk);
    const input = JSON.parse(Buffer.concat(body));
    const answered = input.messages.some(m => m.role === 'tool');
    const delta = answered ? { role: 'assistant', content: 'PRIVATE_WORKER_PROSE' } : {
      tool_calls: [{ index: 0, id: 'read_1', type: 'function',
        function: { name: 'read', arguments: JSON.stringify({ path: 'fixture.txt' }) } }],
    };
    const payload = { id: 'chatcmpl-local', model: 'pm-test', created: 0,
      object: 'chat.completion.chunk', choices: [{ index: 0, delta, finish_reason: answered ? 'stop' : 'tool_calls' }],
      usage: { prompt_tokens: 10, completion_tokens: 1, total_tokens: 11 } };
    requests++;
    if (requests === 1) await rendezvous();
    res.writeHead(200, { 'content-type': 'text/event-stream' });
    res.end('data: ' + JSON.stringify(payload) + '\n\ndata: [DONE]\n\n');
  });
  await new Promise((ok, fail) => model.once('error', fail).listen(0, '127.0.0.1', ok));
  t.after(() => new Promise(ok => model.close(ok)));
  const provider = {
    api: 'openai-completions', baseUrl: 'http://127.0.0.1:' + model.address().port + '/v1',
    apiKey: 'local-example', models: [{ id: 'pm-test', name: 'PM', contextWindow: 64000, maxTokens: 2048, input: ['text'] }],
  };
  await writeFile(join(receiver.agent, 'models.json'), JSON.stringify({ providers: { fixture: provider } }));
  await writeFile(join(receiver.agent, 'settings.json'), JSON.stringify({ defaultProvider: 'fixture', defaultModel: 'pm-test' }));
  await writeFile(join(receiver.cwd, 'fixture.txt'), 'PRIVATE_PROJECT_SOURCE');
  for (const args of [['init', '-q'], ['add', 'fixture.txt'],
    ['-c', 'user.email=test@example.org', '-c', 'user.name=Test', 'commit', '-qm', 'initial']]) {
    await call('git', args, { cwd: receiver.cwd, env: receiver.env });
  }
  return () => requests;
}

test('one desk tracks two concurrent receiving projects through a SQLite account and PWA client', {timeout: 120_000}, async t => {
  const { createSelfHost } = await load('worker/src/self_host/server.ts');
  const { createApi } = await load('web/src/api.ts');
  const dir = await mkdtemp(join(tmpdir(), 'kiana-desk-test-'));
  const key = randomBytes(32).toString('hex');
  const token = (account = 'operator') => issueTestToken(key, account);
  const channel = randomUUID();
  let host;
  t.after(async () => {
    try { await host?.close(); } finally { await rm(dir, {recursive: true, force: true}); }
  });
  const sender = await device(dir, 'laptop', token(), channel);
  const receiver = await device(dir, 'studio', token(), channel);
  const second = await device(dir, 'build', token(), channel);
  assert.equal(new Set([sender.profileId,receiver.profileId,second.profileId]).size,3);
  let waiting = 0;
  let both;
  let overlapping = false;
  const gate = new Promise(resolve => { both = resolve; });
  const meet = async () => {
    waiting++;
    if (waiting === 2) { overlapping = true; both(); }
    await Promise.race([gate,delay(8000,undefined,{ref:false})]);
    waiting--;
  };
  const count = await testProvider(t, receiver, meet);
  const secondCount = await testProvider(t, second, meet);
  async function start() {
    const noNetwork = async () => { throw new Error('External calls are disabled in this test'); };
    host = createSelfHost({
      sqlitePath: join(dir, 'test.sqlite'), host: '127.0.0.1', port: 0, imLongConnections: [],
      env: { KIANA_AUTH_SECRET: key, UPSTREAM_FETCH: noNetwork, IM_FETCH: noNetwork },
    });
    const addr = await host.listen();
    const origin = 'http://127.0.0.1:' + addr.port;
    await Promise.all([sender.connect(origin), receiver.connect(origin),second.connect(origin)]);
    return origin;
  }
  let origin = await start();
  const browser = account => createApi({
    getAccess: () => ({ mode: 'persistent', token: token(account) }),
    fetcher: (route, options) => {
      assert.ok(route.startsWith('/api/v1/timeline/'));
      return fetch(origin + route, options);
    },
  }).pm;
  await sender.desk('personal set 旅程 PRIVATE_PERSONAL_FACT');
  await sender.desk('share published-note');
  const first = await browser().snapshot();
  assert.equal(first.home.length, 1);
  assert.equal(first.home[0].data.text, 'published-note');
  await browser().dispatch({ type: 'home_message', text: 'PWA-follow-up',
    device_capsule: { ...first.home[0].device_capsule, device_id: 'mobile', label: 'Phone' } });
  assert.match(await receiver.desk('timeline'), /PWA-follow-up/);
  await sender.desk('profile report brief');
  await sender.desk('profile inbox 5');
  const published = await sender.desk('profile share');
  const choices = published.match(/[0-9a-f-]{36}/)?.[0];
  assert.ok(choices, published);
  const preview = await receiver.desk('profile shared');
  assert.ok(preview.includes('brief') && preview.includes('profile apply ' + choices + ' 0'), preview);
  const home = async () => JSON.parse(await receiver.cli('home', '--json'));
  assert.equal((await home()).preferences.revision, 0);
  await receiver.desk('profile report detailed');
  await assert.rejects(receiver.desk('profile apply ' + choices + ' 0'));
  assert.equal((await home()).preferences.report, 'detailed');
  await receiver.desk('profile apply ' + choices + ' 1');
  const changed = await home();
  assert.equal(changed.profileId, receiver.profileId);
  assert.equal(changed.preferences.revision, 2);
  assert.equal(changed.preferences.report, 'brief');
  assert.equal(changed.preferences.inbox, 5);
  await receiver.desk('profile apply ' + choices + ' 2');
  assert.equal((await home()).preferences.revision, 2);
  assert.doesNotMatch(await receiver.desk('timeline'), /KIANA-DESK-PROFILE/);
  await Promise.all([receiver.cli('link','gallery'),second.cli('link','billing')]);
  const sent = await sender.desk('offer studio gallery Inspect fixture --accept file:fixture.txt exists');
  const id = sent.match(/[0-9a-f-]{36}/)?.[0];
  assert.ok(id, sent);
  const more = await sender.desk('offer build billing Review fixture --accept file:fixture.txt exists');
  const another = more.match(/[0-9a-f-]{36}/)?.[0];
  assert.ok(another && another !== id);
  // A device with the same presentation label cannot report for another ID.
  const wrong = {handoff:id, project:'gallery', state:'failed', evidence:999, outdated:false};
  await browser().dispatch({type:'home_message',text:'Remote status only · ' + JSON.stringify(wrong),
    device_capsule:{...first.home[0].device_capsule,device_id:'mobile',label:'studio'}});
  const initial = await sender.desk('outbox');
  assert.ok(initial.includes(id) && initial.includes(another));
  assert.doesNotMatch(initial,/failed|999 条证据/);
  assert.equal(initial.match(/未收到目标设备/g).length,2);
  await host.close();
  origin = await start();
  const incoming = await receiver.desk('incoming');
  assert.ok(incoming.includes(id), incoming);
  assert.ok(!incoming.includes('PRIVATE_'));
  assert.equal(JSON.parse(await receiver.cli('portfolio', '--json')).tickets.length, 0);
  assert.ok(!incoming.includes(another));
  const otherOffers = await second.desk('incoming');
  assert.ok(otherOffers.includes(another) && !otherOffers.includes(id));
  await assert.rejects(second.desk('receive ' + id));
  await Promise.all([receiver.desk('receive ' + id),second.desk('receive ' + another)]);
  assert.equal(count()+secondCount(), 0);
  await Promise.all([receiver.cli('take', id),second.cli('take',another)]);
  assert.ok(overlapping,'both workers must be in flight at the same time');
  assert.equal(count(), 2);
  assert.equal(secondCount(), 2);
  const local = JSON.parse(await receiver.cli('portfolio', '--json'));
  assert.equal(local.tickets[0].state, 'accepted');
  await Promise.all([receiver.desk('share-result ' + id),second.desk('share-result ' + another)]);
  const outbox = await sender.desk('outbox');
  assert.equal(outbox.match(/accepted/g).length,2);
  assert.ok(outbox.includes('studio / gallery') && outbox.includes('build / billing'));
  assert.doesNotMatch(outbox,/PRIVATE_|999 条证据/);
  assert.equal((await openOutbox(sender)).trim(),outbox.trim());
  const result = await sender.desk('timeline');
  assert.match(result, /accepted/);
  assert.ok(result.includes(id));
  assert.doesNotMatch(result, /KIANA-DESK-OFFER/);
  const view = await browser().snapshot();
  assert.equal(view.home.length, 8);
  assert.ok(!JSON.stringify(view).includes(second.profileId));
  assert.ok(!JSON.stringify(view).includes(sender.profileId));
  assert.ok(!JSON.stringify(view).includes(receiver.profileId));
  const snapshot = view.home.find(row => row.data.text.startsWith('KIANA-DESK-PROFILE/1 '));
  assert.deepEqual(Object.keys(JSON.parse(snapshot.data.text.split(' ', 2)[1])).sort(), ['inbox', 'nonce', 'report']);
  assert.doesNotMatch(JSON.stringify(view), /PRIVATE_|personal-workspace|pm-sync\.json/);
  assert.equal((await browser('unrelated').snapshot()).home.length, 0);
  assert.equal(JSON.parse(await sender.cli('portfolio','--json')).tickets.length, 0);
});

// Link two actual CLI processes to one private test account. Both projects
// use the same alias so that routing a bad address locally would be visible.
async function addressed(t) {
  const { createSelfHost } = await load('worker/src/self_host/server.ts');
  const { createApi } = await load('web/src/api.ts');
  const sender = await fixture(t, input => {
    const body = textContent(input);
    if (input.messages.some(m => m.role === 'tool')) return '已准备好提议，请先核对。';
    if (body.includes('<remote-progress ') && !body.includes('studio/')) return '这是设备主动分享的进展。';
    if (!body.includes('studio/') && !body.includes('laptop/')) return '私人话题';
    const args = {project:body.includes('WRONG_ALIAS') ? 'billing' : 'gallery',
      objective:'检查相册说明中的整理日期。', acceptance_criteria:['file:README.md exists']};
    if (body.includes('INJECT_AFTER')) args.after = [randomUUID()];
    return {name:'dispatch_project',args};
  });
  const receiver = await fixture(t);
  const key = randomBytes(32).toString('hex'), channel = randomUUID();
  const noNetwork = async () => {throw new Error('Unexpected external request');};
  const service = createSelfHost({
    sqlitePath:join(sender.env.HOME,'account.sqlite'),host:'127.0.0.1',port:0,imLongConnections:[],
    env:{KIANA_AUTH_SECRET:key, UPSTREAM_FETCH:noNetwork, IM_FETCH:noNetwork},
  });
  const origin = 'http://127.0.0.1:' + (await service.listen()).port;
  t.after(async () => {await service.close();});
  const client = createApi({
    getAccess: () => ({mode:'persistent',token:issueTestToken(key,'owner')}),
    fetcher: (route,opts) => fetch(origin + route,opts),
  }).pm;
  const events = async () => (await client.snapshot()).home;
  async function configure(f,name) {
    await f.initProject();
    await f.cli('link','gallery');
    const {profileId} = JSON.parse(await f.cli('home','--json'));
    const file = join(f.env.KIANA_CODING_AGENT_DIR,'pm-sync.json');
    const data = {enabled:true,endpoint:origin,token:issueTestToken(key,'owner'),
      device_id:name,label:name,desk:{profile_id:profileId,channel}};
    const rewrite = label => writeFile(file,JSON.stringify({...data,label}),{mode:0o600});
    await rewrite(name);
    return rewrite;
  }
  const rewrite = await configure(sender,'laptop');
  await configure(receiver,'studio');
  await sender.cli('desk','-p','/work personal set 旅行 PRIVATE_ROUTE_FACT');
  await sender.cli('dispatch','gallery','PRIVATE_LOCAL_OBJECTIVE','--accept','file:README.md exists');
  const query = '请派给 studio/gallery 检查旅行相册说明，验收 file:README.md exists';
  return {sender,receiver,events,rewrite,query};
}

test('remote progress is a separate read-only turn even when a local project shares the alias', {
  timeout:120000,
}, async t => {
  const {sender,receiver,events} = await addressed(t);
  const offer = async target => {
    const result = await sender.cli('desk','-p','/work offer ' + target +
      ' gallery PRIVATE_REMOTE_GOAL --accept file:README.md exists');
    return result.match(/[0-9a-f-]{36}/)[0];
  };
  const id = await offer('studio');
  const other = await offer('build');
  await receiver.cli('desk','-p','/work receive ' + id);
  await receiver.cli('cancel',id);
  await receiver.cli('desk','-p','/work share-result ' + id);
  const before = await events();
  const web = await sender.open('--device-handoffs');
  const ask = async text => {
    const start = sender.requests.length;
    assert.equal((await web.post('turn',{text,revision:(await web.read()).revision})).status,202);
    const view = await web.idle();
    assert.equal(view.portfolio.tickets.length,1);
    assert.equal(view.draft,false);
    const requests = sender.requests.slice(start);
    assert.ok(requests.length);
    const body = textContent(requests[0]);
    assert.doesNotMatch(body,/PRIVATE_|README|pm-sync\.json|DUMMY_SECRET/);
    assert.match(body,/<remote-progress /);
    assert.ok(requests.every(r=>(r.tools?.length ?? 0)===0));
    return body;
  };
  const selected = await ask('studio/gallery 进展如何');
  assert.ok(selected.includes(id) && !selected.includes(other));
  assert.match(selected,/cancelled/);
  const pending = await ask('设备进展 build/gallery');
  assert.ok(pending.includes(other) && !pending.includes(id));
  assert.doesNotMatch(pending,/cancelled/);
  const all = await ask('设备进展');
  assert.ok(all.includes(id) && all.includes(other));
  const missing = await ask('设备进展 unknown/gallery');
  assert.ok(!missing.includes(id) && !missing.includes(other));
  const invalid = await ask('帮我派给 studio/gallery 处理');
  assert.match(invalid,/confirm_device/);
  assert.ok(!invalid.includes(id) && !invalid.includes(other));
  for (const text of ['委托 gallery 维护 docs/wiki','查看 gallery 的 docs/wiki 进展如何']) {
    assert.equal((await web.post('turn',{text,revision:(await web.read()).revision})).status,202);
    await web.idle();
    const local = sender.requests.at(-1);
    assert.match(textContent(local),/PRIVATE_LOCAL_OBJECTIVE/);
    assert.doesNotMatch(textContent(local),/<remote-progress |PRIVATE_ROUTE_FACT|cancelled/);
    assert.ok(local.tools.some(t=>t.function.name==='dispatch_project'));
  }
  assert.deepEqual(await events(),before);
  await sender.close();
  assert.equal(JSON.parse(await sender.cli('portfolio','--json')).tickets.length,1);
  assert.equal(receiver.requests.length,0);
});

test('only review of the exact device draft can publish, without leaking the local project or memory', {
  timeout:120000,
}, async t => {
  const {sender,receiver,events,rewrite,query} = await addressed(t);
  await assert.rejects(sender.cli('desk','--device-handoffs','-p','test'),/--device-handoffs requires/);
  let web = await sender.open();
  async function turn(text) {
    const {revision} = await web.read();
    assert.equal((await web.post('turn',{revision,text})).status,202);
    const state = await web.idle();
    assert.equal(state.portfolio.tickets.length,1);
    return state;
  }
  async function propose() {
    const state = await turn(query);
    assert.equal(state.deviceDraft,true);
    assert.equal(state.draft,true);
    const {revision} = state;
    const r = await web.post('brief',{action:'preview',revision});
    assert.equal(r.status,200);
    const preview = await r.json();
    assert.equal(preview.project,'gallery');
    assert.equal(preview.device,'studio');
    assert.deepEqual(preview.checks,['file:README.md exists']);
    assert.ok(!JSON.stringify(state).includes(preview.key));
    assert.ok(!JSON.stringify(sender.requests).includes(preview.key));
    assert.doesNotMatch(textContent(sender.requests.at(-1)),/PRIVATE_|DUMMY_SECRET|pm-sync\.json/);
    const routing = '<pm-portfolio selected="gallery" device="studio" mode="remote_draft">';
    assert.ok(textContent(sender.requests.at(-1)).includes(JSON.stringify(routing).slice(1,-1)));
    return {key:preview.key,revision,action:'share'};
  }
  const initial = await propose();
  assert.equal((await web.post('brief',initial)).status,403);
  assert.equal((await web.post('brief',{...initial,action:'send'})).status,409);
  assert.equal((await events()).length,0);
  await sender.close();
  web = await sender.open('--device-handoffs');
  for(const bad of ['派给 laptop/gallery 测试','派给 studio//gallery 测试',query+' WRONG_ALIAS',query+' INJECT_AFTER']) {
    const state = await turn(bad);
    assert.equal(state.draft,false);
    assert.equal(state.deviceDraft,false);
  }
  const outdated = await propose();
  await rewrite('changed');
  assert.notEqual((await web.post('brief',outdated)).status,200);
  assert.equal((await events()).length,0);
  await rewrite('laptop');
  const stale = await propose();
  const next = await turn('另一个话题');
  assert.equal(next.draft,false);
  assert.equal((await web.post('brief',{...stale,revision:next.revision})).status,409);
  const current = await propose();
  assert.equal((await web.post('brief',{...current,device:'somewhere'})).status,400);
  assert.equal((await web.post('brief',current,'https://unrelated.invalid')).status,403);
  assert.equal((await events()).length,0);
  const sent = await Promise.all([web.post('brief',current),web.post('brief',current)]);
  assert.deepEqual(sent.map(r => r.status).sort(),[200,409]);
  const {id} = await sent.find(r => r.ok).json();
  assert.match(id,/^[0-9a-f-]{36}$/);
  const published = await events();
  assert.equal(published.length,1);
  assert.doesNotMatch(JSON.stringify(published),/PRIVATE_|DUMMY_SECRET|personal-workspace|pm-sync\.json/);
  const envelope = JSON.parse(published[0].data.text.replace(/^KIANA-DESK-OFFER\/1 /,''));
  assert.equal(envelope.target,'studio');
  assert.equal(envelope.objective,'检查相册说明中的整理日期。');
  const delivered = await receiver.cli('desk','-p','/work incoming');
  assert.ok(delivered.includes(id));
  assert.equal(JSON.parse(await receiver.cli('portfolio','--json')).tickets.length,0);
  assert.equal(receiver.requests.length,0);
  const outbox = await (await web.query('/api/outbox')).json();
  assert.ok(outbox.text.includes(id));
  assert.equal((await web.read()).portfolio.tickets.length,1);
});

test('the recipient separately confirms import and status, tied to the current charter, local state and page', {
  timeout:120000,
}, async t => {
  const {sender,receiver,events} = await addressed(t);
  await sender.cli('desk','-p','/work offer studio gallery Inspect README --accept file:README.md exists');
  let web = await receiver.open();
  const preview = async () => {
    const {revision} = await web.read();
    const response = await web.post('devices',{action:'preview',revision});
    assert.equal(response.status,200);
    const {offers} = await response.json();
    assert.equal(offers.length,1);
    const [{key,id,project,source,checks,objective,received,report}] = offers;
    assert.equal(source,'laptop');
    assert.equal(project,'gallery');
    assert.equal(objective,'Inspect README');
    assert.deepEqual(checks,['file:README.md exists']);
    assert.ok(!JSON.stringify(await web.read()).includes(key));
    return {key,id,revision,received,report};
  };
  const post = ({key,revision},action='receive') => web.post('devices',{action,key,revision});
  assert.equal((await web.post('devices',{action:'preview',revision:(await web.read()).revision})).status,403);
  await receiver.close();
  web = await receiver.open('--device-handoffs');
  const first = await preview();
  assert.equal(first.received,false);
  assert.equal((await web.read()).portfolio.tickets.length,0);
  const b = await preview();
  assert.notEqual(b.key,first.key);
  assert.equal((await post(first)).status,409);
  assert.equal((await post(b,'report')).status,409);
  assert.equal((await web.post('devices',{action:'receive',key:b.key,revision:b.revision,project:'billing'})).status,400);
  await receiver.cli('charter','gallery','--revision','0','--goal','私人目标 PRIVATE_CHARTER');
  assert.equal((await post(b)).status,409);
  assert.equal((await web.read()).portfolio.tickets.length,0);
  const c = await preview();
  assert.equal((await post(c)).status,200);
  assert.equal((await post(c)).status,409);
  const [ticket] = (await web.read()).portfolio.tickets;
  assert.equal(ticket.state,'queued');
  assert.equal(ticket.id,c.id);
  assert.equal(ticket.receipt,null);
  const pending = await preview();
  assert.equal(pending.received,true);
  assert.equal(pending.report.state,'queued');
  await receiver.cli('cancel',c.id);
  assert.equal((await post(pending,'report')).status,409);
  assert.equal((await events()).length,1);
  const current = await preview();
  assert.equal(current.report.state,'cancelled');
  assert.equal((await post(current)).status,409);
  assert.equal((await post(current,'report')).status,200);
  assert.equal((await post(current,'report')).status,409);
  const saved = await events();
  assert.equal(saved.length,2);
  const receipt = saved.find(e=>e.data.text.startsWith('Remote status only'));
  assert.ok(receipt);
  assert.doesNotMatch(JSON.stringify(receipt),/PRIVATE_|README|DUMMY_SECRET|personal-workspace|pm-sync/);
  assert.match(await sender.cli('desk','-p','/work outbox'),/cancelled/);
  assert.equal(receiver.requests.length,0);
});

test('a phone-sized sender and a desktop recipient complete a reviewed device delivery using only the browser', {
  timeout:120000,skip:!process.env.KIANA_PLAYWRIGHT && 'set KIANA_PLAYWRIGHT to playwright/index.mjs',
}, async t => {
  const {sender,receiver,events,query} = await addressed(t);
  const source = await sender.open('--device-handoffs');
  const dest = await receiver.open('--device-handoffs','--project-dir','.');
  const {chromium} = await import(pathToFileURL(process.env.KIANA_PLAYWRIGHT));
  const browser = await chromium.launch({headless:true,executablePath:process.env.KIANA_CHROME});
  t.after(() => browser.close());
  const errors = [];
  const open = async (web,mobile) => {
    const page = await browser.newPage({viewport:mobile ? {width:390,height:844} : {width:1280,height:830},
      isMobile:mobile,hasTouch:mobile,locale:'zh-CN'});
    page.setDefaultTimeout(15000);
    page.on('pageerror',e=>errors.push(e.message));
    await page.goto(web.url);
    await page.waitForSelector('#connection.ready');
    return page;
  };
  const capture = async (page,name) => {
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth),true);
    if (process.env.KIANA_DESK_SCREENSHOTS) {
      await page.screenshot({path:join(process.env.KIANA_DESK_SCREENSHOTS,name+'.png')});
    }
  };
  const [phone,desktop] = await Promise.all([open(source,true),open(dest,false)]);
  await phone.locator('#composer textarea').fill(query);
  await phone.locator('#send').click();
  await phone.getByRole('button',{name:'核对跨设备提议'}).click();
  await phone.locator('#draft[open]').waitFor();
  assert.match(await phone.locator('#draft-content').textContent(),/studio.*gallery.*整理日期/);
  assert.doesNotMatch(await phone.locator('#draft-content').textContent(),/PRIVATE_|DUMMY_SECRET/);
  await capture(phone,'device-offer');
  assert.equal((await events()).length,0);
  await phone.getByRole('button',{name:'发到账号频道'}).click();
  await phone.locator('#draft-result').waitFor();
  const [proposal] = await events();
  assert.ok(proposal.data.text.includes('studio'));
  async function showInbox() {
    await desktop.locator('#outbox').click();
    await desktop.locator('#reports:not(:has(.job))').getByText('最近的频道记录',{exact:false}).waitFor();
    await desktop.locator('#incoming-tab').click();
    await desktop.locator('#reports .job').waitFor();
  }
  await showInbox();
  await desktop.getByRole('button',{name:'核对并接收'}).click();
  await capture(desktop,'device-receive');
  assert.equal((await dest.read()).portfolio.tickets.length,0);
  await desktop.getByRole('button',{name:'确认加入清单'}).click();
  await desktop.getByText('已加入本机清单，尚未接单。').waitFor();
  await desktop.locator('#close-remote').click();
  assert.equal(receiver.requests.length,0);
  await desktop.locator('.selectable input').check();
  await desktop.locator('#review').click();
  await desktop.locator('#confirm').click();
  await desktop.locator('.state.accepted').waitFor({timeout:40000});
  assert.equal((await events()).length,1);
  await showInbox();
  await desktop.getByRole('button',{name:'核对回报'}).click();
  await capture(desktop,'device-report');
  await desktop.getByRole('button',{name:'确认分享状态'}).click();
  await desktop.getByText('已分享状态摘要。').waitFor();
  await phone.locator('#projects-tab').click();
  await phone.locator('#outbox').click();
  await phone.getByText('检查 passed',{exact:false}).waitFor();
  assert.match(await phone.locator('#reports').textContent(),/studio \/ gallery.*\n.*accepted/);
  const before = sender.requests.length;
  await phone.getByRole('button',{name:'让管家汇总'}).click();
  assert.equal(await phone.locator('#composer textarea').inputValue(),'设备进展');
  assert.equal(sender.requests.length,before);
  await phone.locator('#send').click();
  await phone.getByText('这是设备主动分享的进展。').waitFor();
  const summary = sender.requests.at(-1);
  assert.match(textContent(summary),/<remote-progress .*accepted/);
  assert.doesNotMatch(textContent(summary),/PRIVATE_|README|整理日期/);
  assert.equal(summary.tools?.length ?? 0,0);
  assert.equal((await events()).length,2);
  const report = (await events()).find(e=>e.data.text.startsWith('Remote status only'));
  assert.ok(report && !/PRIVATE_|DUMMY_SECRET|README|整理日期/.test(report.data.text));
  assert.equal((await source.read()).portfolio.tickets.length,1);
  assert.equal((await dest.read()).portfolio.tickets[0].state,'accepted');
  assert.equal(receiver.requests.filter(r=>r.tools?.some(x=>x.function.name==='read')).length,2);
  assert.deepEqual(errors,[]);
});
