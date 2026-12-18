// Two distinct, real CLI sessions, identical synthetic turns and model replies.
// No account, actual inference, token estimates or timing comparisons.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import test from 'node:test';
import { fixture, textContent } from './personal_desk_fixture.mjs';

const labels = ['gallery','billing'];
const sample = Array.from({length:40}, (_,i) => ({
  name:labels[i % 2], id:String(i).padStart(2,'0'),
}));
function input({name,id}) {
  const focus = name === 'gallery' ? '保留照片原始时间和文件名，先梳理现有导出工具的限制。'
    : '保留账单的原有精度和历史月份，先梳理不同来源的差异。';
  return name + '，记录本次讨论 Q_' + id + '。' + focus +
    '这轮只讨论优先级。按已知情况整理一条建议，不要修改文件、执行命令或创建委托。';
}
function reply(request) {
  const id = [...textContent(request).matchAll(/Q_(\d{2})/g)].at(-1)?.[1];
  return 'R_' + id + '。先确定要保护的原始信息，再用只读样本比较现状，列出需要你确认的差异。' +
    '在确认范围之前不调整实现。当前只有讨论记录，没有产生可以验收的交付物。';
}

// Pure local counterfactual, never sent to the provider. Reuse the desk's
// observed system prompt, tools, attachments, current input and wire format.
// Replace only the contiguous, complete question/answer pairs. Check each
// actual pair before using the same shapes for the omitted conversations.
function replayWithFullHistory(requests, rows) {
  const previous = [];
  return requests.map((request,i) => {
    const {messages} = request;
    const index = messages.findIndex(m => JSON.stringify(m.content).includes('Q_' + sample[i].id));
    const summary = messages.findIndex(m => JSON.stringify(m.content).includes('<pm-home '));
    assert.equal(summary,index-1,'the request context must immediately precede this question');
    assert.equal(index,messages.length-1,'the last message must be the question');
    const first = summary - 2 * rows[i].answers.length;
    assert.ok(first > 0);
    assert.equal(Buffer.byteLength(JSON.stringify(request)), rows[i].bytes);
    assert.deepEqual(messages.slice(first,summary), rows[i].answers.flatMap(id => previous[Number(id)]));
    const all = {...request, messages:[
      ...messages.slice(0,first), ...previous.flat(), ...messages.slice(summary),
    ]};
    const bytes = Buffer.byteLength(JSON.stringify(all));
    const older = sample.slice(0,i);
    previous.push([messages[index],{role:'assistant',content:reply(request)}]);
    assert.ok(i === 0 ? bytes === rows[i].bytes : bytes > rows[i].bytes);
    return {bytes, answers:older, other:older.filter(row => row.name !== sample[i].name)};
  });
}

async function play(setup, args) {
  const {binary, cwd, env, requests, bytesReceived} = setup;
  const offset = requests.length;
  const child = spawn(binary,['--offline',...args,'--mode','rpc'],{cwd,env,stdio:['pipe','pipe','ignore']});
  const exit = once(child,'exit');
  const timer = setTimeout(() => child.kill('SIGKILL'),90000);
  let sent = 0;
  let buffer = '';
  function next() {
    if (sent === sample.length) {
      child.stdin.end();
      return;
    }
    const item = sample[sent++];
    child.stdin.write(JSON.stringify({type:'prompt', id:item.id, message:input(item)}) + '\n');
  }
  try {
    next();
    child.stdout.setEncoding('utf8');
    for await (const chunk of child.stdout) {
      buffer += chunk;
      const lines = buffer.split('\n');
      buffer = lines.pop();
      for (const line of lines) {
        if (!line.trim()) continue;
        const frame = JSON.parse(line);
        if (frame.type === 'response') assert.equal(frame.success,true,frame.error);
        if (frame.type === 'agent_settled') next();
      }
    }
    const [code] = await exit;
    assert.equal(code,0,'RPC ended with ' + (requests.length - offset) + ' requests');
  } finally {
    clearTimeout(timer);
    if (child.exitCode == null && !child.signalCode) child.kill('SIGKILL');
  }
  assert.equal(requests.length-offset,sample.length);
  return requests.slice(offset).map((request, index) => {
    const text = textContent(request);
    const marker = prefix => [...text.matchAll(new RegExp(prefix + '_(\\d{2})','g'))].map(m => m[1]);
    const users = marker('Q');
    const answers = marker('R');
    const {id,name} = sample[index];
    assert.equal(users.at(-1),id);
    const other = users.filter(id => sample[Number(id)].name !== name);
    return {users,answers,other,bytes:bytesReceived[offset+index]};
  });
}

test('context selection across 40 alternating project turns on the provider wire', {timeout:200000}, async t => {
  const setup = await fixture(t,reply);
  await setup.cli('link','gallery');
  await setup.linkOther();
  const direct = await play(setup,['--app','agent']);
  const desk = await play(setup,['work','desk']);
  const full = replayWithFullHistory(setup.requests.slice(direct.length), desk);
  for (const [i,row] of desk.entries()) {
    const request = setup.requests[direct.length + i];
    const otherAlias = labels[(i+1)%labels.length];
    assert.ok(!JSON.stringify(request).includes(otherAlias),
      'a focused request advertised another project alias on turn ' + i);
    const relevant = sample.slice(0,i).filter(prev => prev.name === sample[i].name).slice(-4);
    assert.deepEqual(row.users,[...relevant, sample[i]].map(item => item.id));
    assert.deepEqual(row.answers,relevant.map(item => item.id));
    assert.equal(row.other.length,0);
  }
  const summary = rows => ({
    first:rows.at(0).bytes, twentieth:rows.at(19).bytes, last:rows.at(-1).bytes,
    total:rows.reduce((n,row) => n+row.bytes,0),
    maxPriorPairs:Math.max(...rows.map(row => row.answers.length)),
    requestsIncludingOtherProject:rows.filter(row => row.other.length).length,
  });
  t.diagnostic('JSON request bytes with fixed streaming stub ' +
    JSON.stringify({agent:summary(direct),desk:summary(desk),deskFullHistoryOffline:summary(full)}));
});
