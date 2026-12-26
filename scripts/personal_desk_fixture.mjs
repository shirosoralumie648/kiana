// Disposable local CLI, project and streaming provider for desk integration tests.
import assert from 'node:assert/strict';
import { execFile, spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { promisify } from 'node:util';

const root = resolve(import.meta.dirname, '..');
const binary = resolve(process.env.KIANA_TEST_BIN ?? join(root, 'target/debug/kiana'));
const exec = promisify(execFile);
export const textContent = request => JSON.stringify(request.messages);
const setAnswer = (content, action) => ({
  id: 'chatcmpl-web', model: 'pm-test', created: 0, object: 'chat.completion.chunk',
  choices: [{index:0, delta: action ? {
    tool_calls: [{index:0, id:'handoff', type:'function', function: {
      name:'dispatch_project', arguments:JSON.stringify(action),
    }}],
  } : {role:'assistant', content}, finish_reason: action ? 'tool_calls' : 'stop'}],
  usage: { prompt_tokens: 10, completion_tokens: 1, total_tokens: 11 },
});

export async function fixture(t, reply, protocolEvents, extraModels = [], extraProviders = {}) {
  const bytesReceived = [];
  const requests = [];
  const server = createServer(async (req, res) => {
    const bytes = [];
    for await (const piece of req) bytes.push(piece);
    const body = Buffer.concat(bytes);
    bytesReceived.push(body.length);
    const input = JSON.parse(body);
    requests.push(input);
    const events = protocolEvents?.(req.url, input, req.headers);
    if (events) {
      res.writeHead(200, {'content-type': 'text/event-stream'});
      res.end(events.map(event => 'event: ' + event.type + '\ndata: ' + JSON.stringify(event) + '\n\n').join(''));
      return;
    }
    const user = input.messages.filter(m => m.role === 'user').map(m => JSON.stringify(m.content));
    const asked = phrase => user.some(text => text.includes(phrase) && !text.includes('<pm-home'));
    if (asked('SLOW_TURN')) {
      await Promise.race([delay(6000, undefined, {ref:false}), once(res, 'close')]);
      if (res.destroyed) return;
    }
    let answer = setAnswer('已经记下这一轮的安排。');
    const worker = input.tools?.some(t => t.function.name === 'read');
    if (reply) {
      const output = await reply(input);
      if (typeof output === 'string') answer = setAnswer(output);
      else {
        answer = setAnswer('', {});
        answer.choices[0].delta.tool_calls[0].function = {
          name:output.name, arguments:JSON.stringify(output.args),
        };
      }
    } else if (worker && !input.messages.some(m => m.role === 'tool')) {
      answer = setAnswer('', {});
      const call = answer.choices[0].delta.tool_calls[0];
      call.function = {name:'read',arguments:JSON.stringify({path:'README.md'})};
    } else if (asked('WEB_DISPATCH')) {
      answer = input.messages.some(m => m.role === 'tool')
        ? setAnswer('已交给 gallery，等待项目端接单。')
        : setAnswer('', {project:'gallery', objective:asked('SHOW_COVERAGE') ? 'README.md 必须存在。manifest.json 中 ready 必须为 true。' : '核对相册的说明文档',
          acceptance_criteria:['file:README.md exists'], deliverable:'核对报告', out_of_scope:[]});
    } else if (asked('旅行')) {
      answer = setAnswer('PRIVATE_RESPONSE');
    } else if (asked('进展如何') && textContent(input).includes('accepted')) {
      answer = setAnswer('相册项目的 README.md 已通过文件存在检查，内容还需要另行审阅。');
    } else if (asked('今天先看')) {
      answer = setAnswer('建议先整理相册项目的用户反馈。发布清单的核对要等这项工作通过验收。');
    }
    res.writeHead(200, {'content-type': 'text/event-stream'});
    res.end('data: ' + JSON.stringify(answer) + '\n\ndata: [DONE]\n\n');
  });
  await new Promise((ok, fail) => server.once('error', fail).listen(0,'127.0.0.1',ok));
  const dir = await mkdtemp(join(tmpdir(),'kiana-web-'));
  const agent = join(dir, 'agent');
  const cwd = join(dir, 'project');
  await mkdir(agent, {mode:0o700});
  await mkdir(cwd);
  const env = {
    HOME:dir, USERPROFILE:dir, PATH:process.env.PATH, TERM:'xterm-256color', FORCE_COLOR:'0',
    KIANA_CODING_AGENT_DIR:agent, KIANA_CONTINUITY_DIR:join(dir,'continuity'),
    KIANA_PACKAGE_DIR: join(root,'crates/kiana-coding-agent/tests/fixtures/package_root'),
    KIANA_OFFLINE:'1', KIANA_TELEMETRY:'0',
  };
  const provider = {
    api: 'openai-completions', baseUrl:'http://127.0.0.1:' + server.address().port + '/v1',
    apiKey:'DUMMY_SECRET', models:[{id:'pm-test', name:'PM', contextWindow:64000,maxTokens:2048,input:['text']}, ...extraModels],
  };
  await writeFile(join(agent,'models.json'),JSON.stringify({providers:{fixture:provider, ...extraProviders}}));
  await writeFile(join(agent,'settings.json'),JSON.stringify({defaultProvider:'fixture',defaultModel:'pm-test'}));
  const cli = async (...args) => {
    const pending = exec(binary,['--offline','work',...args],{cwd,env,timeout:30000});
    pending.child.stdin.end();
    return (await pending).stdout;
  };
  let child;
  async function close() {
    if (!child || child.exitCode != null || child.signalCode) return;
    const exit = once(child, 'exit');
    child.kill('SIGINT');
    const timer = setTimeout(() => child.kill('SIGKILL'), 12000);
    const [code] = await exit;
    clearTimeout(timer);
    assert.equal(code,0);
  }
  t.after(async () => {
    try { await close(); } finally {
      server.closeAllConnections();
      server.close();
      // A detached receiver can finish its last atomic write just after
      // the web process exits. Retry only the standard transient fs errors.
      await rm(dir,{recursive:true,force:true,maxRetries:6,retryDelay:100});
    }
  });
  async function open(...args) {
    child = spawn(binary,['--offline','work','--web',...args],{cwd,env,stdio:['ignore','ignore','pipe']});
    let log = '';
    child.stderr.setEncoding('utf8');
    child.stderr.on('data', chunk => { log += chunk; });
    for (let i=0;i<400;i++) {
      const found = log.match(/http:\/\/127\.0\.0\.1:\d+\/#([a-f0-9]{64})/);
      if (found) {
        const url = found[0];
        const {origin} = new URL(url);
        const auth = {authorization:'Bearer ' + found[1]};
        const query = (route, options = {}) => fetch(origin + route,{headers:auth,...options});
        const post = (route,body,source=origin) => query('/api/' + route,{
          method:'POST', headers:{...auth,origin:source,'content-type':'application/json'}, body:JSON.stringify(body),
        });
        const read = async () => (await query('/api/desk')).json();
        const idle = async () => {
          for (let trial=0;trial<160;trial++) {
            const desk = await read();
            if (desk.pending == null) return desk;
            await delay(100);
          }
          assert.fail('desk did not finish');
        };
        return {url, origin, query, post, read, idle};
      }
      if (child.exitCode != null) break;
      await delay(50);
    }
    assert.fail(log.replace(/#[^\s]+/g,'[redacted]').slice(-400));
  }
  async function initProject(directory = cwd) {
    await writeFile(join(directory,'README.md'),'PRIVATE_REPO_CONTENT');
    for (const args of [['init','-q'],['add','README.md'],['-c','user.email=test@example.org',
      '-c','user.name=Test','commit','-qm','Project']]) {
      await exec('git',args,{cwd:directory,env});
    }
  }
  const other = join(dir,'second-project');
  await mkdir(other);
  const linkOther = () => exec(binary,['--offline','work','link','billing'],{cwd:other,env,timeout:10000});
  return {cli,open,close,requests,initProject,linkOther,binary,cwd,env,bytesReceived};
}

// A project may ask for clarification twice before dispatching the first Worker.
export async function planningFixture(t, reason = n => 'PRIVATE_QUESTION_' + n + ' 需要你确认相册范围。') {
  const plans = [], workers = [];
  const setup = await fixture(t, query => {
    const names = query.tools?.map(tool => tool.function.name) ?? [];
    if (names.includes('dispatch_project')) return '收到阶段状态。';
    if (names.includes('write')) {
      workers.push(query);
      if (query.messages.some(m => m.role === 'tool')) return '本阶段已完成。';
      return {name:'write', args:{path:'manifest.json',content:'{"ok":true}'}};
    }
    plans.push(query);
    if (plans.length < 3) return JSON.stringify({action:'escalate',category:'scope',
      reason:reason(plans.length)});
    return JSON.stringify({action:'dispatch',steps:['写入清单并核对格式']});
  });
  const {cli, initProject} = setup;
  await initProject();
  await cli('link','gallery');
  await cli('charter','gallery','--revision','0','--goal','长期维护相册','--constraint','禁止公开相册','--protect','README.md');
  await cli('dispatch','gallery','持续维护相册，第一阶段创建 manifest.json','--accept',
    'file_written:manifest.json','--accept','file:manifest.json json-valid');
  const status = async () => {
    const snapshot = JSON.parse(await cli('portfolio','--json'));
    assert.equal(snapshot.tickets.length,1);
    assert.doesNotMatch(JSON.stringify(snapshot),/PRIVATE_|reservedRunId/);
    return snapshot.tickets[0];
  };
  const {id} = await status();
  await assert.rejects(cli('take',id));
  const initial = await status();
  assert.equal(initial.state,'needs_review');
  assert.equal(initial.receipt.progress.escalated,true);
  assert.equal(initial.receipt.runId,null);
  return {...setup,plans,workers,initial,status,id};
}
