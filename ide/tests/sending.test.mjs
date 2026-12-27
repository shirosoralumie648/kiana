import assert from 'node:assert/strict';
import { once } from 'node:events';
import { mkdtempSync, realpathSync, rmSync } from 'node:fs';
import { createServer } from 'node:http';
import Module, { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { waitFor } from './fixture.mjs';

// The real extension code with a scripted Host. Only the editor's own API and
// the native bridge are stand-ins, so every assertion is about what the panel
// is told to show.
let endpoint;
class Sidecar {
  async start() {}
  async stop() {}
  async endpoint() {
    return JSON.stringify({ base_url: endpoint, token: 'test' });
  }
}
class Foreground {
  install(view) {
    this.view = view;
  }
  receive() {}
  snapshot() {
    return this.view;
  }
}
const nothing = () => new Proxy(function () {}, { get: (_, key) => editorValue(key), apply: nothing });
const editorValue = (key) => (key === 'then' || typeof key === 'symbol' ? undefined : nothing());
class EventEmitter {
  event = () => ({ dispose() {} });
  fire() {}
  dispose() {}
}
const uri = (path) => ({ scheme: 'file', fsPath: path, path, toString: () => 'file://' + path });
const partial = (known) => new Proxy(known, { get: (t, key) => t[key] ?? editorValue(key) });
const vscode = partial({
  EventEmitter,
  Uri: { file: uri, joinPath: (base, ...parts) => uri(join(base.fsPath, ...parts)) },
  workspace: partial({ isTrusted: true, textDocuments: [] }),
  window: partial({ visibleTextEditors: [] }),
});
const load = Module._load;
Module._load = function (name, ...rest) {
  if (name === 'vscode') return vscode;
  if (String(name).endsWith('desktop.node')) return { DesktopHost: Sidecar, Foreground };
  return load.call(this, name, ...rest);
};
const { Project } = createRequire(import.meta.url)('../extension/out/project.js');

const approval = {
  approval_id: 'a1',
  status: 'Pending',
  risk: 'write',
  affected_resources: [],
  payload: { truncated: false },
  args: { path: 'note.txt' },
  decision_scope: {},
  decision_seq: 0,
  actions: ['allow_once', 'deny'],
};

async function open(t) {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'kiana-sending-')));
  const host = { seq: 0, turn: undefined, approvals: [], history: [], prompts: [], broken: 0 };
  let stream;
  const view = () => ({
    session_id: 's1',
    watermark_seq: host.seq,
    active_turn: host.turn,
    approvals: host.approvals.map((id) => ({ status: 'Pending', binding: { approval_id: id } })),
    focus: { resolution: 'none', focus_epoch: 0 },
  });
  host.emit = (type, payload = {}) => {
    const frame = { kind: 'event', type, seq: ++host.seq, payload };
    stream?.write('data: ' + JSON.stringify(frame) + '\n\n');
  };
  host.drop = () => stream.destroy();
  const rpc = {
    hello: () => ({ protocol: 1 }),
    'foreground.snapshot': view,
    'session.planning.get': () => null,
    'config.get': () => ({ values: { editor: [] }, version: 1 }),
    'sessions.messages': () => ({ items: host.history }),
    'sessions.list': () => ({ items: [] }),
    get_session_stats: () => ({}),
    'session.model.get': () => ({ model: null, visionModels: [] }),
    'detail.read': () => ({ view: { data: approval } }),
    'session.prompt': ({ text }) => {
      host.prompts.push(text);
      host.turn = { turn_id: 't1' };
      host.emit('run.accepted');
      const accepted_seq = host.seq;
      setImmediate(() => host.run());
      return { turn_id: 't1', accepted_seq };
    },
  };
  const rest = {
    '/api/v1/spaces': [{ space_id: 'space', root_path: root }],
    '/api/v1/models/active': { configured: true, provider: 'p', model_id: 'm' },
    '/events/latest': { events: [] },
    '/extension/ui/pending': { requests: [] },
    '/api/v1/spaces/space/review/start': { turn: 'r1' },
    '/api/v1/spaces/space/review/finish': { files: [], preexisting: {}, incomplete: false, git: true },
  };
  const server = createServer(async (request, response) => {
    let raw = '';
    for await (const part of request) raw += part;
    const url = new URL(request.url, 'http://local');
    if (url.searchParams.get('stream')) {
      response.writeHead(200, { 'Content-Type': 'text/event-stream' });
      response.write('data: {"kind":"reply"}\n\n');
      stream = response;
      return;
    }
    const call = url.pathname === '/rpc' ? JSON.parse(raw) : undefined;
    if (call?.method === 'foreground.snapshot' && host.broken > 0) {
      host.broken--;
      response.writeHead(503);
      return response.end();
    }
    const body = call ? { result: rpc[call.method](call.params) } : rest[url.pathname];
    if (call?.method === 'session.prompt' && host.loseReply) {
      // Late enough for the turn's own events to arrive first.
      setTimeout(() => response.destroy(), 200);
      return;
    }
    response.writeHead(body ? 200 : 404, { 'Content-Type': 'application/json' });
    response.end(JSON.stringify(body ?? {}));
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  endpoint = 'http://127.0.0.1:' + server.address().port + '/';

  let state = {};
  const panel = {
    context: {
      asAbsolutePath: () => tmpdir(),
      workspaceState: { get: () => undefined, update: async () => {} },
    },
    activity: { render() {} },
    projects: [],
    updateProjects() {},
    view: { webview: { postMessage: async (message) => message.action === 'state' && (state = message) } },
  };
  const project = new Project(panel, root, 'Alpha');
  panel.current = project;
  t.after(async () => {
    await project.close();
    server.closeAllConnections();
    server.close();
    rmSync(root, { recursive: true });
  });
  await project.safe(() => project.connect());
  await waitFor(() => state.ready && !state.busy, 'The scripted Host never connected');
  return {
    host,
    state: () => state,
    send: (text) => project.safe(() => project.receive({ action: 'send', text })),
    settled: () => waitFor(() => state.ready && !state.busy, 'Still busy: ' + JSON.stringify(state)),
  };
}

test('a turn that cannot start says why and returns the message', async (t) => {
  const { host, state, send, settled } = await open(t);
  host.run = () => {
    host.turn = undefined;
    host.emit('run.failed', { error: { code: 'authentication_failed' } });
  };
  await send('Write a note');
  await waitFor(() => state().unsent, 'The message was lost');
  await settled();
  assert.equal(state().unsent.text, 'Write a note');
  assert.match(state().error, /没有可用的凭据/);

  // Reconnecting used to wipe the only explanation.
  host.drop();
  await waitFor(() => !state().ready, 'The connection did not drop');
  await settled();
  assert.match(state().error, /没有可用的凭据/);

  host.run = () => host.emit('run.started');
  await send('Write a note');
  await waitFor(() => host.prompts.length === 2, 'The message could not be sent again');
  assert.equal(state().unsent, undefined);
  assert.equal(state().error, '');
});

test('a turn that fails after it started is not handed back', async (t) => {
  const { host, state, send, settled } = await open(t);
  host.run = () => {
    host.emit('run.started');
    host.turn = undefined;
    host.emit('run.failed', { error: { code: 'prompt_failed' } });
  };
  await send('Write a note');
  await waitFor(() => state().error, 'The failure was not explained');
  await settled();
  // Sending it again would repeat work that already began.
  assert.equal(state().unsent, undefined);
  assert.match(state().error, /没有完成/);
});

test('a turn that started while disconnected is not handed back', async (t) => {
  const { host, state, send, settled } = await open(t);
  // The start is never announced again. Only the conversation shows it.
  host.run = () => {
    host.drop();
    host.seq++;
    host.history.push({ entry_id: 'e1', message: { role: 'user', content: 'Write a note' } });
  };
  await send('Write a note');
  await waitFor(() => state().ready && state().messages.length === 1, 'The turn is missing');
  host.turn = undefined;
  host.emit('run.failed', { error: { code: 'prompt_failed' } });
  await waitFor(() => state().error, 'The failure was not explained');
  await settled();
  assert.equal(state().unsent, undefined);
  assert.match(state().error, /没有完成/);
});

test('a lost reply does not hand back a turn that is running', async (t) => {
  const { host, state, send } = await open(t);
  host.loseReply = true;
  host.run = () => host.emit('run.started');
  await send('Write a note');
  assert.equal(state().unsent, undefined);
  assert.equal(state().error, '');
  assert.equal(state().busy, true);
});

test('a lost reply without any sign of the turn returns the message', async (t) => {
  const { host, state, send } = await open(t);
  host.loseReply = true;
  host.run = () => {};
  await send('Write a note');
  assert.equal(state().unsent.text, 'Write a note');
  assert.match(state().error, /可能没有发出/);
});

test('stopping before the turn begins returns the message', async (t) => {
  const { host, state, send } = await open(t);
  host.run = () => {
    host.turn = undefined;
    host.emit('run.settled', { aborted: true });
  };
  await send('Write a note');
  await waitFor(() => state().unsent, 'The message was lost');
  assert.match(state().error, /已停止/);
});

test('a command with nothing to do only explains itself', async (t) => {
  const { host, state, send, settled } = await open(t);
  host.run = () => {
    host.turn = undefined;
    host.emit('run.failed', { error: { code: 'nothing_to_compact' } });
  };
  await send('/compact');
  await waitFor(() => state().error, 'The result was not explained');
  await settled();
  assert.equal(state().error, '对话还很短，不需要压缩。');
  assert.equal(state().unsent, undefined);
});

test('a lost failure notice still returns the message', async (t) => {
  const { host, state, send } = await open(t);
  // A snapshot drops queued events, so this one never reaches the stream.
  host.run = () => {
    host.turn = undefined;
    host.seq++;
  };
  await send('Write a note');
  await waitFor(() => state().unsent, 'The message was lost');
  assert.equal(state().unsent.text, 'Write a note');
  assert.match(state().error, /没有开始处理/);
});

test('a finished turn is never reported as lost', async (t) => {
  const { host, state, send, settled } = await open(t);
  // Every event about this turn is dropped; only the conversation shows it ran.
  host.run = () => {
    host.history.push({ entry_id: 'e1', message: { role: 'user', content: 'Write a note' } });
    host.history.push({ entry_id: 'e2', message: { role: 'assistant', content: 'Done' } });
    host.turn = undefined;
    host.seq++;
  };
  await send('Write a note');
  await waitFor(() => state().messages.length === 2, 'The reply is missing');
  await settled();
  assert.equal(state().unsent, undefined);
  assert.equal(state().error, '');
});

test('a message sent while disconnected or busy is returned, not dropped', async (t) => {
  const { host, state, send, settled } = await open(t);
  host.drop();
  await waitFor(() => !state().ready, 'The connection did not drop');
  await send('First');
  assert.equal(state().unsent.text, 'First');
  assert.match(state().error, /没有发出/);
  assert.deepEqual(host.prompts, []);

  await settled();
  host.run = () => host.emit('run.started');
  await send('Second');
  await send('Third');
  assert.deepEqual(host.prompts, ['Second']);
  assert.equal(state().unsent.text, 'Third');
  assert.match(state().error, /还没结束/);
});

test('an approval appears even when the first read of it fails', async (t) => {
  const { host, state, send } = await open(t);
  // Nothing else happens until the user decides, so no later event helps.
  host.run = () => {
    host.emit('run.started');
    host.approvals = ['a1'];
    host.broken = 2;
    host.emit('attention');
  };
  await send('Write a note');
  await waitFor(() => state().approvals.length === 1, 'The approval never appeared');
  assert.equal(state().error, '');
});
