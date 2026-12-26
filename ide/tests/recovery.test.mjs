import assert from 'node:assert/strict';
import { once } from 'node:events';
import { mkdtempSync, realpathSync, rmSync } from 'node:fs';
import { createServer } from 'node:http';
import Module, { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { test } from 'node:test';
import { waitFor } from './fixture.mjs';

// Real extension host + project code against a scripted HTTP Host. Only the
// vscode editor window API and the native sidecar bridge are stand-ins.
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
const recoveryPrompts = [];
const infoMessages = [];
const vscode = partial({
  EventEmitter,
  Uri: { file: uri, joinPath: (base, ...parts) => uri(join(base.fsPath, ...parts)) },
  workspace: partial({ isTrusted: true, textDocuments: [] }),
  window: partial({
    visibleTextEditors: [],
    showInformationMessage: (message, ...buttons) => {
      if (buttons.length === 3) {
        return new Promise((resolve) => recoveryPrompts.push({ message, buttons, resolve }));
      }
      infoMessages.push(message);
      return Promise.resolve(undefined);
    },
  }),
});
const load = Module._load;
Module._load = function (name, ...rest) {
  if (name === 'vscode') return vscode;
  if (String(name).endsWith('desktop.node')) return { DesktopHost: Sidecar, Foreground };
  return load.call(this, name, ...rest);
};
const { Project } = createRequire(import.meta.url)('../extension/out/project.js');

const original = '把季度总结写完并核对数据';
const interruptionFor = (id) => ({
  v: 1,
  last_message: id,
  user_id: id + '-user',
  original,
  has_images: false,
  partial: null,
  steps: [],
});

async function open(t, { recoverError } = {}) {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'kiana-recover-')));
  recoveryPrompts.length = 0;
  infoMessages.length = 0;
  let stream;
  const host = {
    seq: 0,
    sessionId: 's1',
    interruption: interruptionFor('msg-a1'),
    recoverCalls: [],
    promptCalls: 0,
    snapshots: 0,
    recoverError,
  };
  const view = () => ({
    session_id: host.sessionId,
    watermark_seq: host.seq,
    incomplete: false,
    active_turn: null,
    approvals: [],
    focus: { resolution: 'none', focus_epoch: 3 },
    interruption: host.interruption,
  });
  const rpcMethods = [];
  const rpc = {
    hello: () => ({ protocol: 1 }),
    'foreground.snapshot': () => {
      host.snapshots++;
      return view();
    },
    'session.planning.get': () => null,
    'config.get': () => ({ values: { editor: [] }, version: 1 }),
    'sessions.messages': () => ({ items: [] }),
    'session.prompt': () => {
      host.promptCalls++;
      return {};
    },
    'session.recover': (params) => {
      host.recoverCalls.push(params);
      if (host.recoverError) throw Object.assign(new Error(host.recoverError), { code: host.recoverError });
      const action = params.action;
      if (action === 'discard') host.interruption = null;
      if (action === 'restart') {
        host.interruption = null;
        return { accepted: true, applied: true, action, draft: original };
      }
      return { accepted: true, applied: true, action, turn_id: 'turn-recover' };
    },
  };
  const rest = {
    '/api/v1/spaces': [{ space_id: 'space', root_path: root }],
    '/api/v1/models/active': { configured: true, provider: 'p', model_id: 'm' },
    '/extension/ui/pending': { requests: [] },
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
    if (call) rpcMethods.push(call.method);
    let body;
    if (call) {
      try {
        body = { result: rpc[call.method]?.(call.params) ?? {} };
      } catch (err) {
        body = { error: { code: err.code || 'E_INTERNAL', message: err.message } };
      }
    } else {
      body = rest[url.pathname];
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
    stream?.end();
    server.closeAllConnections();
    server.close();
    rmSync(root, { recursive: true, force: true });
  });
  await project.safe(() => project.connect());
  await waitFor(
    () => state.ready && !state.busy && recoveryPrompts.length === 1,
    'Recovery prompt did not appear after connecting',
  );
  return {
    host,
    project,
    rpcMethods,
    state: () => state,
    prompt: () => recoveryPrompts[0],
    infoMessages,
    refresh: () => project.safe(() => project.refresh()),
    switchSession: async (id) => {
      host.sessionId = id;
      host.interruption = null;
      await project.safe(() => project.refresh());
      await waitFor(() => project.snapshot?.session_id === id, 'Session did not switch to ' + id);
    },
  };
}

