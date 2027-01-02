import assert from 'node:assert/strict';
import { once } from 'node:events';
import { mkdtempSync, realpathSync, rmSync } from 'node:fs';
import { createServer } from 'node:http';
import Module, { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { startHostStream, waitFor } from './fixture.mjs';

// 真实扩展 Host + Project 代码，对端是脚本化的 HTTP Host。
// 只替换 vscode 窗口 API 和原生 sidecar 桥接，覆盖多对话、切换、持久化和冲突保护。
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
const nothing = () =>
  new Proxy(function () {}, { get: (_, key) => editorValue(key), apply: nothing, set: () => true });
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
  window: partial({
    visibleTextEditors: [],
    showInformationMessage: () => Promise.resolve(undefined),
    showWarningMessage: () => Promise.resolve(undefined),
    showQuickPick: () => Promise.resolve(undefined),
  }),
});
const load = Module._load;
Module._load = function (name, ...rest) {
  if (name === 'vscode') return vscode;
  if (String(name).endsWith('desktop.node')) return { DesktopHost: Sidecar, Foreground };
  return load.call(this, name, ...rest);
};
const { Project } = createRequire(import.meta.url)('../extension/out/project.js');

function memoryState() {
  const data = new Map();
  return {
    data,
    get: (key) => data.get(key),
    update: async (key, value) => {
      if (value === undefined) data.delete(key);
      else data.set(key, value);
    },
  };
}

function entry(id, role, text) {
  return { entry_id: id, message: { role, content: text, timestamp: 1000 } };
}

function approval(id, path) {
  return {
    approval_id: id,
    decision_seq: 1,
    status: 'Pending',
    risk: 'medium',
    actions: ['allow_once', 'deny'],
    affected_resources: ['file:' + path],
    args: { path },
    decision_scope: { kind: 'once' },
    payload: { truncated: false },
  };
}