test('interruption prompts once with three choices and discard sends one session.recover', async (t) => {
  const ctx = await open(t);
  const prompt = ctx.prompt();
  assert.equal(prompt.message, '上次任务意外中断，要如何处理？');
  assert.deepEqual(prompt.buttons, ['继续', '重新来', '不用了']);
  await ctx.refresh();
  await ctx.refresh();
  await delay(80);
  assert.equal(recoveryPrompts.length, 1, 'repeated refresh must not open another dialog');

  prompt.resolve('不用了');
  await waitFor(() => ctx.host.recoverCalls.length === 1, 'discard RPC was not sent');
  await ctx.refresh();
  assert.equal(ctx.host.recoverCalls.length, 1);
  assert.equal(ctx.host.promptCalls, 0);
  const params = ctx.host.recoverCalls[0];
  assert.equal(params.action, 'discard');
  assert.equal(params.session_id, 's1');
  assert.equal(params.expected_last_message, 'msg-a1');
  assert.equal(params.expected_focus_epoch, 3);
  assert.equal(typeof params.idempotency_key, 'string');
  assert.ok(params.idempotency_key.length > 0);
});

test('continue choice only calls session.recover continue and never session.prompt', async (t) => {
  const ctx = await open(t);
  ctx.prompt().resolve('继续');
  await waitFor(() => ctx.host.recoverCalls.length === 1, 'continue RPC was not sent');
  await delay(80);
  assert.equal(ctx.host.recoverCalls.length, 1);
  assert.equal(ctx.host.recoverCalls[0].action, 'continue');
  assert.equal(ctx.host.recoverCalls[0].expected_last_message, 'msg-a1');
  assert.equal(ctx.host.promptCalls, 0);
  assert.ok(!ctx.rpcMethods.includes('session.prompt'));
});

test('restart choice puts returned draft in unsent input without sending or extra recover', async (t) => {
  const ctx = await open(t);
  ctx.prompt().resolve('重新来');
  await waitFor(() => ctx.state().unsent?.text === original, 'Draft was not handed back to the input');
  assert.equal(ctx.host.recoverCalls.length, 1);
  assert.equal(ctx.host.recoverCalls[0].action, 'restart');
  await delay(80);
  assert.equal(ctx.state().unsent.text, original);
  assert.equal(ctx.host.promptCalls, 0);
  assert.equal(ctx.host.recoverCalls.length, 1);
});

test('stale dialog after switching to s2 sends zero session.recover for both discard and continue', async (t) => {
  for (const choice of ['不用了', '继续']) {
    const ctx = await open(t);
    await ctx.switchSession('s2');
    assert.equal(ctx.project.snapshot.session_id, 's2');
    ctx.prompt().resolve(choice);
    await delay(80);
    assert.equal(ctx.host.recoverCalls.length, 0, `${choice} on old session must not send recover`);
    assert.equal(ctx.host.promptCalls, 0);
    await ctx.project.close();
  }
});

test('E_CONFLICT and E_SESSION_BUSY run session.recover once, refresh and ask user to recheck', async (t) => {
  for (const code of ['E_CONFLICT', 'E_SESSION_BUSY']) {
    const ctx = await open(t, { recoverError: code });
    const snapshotsBefore = ctx.host.snapshots;
    ctx.prompt().resolve('不用了');
    await waitFor(() => infoMessages.some((m) => m.includes('重新核对')), 'Recheck notice was not shown');
    await delay(80);
    assert.equal(ctx.host.recoverCalls.length, 1, 'must not blindly retry recover RPC');
    assert.ok(ctx.host.snapshots > snapshotsBefore, 'snapshot refresh was not completed');
    assert.match(ctx.state().error, /重新核对/);
    assert.equal(ctx.host.promptCalls, 0);
    await ctx.project.close();
  }
});