async function harness(t, options = {}) {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'kiana-tabs-')));
  const workspaceState = options.workspaceState ?? memoryState();
  const hostData = {
    current: options.current ?? 's1',
    seq: 0,
    nextId: 2,
    sessions: new Map(),
    events: [],
    reviewFiles: [],
    reviewTurns: 0,
    newCalls: 0,
    switchCalls: [],
    forkCalls: [],
    nameCalls: [],
    compactCalls: [],
    promptCalls: [],
    subscribeCalls: [],
    streams: new Set(),
    beforeSnapshot: undefined,
    beforePrompt: undefined,
    beforeSwitch: undefined,
    beforeHistory: undefined,
    beforeApproval: undefined,
  };
  const addSession = (id, extra = {}) => {
    const match = /^s(\d+)$/.exec(id);
    if (match) hostData.nextId = Math.max(hostData.nextId, Number(match[1]) + 1);
    const now = extra.now ?? Date.now();
    const session = {
      id,
      name: extra.name,
      createdAt: extra.createdAt ?? now,
      updatedAt: extra.updatedAt ?? now,
      messages: extra.messages ?? [],
      approvals: extra.approvals ?? [],
      contextUsage: extra.contextUsage,
      locked: extra.locked === true,
      turn: null,
    };
    hostData.sessions.set(id, session);
    return session;
  };
  addSession('s1', options.s1 ?? {});
  for (const seed of options.sessions ?? []) addSession(seed.id, seed);

  const currentSession = () => {
    const session = hostData.sessions.get(hostData.current);
    if (!session) throw Object.assign(new Error('no session ' + hostData.current), { code: 'E_NOT_FOUND' });
    return session;
  };
  const view = () => {
    const session = currentSession();
    return {
      session_id: session.id,
      watermark_seq: hostData.seq,
      incomplete: false,
      active_turn: session.turn,
      approvals: session.approvals.map((item) => ({
        status: item.status,
        binding: { approval_id: item.approval_id },
        decision_seq: item.decision_seq,
      })),
      focus: { resolution: 'none', focus_epoch: 0 },
      interruption: null,
    };
  };
  const rpc = {
    hello: () => ({ protocol: 1 }),
    'foreground.snapshot': async () => {
      if (hostData.beforeSnapshot) await hostData.beforeSnapshot();
      return view();
    },
    'session.planning.get': () => null,
    'config.get': () => ({ values: { editor: [] }, version: 1 }),
    'sessions.messages': async (params) => {
      if (hostData.beforeHistory) await hostData.beforeHistory(params);
      const session = params?.session_id ? hostData.sessions.get(params.session_id) : currentSession();
      if (!session) throw Object.assign(new Error('unknown session'), { code: 'E_NOT_FOUND' });
      return { items: session.messages };
    },
    'sessions.list': () => ({
      items: [...hostData.sessions.values()].map((session) => ({
        session_id: session.id,
        ...(session.name ? { name: session.name } : {}),
        created_at_ms: session.createdAt,
        updated_at_ms: session.updatedAt,
      })),
    }),
    get_session_stats: () => ({
      sessionId: currentSession().id,
      contextUsage: currentSession().contextUsage ?? null,
    }),
    new_session: () => {
      const id = 's' + hostData.nextId++;
      addSession(id);
      hostData.current = id;
      hostData.newCalls++;
      return { cancelled: false };
    },
    switch_session: async (params) => {
      if (hostData.beforeSwitch) await hostData.beforeSwitch(params);
      const target = hostData.sessions.get(params?.sessionPath);
      hostData.switchCalls.push(params?.sessionPath);
      if (!target) throw Object.assign(new Error('unknown session'), { code: 'E_NOT_FOUND' });
      if (target.locked) throw Object.assign(new Error('session busy'), { code: 'E_SESSION_BUSY' });
      hostData.current = target.id;
      return { cancelled: false };
    },
    fork: (params) => {
      const parent = currentSession();
      const index = parent.messages.findIndex((item) => item.entry_id === params?.entryId);
      if (index < 0) throw Object.assign(new Error('unknown entry'), { code: 'E_NOT_FOUND' });
      const copied = parent.messages.slice(0, index + 1);
      const id = 's' + hostData.nextId++;
      addSession(id, { messages: copied.map((item) => ({ ...item })) });
      hostData.current = id;
      hostData.forkCalls.push(params);
      const firstUser = copied.find((item) => item.message?.role === 'user');
      return { text: firstUser?.message?.content ?? '', cancelled: false };
    },
    set_session_name: (params) => {
      currentSession().name = params?.name;
      hostData.nameCalls.push(params?.name);
      return {};
    },
    'session.compact': (params) => {
      hostData.compactCalls.push(params);
      currentSession().contextUsage = { tokens: 200, context_window: 1000, percent: 20 };
      return { summary: '压缩完成' };
    },
    'session.prompt': async (params) => {
      if (hostData.beforePrompt) await hostData.beforePrompt(params);
      const session = hostData.sessions.get(params?.session_id);
      if (!session) throw Object.assign(new Error('unknown session'), { code: 'E_NOT_FOUND' });
      if (session.turn) throw Object.assign(new Error('turn active'), { code: 'E_CONFLICT' });
      hostData.promptCalls.push(params);
      session.messages.push(entry('m' + ++hostData.seq, 'user', params.text));
      session.updatedAt = Date.now();
      session.turn = { turn_id: 'turn-' + hostData.seq, conversation_scope: {} };
      return { turn_id: session.turn.turn_id, accepted_seq: hostData.seq };
    },
    'detail.read': async (params) => {
      if (hostData.beforeApproval) await hostData.beforeApproval(params);
      for (const session of hostData.sessions.values()) {
        const found = session.approvals.find((item) => item.approval_id === params?.id);
        if (found) return { view: { data: found } };
      }
      throw Object.assign(new Error('unknown approval'), { code: 'E_NOT_FOUND' });
    },
  };
  const rest = {
    '/api/v1/spaces': [{ space_id: 'space', root_path: root }],
    '/api/v1/models/active': { configured: true, provider: 'p', model_id: 'm' },
    '/extension/ui/pending': { requests: [] },
    '/events/latest': () => ({ events: hostData.events }),
    '/api/v1/spaces/space/review/start': () => ({ turn: 'r' + ++hostData.reviewTurns }),
    '/api/v1/spaces/space/review/finish': () => ({
      files: hostData.reviewFiles,
      preexisting: {},
      incomplete: false,
      git: true,
    }),
  };
  const server = createServer(async (request, response) => {
    let raw = '';
    for await (const part of request) raw += part;
    const url = new URL(request.url, 'http://local');
    if (url.searchParams.get('stream')) {
      const call = JSON.parse(raw);
      hostData.subscribeCalls.push({
        session_id: call.params?.session_id,
        since: call.params?.since,
      });
      startHostStream(response, hostData.seq);
      hostData.streams.add(response);
      response.on('close', () => hostData.streams.delete(response));
      return;
    }
    let body;
    if (url.pathname === '/rpc') {
      const call = JSON.parse(raw);
      try {
        const handler = rpc[call.method];
        body = { result: handler ? await handler(call.params) : {} };
      } catch (err) {
        body = { error: { code: err.code || 'E_INTERNAL', message: err.message } };
      }
    } else {
      const entryValue = rest[url.pathname];
      body = typeof entryValue === 'function' ? entryValue() : entryValue;
    }
    response.writeHead(body ? 200 : 404, { 'Content-Type': 'application/json' });
    response.end(JSON.stringify(body ?? {}));
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  endpoint = 'http://127.0.0.1:' + server.address().port + '/';

  const projects = [];
  async function openProject() {
    let state = {};
    const restorations = [];
    const panel = {
      context: { asAbsolutePath: () => tmpdir(), workspaceState },
      activity: { render() {} },
      projects: [],
      updateProjects() {},
      view: {
        webview: {
          postMessage: async (message) => {
            if (message.action !== 'state') return;
            if (message.restoreDraftFrom !== undefined)
              restorations.push([message.restoreDraftFrom, message.conversationId]);
            state = { ...state, ...message };
          },
        },
      },
    };
    const project = new Project(panel, root, 'Alpha');
    panel.current = project;
    projects.push(project);
    await project.safe(() => project.connect());
    project.webviewReady();
    return { project, state: () => state, restorations };
  }

  t.after(async () => {
    for (const project of projects) await project.close();
    for (const stream of hostData.streams) stream.end();
    hostData.streams.clear();
    server.closeAllConnections();
    server.close();
    vscode.workspace.textDocuments.length = 0;
    rmSync(root, { recursive: true, force: true });
  });
  return { root, hostData, workspaceState, openProject, addSession };
}

test('新对话不带入上一条对话内容，首次请求只带新对话消息', async (t) => {
  const messages = [];
  for (let i = 0; i < 20; i++) {
    messages.push(entry('h' + i, i % 2 === 0 ? 'user' : 'assistant', '历史消息'.repeat(125)));
  }
  const ctx = await harness(t, { s1: { messages, now: 1000 } });
  const { project, state } = await ctx.openProject();
  await waitFor(
    () => state().ready && state().conversationId === 's1' && state().messages?.length === 20,
    '旧对话历史没有加载',
  );
  const oldTokens = state().messages.reduce((sum, message) => sum + message.text.length, 0);

  await project.receive({ action: 'newConversation' });
  await waitFor(
    () => state().ready && state().conversationId === 's2' && state().messages?.length === 0,
    '新对话没有打开或仍带着旧消息',
  );
  assert.equal(ctx.hostData.newCalls, 1);
  assert.equal(state().conversationTitle, '新对话');
  assert.equal(state().activeConversation, 's2');
  assert.deepEqual(
    state().conversationTabs.map((tab) => tab.id),
    ['s1', 's2'],
  );
  assert.equal(ctx.hostData.sessions.get('s1').messages.length, 20);

  await project.receive({ action: 'send', text: '新话题' });
  await waitFor(() => ctx.hostData.promptCalls.length === 1, '新对话的消息没有发出');
  const call = ctx.hostData.promptCalls[0];
  assert.equal(call.session_id, 's2');
  assert.equal(call.text, '新话题');
  const fresh = ctx.hostData.sessions.get('s2').messages;
  assert.equal(fresh.length, 1);
  const freshTokens = fresh.reduce((sum, item) => sum + String(item.message.content).length, 0);
  assert.ok(freshTokens < oldTokens / 100, '新对话首次请求不应带旧历史');
  assert.equal(ctx.hostData.sessions.get('s1').messages.length, 20);
  await waitFor(
    () => ctx.hostData.subscribeCalls.some((item) => item.session_id === 's2'),
    '切换对话后没有重新订阅新会话',
  );
});

test('切换对话保留各自的审批和待审改动，切回后恢复', async (t) => {
  const ctx = await harness(t, {
    s1: {
      messages: [entry('e1', 'user', '第一条'), entry('e2', 'assistant', '回复')],
      approvals: [approval('a1', 'src/a.ts')],
    },
  });
  const { project, state } = await ctx.openProject();
  await waitFor(
    () => state().ready && state().approvals?.length === 1 && state().messages?.length === 2,
    '旧对话的审批没有加载',
  );
  await project.receive({ action: 'send', text: '改一下 a.ts' });
  await waitFor(() => ctx.hostData.promptCalls.length === 1, '消息没有发出');
  const s1 = ctx.hostData.sessions.get('s1');
  s1.turn = null;
  ctx.hostData.events = [
    {
      type: 'workspace.fs_changed',
      space_id: 'space',
      op: 'edit',
      path: 'src/a.ts',
      seq: 1,
      etag: 'etag-1',
      source: 'agent',
    },
  ];
  ctx.hostData.reviewFiles = [
    {
      path: 'src/a.ts',
      status: 'modified',
      kind: 'text',
      etag: 'etag-1',
      restorable: true,
      preexisting: false,
    },
  ];
  await project.safe(() => project.refresh());
  await waitFor(
    () =>
      state().changes?.some((item) => item.path === 'src/a.ts') &&
      state().reviewTurns?.includes('r1') &&
      state().messages?.length === 3,
    '旧对话的待审改动没有收集',
  );
  assert.equal(state().approvals.length, 1);

  await project.receive({ action: 'newConversation' });
  await waitFor(() => state().conversationId === 's2' && state().ready && !state().busy, '新对话没有打开');
  assert.equal(state().messages.length, 0);
  assert.equal(state().approvals.length, 0);
  assert.equal(state().changes.length, 0);
  assert.deepEqual(state().reviewTurns, []);
  assert.equal(state().conversationTitle, '新对话');

  await project.receive({ action: 'selectConversation', id: 's1' });
  await waitFor(() => state().conversationId === 's1' && state().ready && !state().busy, '没有切回旧对话');
  assert.equal(state().messages.length, 3);
  assert.equal(state().approvals.length, 1);
  assert.deepEqual(
    state().changes.map((item) => item.path),
    ['src/a.ts'],
  );
  assert.deepEqual(state().reviewTurns, ['r1']);
  assert.equal(state().reviewSelected, 'r1');
  assert.deepEqual(
    state().conversationTabs.map((tab) => tab.id),
    ['s1', 's2'],
  );

  await project.receive({ action: 'selectConversation', id: 's2' });
  await waitFor(() => state().conversationId === 's2' && state().ready, '没有切回新对话');
  assert.equal(state().messages.length, 0);
  assert.equal(state().approvals.length, 0);
  assert.equal(state().changes.length, 0);
  assert.deepEqual(state().reviewTurns, []);
});

test('重启后恢复上次打开的标签和活动对话，被占用时回退当前会话', async (t) => {
  const workspaceState = memoryState();
  const ctx = await harness(t, { workspaceState });
  const first = await ctx.openProject();
  await waitFor(() => first.state().ready && first.state().conversationId === 's1', '第一个实例没有连上');
  await first.project.receive({ action: 'newConversation' });
  await waitFor(
    () => first.state().ready && first.state().conversationId === 's2' && !first.state().busy,
    '新对话没有打开',
  );
  assert.equal(first.state().activeConversation, 's2');
  assert.deepEqual(first.restorations, []);
  await first.project.close();

  ctx.hostData.current = 's1';
  const second = await ctx.openProject();
  await waitFor(
    () => second.state().ready && second.state().conversationId === 's2',
    '重启后没有恢复上次的活动标签',
  );
  assert.ok(ctx.hostData.switchCalls.includes('s2'));
  assert.ok(second.restorations.length > 0);
  for (const pair of second.restorations) assert.deepEqual(pair, ['s1', 's2']);
  assert.equal(ctx.hostData.current, 's2');
  assert.equal(second.state().activeConversation, 's2');
  assert.deepEqual(
    second.state().conversationTabs.map((tab) => tab.id),
    ['s1', 's2'],
  );
  await second.project.close();

  // 上次的活动对话在终端里被占用时，回退到 Host 当前会话，标签仍然保留。
  ctx.hostData.current = 's1';
  ctx.hostData.sessions.get('s2').locked = true;
  const third = await ctx.openProject();
  await waitFor(
    () => third.state().ready && third.state().conversationId === 's1',
    '占用时没有回退到当前会话',
  );
  assert.equal(third.state().activeConversation, 's1');
  assert.deepEqual(third.restorations, []);
  assert.deepEqual(
    third.state().conversationTabs.map((tab) => tab.id),
    ['s1', 's2'],
  );
});

test('同一对话被终端占用时切换失败不覆盖当前对话，外部更新能合并', async (t) => {
  const ctx = await harness(t, { s1: { messages: [entry('e1', 'user', '旧问题')] } });
  const { project, state } = await ctx.openProject();
  await waitFor(
    () => state().ready && state().conversationId === 's1' && state().messages?.length === 1,
    '初始对话没有加载',
  );
  await project.receive({ action: 'newConversation' });
  await waitFor(() => state().ready && state().conversationId === 's2' && !state().busy, '新对话没有打开');
  await project.receive({ action: 'send', text: '第二个问题' });
  await waitFor(() => ctx.hostData.promptCalls.length === 1, '新对话消息没有发出');
  ctx.hostData.sessions.get('s2').turn = null;
  await project.safe(() => project.refresh());
  await waitFor(
    () => state().messages?.some((message) => message.text === '第二个问题'),
    '新对话消息没有显示',
  );
  await waitFor(
    () => ctx.hostData.subscribeCalls.some((item) => item.session_id === 's2'),
    '新对话没有重新订阅',
  );

  ctx.hostData.sessions.get('s1').locked = true;
  await project.receive({ action: 'selectConversation', id: 's1' });
  await waitFor(() => (state().error || '').includes('终端或其他窗口'), '占用时没有给出提示');
  assert.equal(state().conversationId, 's2');
  assert.equal(state().activeConversation, 's2');
  assert.deepEqual(
    state().messages.map((message) => message.text),
    ['第二个问题'],
  );
  assert.deepEqual(
    state().conversationTabs.map((tab) => tab.id),
    ['s1', 's2'],
  );
  assert.equal(ctx.hostData.current, 's2');
  assert.deepEqual(
    ctx.hostData.sessions.get('s1').messages.map((item) => item.entry_id),
    ['e1'],
  );

  // 终端在同一个对话里追加消息后，IDE 刷新能合并而不是覆盖已有消息。
  ctx.hostData.sessions.get('s1').locked = false;
  ctx.hostData.sessions.get('s2').messages.push(entry('ext1', 'assistant', '外部写入'));
  ctx.hostData.seq++;
  await project.safe(() => project.refresh());
  await waitFor(
    () => state().messages?.some((message) => message.text === '外部写入'),
    '外部追加的消息没有合并',
  );
  assert.deepEqual(
    state().messages.map((message) => message.text),
    ['第二个问题', '外部写入'],
  );
  assert.equal(ctx.hostData.sessions.get('s2').messages.length, 2);
});

test('重命名、分支、归档、关闭标签、删除、压缩和带摘要开新对话', async (t) => {
  const ctx = await harness(t, {
    s1: { messages: [entry('e1', 'user', '第一条问题'), entry('e2', 'assistant', '回答')] },
  });
  const { project, state } = await ctx.openProject();
  await waitFor(
    () => state().ready && state().conversationId === 's1' && state().messages?.length === 2,
    '初始对话没有加载',
  );
  assert.equal(state().conversationTitle, '第一条问题');

  await project.receive({ action: 'renameConversation', id: 's1', name: '我的对话' });
  await waitFor(() => state().conversationTitle === '我的对话', '重命名没有生效');
  assert.deepEqual(ctx.hostData.nameCalls, ['我的对话']);
  assert.equal(state().conversations.find((item) => item.id === 's1').title, '我的对话');

  await project.receive({ action: 'forkConversation', entry: 'e1' });
  await waitFor(
    () => state().ready && state().conversationId === 's2' && !state().busy,
    '分支没有创建新对话',
  );
  assert.deepEqual(ctx.hostData.forkCalls, [{ entryId: 'e1' }]);
  assert.equal(state().conversationTitle, '第一条问题');
  assert.equal(state().messages.length, 1);
  assert.equal(state().messages[0].text, '第一条问题');
  assert.deepEqual(
    state().conversationTabs.map((tab) => tab.id),
    ['s1', 's2'],
  );
  assert.equal(state().activeConversation, 's2');
  assert.equal(project.store.items.find((item) => item.id === 's2').parentId, 's1');
  assert.equal(ctx.hostData.sessions.get('s1').messages.length, 2);
  assert.equal(ctx.hostData.sessions.get('s1').name, '我的对话');
  assert.equal(project.store.items.find((item) => item.id === 's1').title, '我的对话');

  await project.receive({ action: 'archiveConversation', id: 's1', archived: true });
  await waitFor(
    () => state().conversations?.find((item) => item.id === 's1')?.archived === true,
    '归档没有生效',
  );
  assert.deepEqual(
    state().conversationTabs.map((tab) => tab.id),
    ['s2'],
  );
  await project.receive({ action: 'archiveConversation', id: 's1', archived: false });
  await waitFor(
    () => state().conversations?.find((item) => item.id === 's1')?.archived === false,
    '取消归档没有生效',
  );

  await project.receive({ action: 'selectConversation', id: 's1' });
  await waitFor(() => state().conversationId === 's1' && state().ready, '没有切到旧对话');
  await project.receive({ action: 'closeConversation', id: 's1' });
  await waitFor(
    () => state().conversationId === 's2' && state().activeConversation === 's2',
    '关闭当前标签没有切到相邻标签',
  );
  assert.deepEqual(
    state().conversationTabs.map((tab) => tab.id),
    ['s2'],
  );

  await project.receive({ action: 'deleteConversation', id: 's1' });
  await waitFor(() => !state().conversations?.some((item) => item.id === 's1'), '删除没有从历史里移除');
  assert.ok(ctx.hostData.sessions.has('s1'), '删除只移除历史记录，不删除 Host 会话文件');

  ctx.hostData.sessions.get('s2').messages.push(entry('e3', 'assistant', '补充回答'));
  ctx.hostData.sessions.get('s2').contextUsage = { tokens: 850, context_window: 1000, percent: 85 };
  await project.safe(() => project.refresh());
  await waitFor(
    () => state().contextUsage?.percent === 85 && state().messages?.length === 2,
    '上下文用量没有加载',
  );
  assert.equal(state().contextUsage.contextWindow, 1000);
  await project.receive({ action: 'compactConversation' });
  await waitFor(() => ctx.hostData.compactCalls.length === 1, '压缩没有调用 Host');
  const compact = ctx.hostData.compactCalls[0];
  assert.equal(compact.session_id, 's2');
  assert.equal(compact.expected_focus_epoch, 0);
  assert.equal(typeof compact.idempotency_key, 'string');
  await waitFor(
    () => state().contextUsage?.percent === 20 && state().compacting === false,
    '压缩后上下文用量没有更新',
  );

  await project.receive({ action: 'newConversationWithSummary' });
  await waitFor(
    () => state().conversationId === 's3' && !state().busy && Boolean(state().unsent?.text),
    '带摘要开新对话没有打开',
  );
  assert.ok(state().unsent.text.includes('以下是上一个对话的摘要'));
  assert.ok(state().unsent.text.includes('用户：第一条问题'));
  assert.ok(state().unsent.text.includes('助手：补充回答'));
  assert.ok(!state().unsent.text.includes('用户：改一下 a.ts'));
  assert.ok(state().conversationTitle.startsWith('续：'));
  assert.deepEqual(
    state().conversationTabs.map((tab) => tab.id),
    ['s2', 's3'],
  );
});

test('切走又切回同一标签时，旧排队请求退回原稿，新排队请求只发送一次', async (t) => {
  const ctx = await harness(t);
  const { project, state } = await ctx.openProject();
  await waitFor(() => state().ready, '初始对话未加载');
  const old = { action: 'queue', text: 'old', conversationId: 's1', queueRevision: state().queueRevision };
  await project.receive({ action: 'newConversation' });
  await project.receive({ action: 'selectConversation', id: 's1' });
  assert.notEqual(state().queueRevision, old.queueRevision);
  await project.receive(old);
  assert.equal(state().unsent.text, 'old');
  assert.equal(state().queue.length, 0);
  assert.equal(ctx.hostData.promptCalls.length, 0);
  await project.receive({ ...old, text: 'new', queueRevision: state().queueRevision });
  await waitFor(() => ctx.hostData.promptCalls.length > 0, '当前对话未收到有效排队消息');
  assert.deepEqual(
    ctx.hostData.promptCalls.map(({ session_id, text }) => [session_id, text]),
    [['s1', 'new']],
  );
});

test('新建或分支后只读到原会话时不把旧订阅当成成功', async (t) => {
  const ctx = await harness(t, { s1: { messages: [entry('e1', 'user', 'original')] } });
  const { project, state } = await ctx.openProject();
  await waitFor(() => state().ready, '初始对话未加载');
  for (const action of ['newConversation', 'forkConversation']) {
    const subscriptions = ctx.hostData.subscribeCalls.length;
    ctx.hostData.beforeSnapshot = () => {
      ctx.hostData.current = 's1';
      ctx.hostData.beforeSnapshot = undefined;
    };
    await project.receive({ action, entry: 'e1' });
    assert.equal(ctx.hostData.subscribeCalls.length, subscriptions);
    assert.equal(state().ready, false);
    assert.match(state().error, /无法确认/);
    await project.receive({ action: 'send', text: 'must-wait', mode: 'agent', conversationId: 's1' });
    assert.equal(ctx.hostData.promptCalls.length, 0);
    await waitFor(() => state().ready && state().conversationId === 's1', '未恢复原会话');
  }
  assert.equal(ctx.hostData.newCalls, 1);
  assert.equal(ctx.hostData.forkCalls.length, 1);
});

test('重订阅完成前暂停发送，切走项目后不向另一个面板发布', async (t) => {
  const ctx = await harness(t);
  const { project, state } = await ctx.openProject();
  await waitFor(() => state().ready, '初始对话没有加载');
  let release;
  const blocked = new Promise((resolve) => {
    release = resolve;
  });
  let waiting = false;
  ctx.hostData.beforeHistory = async ({ session_id }) => {
    if (session_id !== 's2' || ctx.hostData.subscribeCalls.at(-1)?.session_id !== 's2') return;
    waiting = true;
    await blocked;
  };
  const queued = {
    action: 'queue',
    text: 'only-s1',
    conversationId: 's1',
    queueRevision: state().queueRevision,
  };
  const switching = project.receive({ action: 'newConversation' });
  try {
    await waitFor(() => waiting, '新订阅没有读取目标对话');
    assert.equal(project.host.ready, false);
    assert.equal(state().ready, false);
    await project.receive({ action: 'send', text: 'must-wait', mode: 'agent', conversationId: 's2' });
    assert.equal(ctx.hostData.promptCalls.length, 0);
    await project.receive(queued);
    assert.equal(project.states.get('s1').unsent.text, 'only-s1');
    assert.equal(project.queueState().length, 0);
    const other = await harness(t);
    const next = await other.openProject();
    await waitFor(() => next.state().ready, '另一个项目未就绪');
    project.panel.current = next.project;
    project.panel.view = next.project.panel.view;
    release();
    await switching;
    assert.equal(project.host.ready, true);
    assert.equal(project.snapshot.session_id, 's2');
    assert.equal(next.state().conversationId, 's1');
    assert.equal(next.state().scope, next.project.scope);
    assert.equal(other.hostData.promptCalls.length, 0);
    assert.equal(ctx.hostData.newCalls, 1);
  } finally {
    release();
  }
});

test('关闭当前标签遇到占用时保留原会话，解除占用后才关闭', async (t) => {
  const ctx = await harness(t, { s1: { name: '同名', messages: [entry('e1', 'user', 'first-only')] } });
  const { project, state } = await ctx.openProject();
  await waitFor(() => state().ready && state().conversationId === 's1', '初始对话没有加载');
  await project.receive({ action: 'newConversation' });
  await waitFor(() => state().ready && state().conversationId === 's2', '新对话没有加载');
  await project.receive({ action: 'renameConversation', id: 's2', name: '同名' });
  ctx.hostData.sessions.get('s1').locked = true;
  await project.receive({ action: 'closeConversation', id: 's2' });
  assert.equal(state().conversationId, 's2');
  assert.equal(state().activeConversation, 's2');
  assert.equal(ctx.hostData.current, 's2');
  assert.deepEqual(
    state().conversationTabs.map((tab) => tab.id),
    ['s1', 's2'],
  );
  await project.receive({ action: 'send', text: 'second-only' });
  assert.equal(ctx.hostData.promptCalls.at(-1).session_id, 's2');
  ctx.hostData.sessions.get('s2').turn = null;
  await project.safe(() => project.refresh());
  ctx.hostData.sessions.get('s1').locked = false;
  await project.receive({ action: 'closeConversation', id: 's2' });
  assert.equal(state().conversationId, 's1');
  assert.equal(state().activeConversation, 's1');
  assert.equal(ctx.hostData.current, 's1');
  assert.deepEqual(
    state().conversationTabs.map((tab) => tab.id),
    ['s1'],
  );
});

test('发送等待快照时切换，原文退回原会话而不会发到新会话', async (t) => {
  const ctx = await harness(t);
  const { project, state } = await ctx.openProject();
  await waitFor(() => state().ready && state().conversationId === 's1', '初始会话未加载');
  await project.receive({ action: 'newConversation' });
  await project.receive({ action: 'selectConversation', id: 's1' });
  let release;
  let entered;
  const blocked = new Promise((resolve) => {
    release = resolve;
  });
  const started = new Promise((resolve) => {
    entered = resolve;
  });
  ctx.hostData.beforeSnapshot = async () => {
    ctx.hostData.beforeSnapshot = undefined;
    entered();
    await blocked;
  };
  const send = project.receive({ action: 'send', text: 'only-a', mode: 'agent', conversationId: 's1' });
  await started;
  await project.receive({ action: 'selectConversation', id: 's2' });
  release();
  await send;
  assert.equal(ctx.hostData.promptCalls.length, 0);
  assert.equal(state().conversationId, 's2');
  assert.notEqual(state().unsent?.text, 'only-a');
  await project.receive({ action: 'selectConversation', id: 's1' });
  assert.equal(state().unsent?.text, 'only-a');
});

test('发送已指向原会话后切换，拒绝时原文只退回原会话', async (t) => {
  const ctx = await harness(t);
  const { project, state } = await ctx.openProject();
  await waitFor(() => state().ready && state().conversationId === 's1', '初始会话未加载');
  await project.receive({ action: 'newConversation' });
  await project.receive({ action: 'selectConversation', id: 's1' });
  let release;
  let entered;
  const blocked = new Promise((resolve) => {
    release = resolve;
  });
  const started = new Promise((resolve) => {
    entered = resolve;
  });
  ctx.hostData.beforePrompt = async (params) => {
    assert.equal(params.session_id, 's1');
    entered();
    await blocked;
    throw Object.assign(new Error('conflict'), { code: 'E_CONFLICT' });
  };
  const send = project.receive({ action: 'send', text: 'only-a', mode: 'agent', conversationId: 's1' });
  await started;
  await project.receive({ action: 'selectConversation', id: 's2' });
  release();
  await send;
  assert.equal(state().conversationId, 's2');
  assert.notEqual(state().unsent?.text, 'only-a');
  await project.receive({ action: 'selectConversation', id: 's1' });
  assert.equal(state().unsent?.text, 'only-a');
  assert.equal(ctx.hostData.sessions.get('s2').messages.length, 0);
});

test('发送请求已指向原会话后切换，延迟成功仍只写入原会话', async (t) => {
  const ctx = await harness(t);
  const { project, state } = await ctx.openProject();
  await waitFor(() => state().ready && state().conversationId === 's1', '初始会话未加载');
  await project.receive({ action: 'newConversation' });
  await project.receive({ action: 'selectConversation', id: 's1' });
  let release;
  let entered;
  const blocked = new Promise((resolve) => {
    release = resolve;
  });
  const started = new Promise((resolve) => {
    entered = resolve;
  });
  ctx.hostData.beforePrompt = async (params) => {
    assert.equal(params.session_id, 's1');
    entered();
    await blocked;
  };
  const send = project.receive({ action: 'send', text: 'only-a', mode: 'agent', conversationId: 's1' });
  await started;
  await project.receive({ action: 'selectConversation', id: 's2' });
  release();
  await send;
  assert.equal(state().conversationId, 's2');
  assert.equal(ctx.hostData.sessions.get('s1').messages.at(-1).message.content, 'only-a');
  assert.equal(ctx.hostData.sessions.get('s2').messages.length, 0);
  assert.notEqual(state().unsent?.text, 'only-a');
});

test('关闭正在切换的标签时忽略交错操作，切换结束后标签和 Host 一致', async (t) => {
  const ctx = await harness(t);
  const { project, state } = await ctx.openProject();
  await waitFor(() => state().ready && state().conversationId === 's1', '初始会话未加载');
  await project.receive({ action: 'newConversation' });
  let release;
  let entered;
  const blocked = new Promise((resolve) => {
    release = resolve;
  });
  const started = new Promise((resolve) => {
    entered = resolve;
  });
  ctx.hostData.beforeSwitch = async () => {
    entered();
    await blocked;
  };
  const closing = project.receive({ action: 'closeConversation', id: 's2' });
  await started;
  await project.receive({ action: 'selectConversation', id: 's2' });
  await project.receive({ action: 'closeConversation', id: 's1' });
  await project.receive({ action: 'newConversation' });
  release();
  await closing;
  assert.equal(ctx.hostData.current, 's1');
  assert.equal(state().conversationId, 's1');
  assert.equal(state().activeConversation, 's1');
  assert.deepEqual(
    state().conversationTabs.map((tab) => tab.id),
    ['s1'],
  );
  assert.equal(ctx.hostData.newCalls, 1);
});

test('切换成功但读取历史失败时不关闭原标签', async (t) => {
  const ctx = await harness(t);
  const { project, state } = await ctx.openProject();
  await waitFor(() => state().ready && state().conversationId === 's1', '初始会话未加载');
  await project.receive({ action: 'newConversation' });
  ctx.hostData.beforeHistory = () => {
    ctx.hostData.beforeHistory = undefined;
    throw Object.assign(new Error('history unavailable'), { code: 'E_INTERNAL' });
  };
  await project.receive({ action: 'closeConversation', id: 's2' });
  assert.equal(ctx.hostData.current, 's1');
  assert.equal(state().ready, false);
  assert.deepEqual(
    state().conversationTabs.map((tab) => tab.id),
    ['s1', 's2'],
  );
  await waitFor(() => state().ready && state().conversationId === 's1', '未重新确认 Host 会话');
  assert.deepEqual(
    state().conversationTabs.map((tab) => tab.id),
    ['s1', 's2'],
  );
});

test('启动恢复切换后读取失败时暂停操作并重新确认 Host 会话', async (t) => {
  const ctx = await harness(t, { workspaceState: memoryState() });
  const first = await ctx.openProject();
  await waitFor(() => first.state().ready && first.state().conversationId === 's1', '初始会话未加载');
  await first.project.receive({ action: 'newConversation' });
  await first.project.close();
  ctx.hostData.current = 's1';
  let release;
  const retry = new Promise((resolve) => {
    release = resolve;
  });
  let attempts = 0;
  ctx.hostData.beforeHistory = async (params) => {
    if (params.session_id !== 's2') return;
    if (++attempts === 1) throw Object.assign(new Error('history unavailable'), { code: 'E_INTERNAL' });
    await retry;
  };
  const second = await ctx.openProject();
  await waitFor(() => attempts > 0 && second.state().ready === false, '未暂停不确定的会话');
  assert.equal(ctx.hostData.current, 's2');
  await second.project.receive({ action: 'send', text: 'must-wait', mode: 'agent', conversationId: 's1' });
  assert.equal(ctx.hostData.promptCalls.length, 0);
  release();
  await waitFor(
    () => second.state().ready && second.state().conversationId === 's2',
    '未重新确认 Host 会话',
  );
  assert.equal(second.state().activeConversation, 's2');
});

test('目标忙时关闭带审批的当前标签，审批和当前会话仍在原处', async (t) => {
  const ctx = await harness(t);
  const { project, state } = await ctx.openProject();
  await waitFor(() => state().ready && state().conversationId === 's1', '初始会话未加载');
  await project.receive({ action: 'newConversation' });
  ctx.hostData.sessions.get('s2').approvals.push(approval('a2', 'src/a.ts'));
  await project.safe(() => project.refresh());
  await waitFor(() => state().approvals?.some((item) => item.id === 'a2'), '审批未显示');
  ctx.hostData.sessions.get('s1').locked = true;
  await project.receive({ action: 'closeConversation', id: 's2' });
  assert.equal(ctx.hostData.current, 's2');
  assert.equal(state().activeConversation, 's2');
  assert.equal(state().conversationId, 's2');
  assert.ok(state().approvals.some((item) => item.id === 'a2'));
  assert.deepEqual(
    state().conversationTabs.map((tab) => tab.id),
    ['s1', 's2'],
  );
});

test('切换成功后审批读取失败时保留原标签并等待重新确认', async (t) => {
  const ctx = await harness(t, { s1: { approvals: [approval('a1', 'src/a.ts')] } });
  const { project, state } = await ctx.openProject();
  await waitFor(() => state().ready && state().conversationId === 's1', '初始会话未加载');
  await project.receive({ action: 'newConversation' });
  ctx.hostData.beforeApproval = () => {
    ctx.hostData.beforeApproval = undefined;
    throw Object.assign(new Error('approval unavailable'), { code: 'E_INTERNAL' });
  };
  await project.receive({ action: 'closeConversation', id: 's2' });
  assert.equal(ctx.hostData.current, 's1');
  assert.equal(state().ready, false);
  assert.deepEqual(
    state().conversationTabs.map((tab) => tab.id),
    ['s1', 's2'],
  );
  await waitFor(() => state().ready && state().conversationId === 's1', '未重新确认 Host 会话');
});
