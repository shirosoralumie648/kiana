import assert from 'node:assert/strict';
import { once } from 'node:events';
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import Module, { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { startHostStream, waitFor } from './fixture.mjs';

const require = createRequire(import.meta.url);
const {
  composePrompt,
  isSensitivePath,
  validRefPath,
  selectionToken,
  selectionIncluded,
  parseTags,
} = require('../extension/out/composer.js');

// --- pure composer logic: no vscode, no Host ---

test('a selection tag expands to its exact lines and its token', () => {
  const result = composePrompt(
    '看看',
    [{ id: 's1', kind: 'selection', label: 'note.txt:2-3', path: 'note.txt', start: 2, end: 3 }],
    () => 'alpha\nbeta\ngamma\n',
  );
  assert.deepEqual(result, {
    ok: true,
    text: '看看\n@note.txt:2-3\n\n--- @note.txt:2-3 ---\nbeta\ngamma\n--- 引用结束 ---',
    attachments: [],
  });
});

test('a token already typed in the text is not appended twice', () => {
  const result = composePrompt(
    '看看 @note.txt:2-3',
    [{ id: 's1', kind: 'selection', label: 'note.txt:2-3', path: 'note.txt', start: 2, end: 3 }],
    () => 'alpha\nbeta\ngamma\n',
  );
  assert.equal(result.ok, true);
  assert.equal(result.text, '看看 @note.txt:2-3\n\n--- @note.txt:2-3 ---\nbeta\ngamma\n--- 引用结束 ---');
});

test('a selection larger than 32 KiB is refused per slice and in total', () => {
  const one = composePrompt(
    '看看',
    [{ id: 's1', kind: 'selection', label: 'big.txt:2-2', path: 'big.txt', start: 2, end: 2 }],
    () => 'head\n' + 'x'.repeat(40000) + '\n',
  );
  assert.equal(one.ok, false);
  assert.equal(one.error, '每次最多引用 32 KiB，请缩小选区。');

  const content = 'a'.repeat(20000) + '\n' + 'b'.repeat(20000) + '\n';
  const two = composePrompt(
    '看看',
    [
      { id: 's1', kind: 'selection', label: 'big.txt:1-1', path: 'big.txt', start: 1, end: 1 },
      { id: 's2', kind: 'selection', label: 'big.txt:2-2', path: 'big.txt', start: 2, end: 2 },
    ],
    () => content,
  );
  assert.equal(two.ok, false);
  assert.equal(two.error, '本条消息最多附带 32 KiB 代码。');
});

test('a selection tag rejects missing files, bad ranges, bad paths and control characters', () => {
  const tag = { id: 's1', kind: 'selection', label: 'x:1-1', path: 'note.txt', start: 1, end: 1 };
  assert.deepEqual(
    composePrompt('看看', [tag], () => undefined),
    {
      ok: false,
      error: '找不到引用的文件：note.txt',
    },
  );
  assert.equal(composePrompt('看看', [{ ...tag, start: 0 }], () => 'a\n').error, '请选择有效行号。');
  assert.equal(composePrompt('看看', [{ ...tag, end: 9 }], () => 'a\n').error, '请选择有效行号。');
  assert.equal(
    composePrompt('看看', [{ ...tag, path: '../x' }], () => 'a\n').error,
    '仅可引用项目内的普通文件。',
  );
  assert.equal(
    composePrompt('看看', [{ ...tag, start: 2, end: 2 }], () => 'ok\nbad\u0001line\n').error,
    '选区包含无法安全显示的控制字符。',
  );
});

test('too many references or a too-long message is refused before sending', () => {
  const tags = Array.from({ length: 33 }, (_, i) => ({
    id: 'f' + i,
    kind: 'file',
    label: 'a.txt',
    path: 'a.txt',
  }));
  assert.equal(composePrompt('看看', tags, () => '').error, '待发引用已满，请先发送或移除部分引用。');
  assert.equal(composePrompt('x'.repeat(32001), [], () => '').error, '消息太长，最多 32000 字。');
});

test('too many images and a file tag outside the project are refused before sending', () => {
  const image = (i) => ({
    id: 'i' + i,
    kind: 'image',
    label: 'p' + i + '.png',
    mediaType: 'image/png',
    dataUrl: 'data:image/png;base64,AAAA',
  });
  const eight = Array.from({ length: 8 }, (_, i) => image(i));
  assert.equal(composePrompt('看', eight, () => '').ok, true);
  assert.equal(
    composePrompt('看', [...eight, image(8)], () => '').error,
    '一条消息最多附带 8 张图片，请先移除部分图片。',
  );
  assert.equal(
    composePrompt('看看', [{ id: 'f1', kind: 'file', label: 'x', path: '../x' }], () => '').error,
    '仅可引用项目内的普通文件。',
  );
});

test('a file tag adds its token once', () => {
  const result = composePrompt(
    '看看',
    [{ id: 'f1', kind: 'file', label: 'note.txt', path: 'note.txt' }],
    () => '',
  );
  assert.equal(result.ok, true);
  assert.equal(result.text, '看看\n@note.txt');
  assert.deepEqual(result.attachments, []);
});

test('an image tag becomes a prompt attachment with the data URL and media type', () => {
  const dataUrl = 'data:image/png;base64,AAAA';
  const result = composePrompt(
    '看这个',
    [{ id: 'i1', kind: 'image', label: 'pic.png', mediaType: 'image/png', dataUrl }],
    () => '',
  );
  assert.deepEqual(result, {
    ok: true,
    text: '看这个',
    attachments: [{ attachment_ref: dataUrl, media_type: 'image/png' }],
  });
});

test('an image tag is validated for type, metadata, base64 shape and size', () => {
  const tag = (mediaType, dataUrl) => ({
    id: 'i1',
    kind: 'image',
    label: 'pic',
    mediaType,
    dataUrl,
  });
  assert.equal(
    composePrompt('x', [tag('application/pdf', 'data:application/pdf;base64,AAAA')], () => '').error,
    '图片类型不支持。',
  );
  assert.equal(
    composePrompt('x', [tag('image/png', 'data:image/jpeg;base64,AAAA')], () => '').error,
    '图片数据与类型不一致。',
  );
  assert.equal(
    composePrompt('x', [tag('image/png', 'data:image/png;base64,AAA')], () => '').error,
    '图片数据无效。',
  );
  const huge = 'data:image/png;base64,' + 'A'.repeat(6291460);
  assert.equal(
    composePrompt('x', [tag('image/png', huge)], () => '').error,
    '图片太大，单张最多约 4.5 MiB。',
  );
});

test('reference paths stay inside the project and skip generated directories', () => {
  assert.equal(validRefPath('src/main.ts'), true);
  assert.equal(validRefPath('note.txt'), true);
  for (const path of [
    '',
    '/etc/passwd',
    '~/x',
    'a\\b',
    'a:b',
    'a"b',
    'node_modules/x',
    'a/../b',
    '.git/config',
    'target/x',
    'a\u0001b',
  ])
    assert.equal(validRefPath(path), false, path);
});

test('sensitive file names are recognised without flagging ordinary files', () => {
  for (const path of [
    '.env',
    'config/.env.local',
    'keys/server.pem',
    'id_rsa',
    '.ssh/config',
    'aws/credentials',
  ])
    assert.equal(isSensitivePath(path), true, path);
  for (const path of ['src/main.ts', 'docs/notes.md', '.env.example', 'README.md'])
    assert.equal(isSensitivePath(path), false, path);
});

test('parseTags keeps only whitelisted fields of known kinds', () => {
  assert.deepEqual(
    parseTags([
      { id: 'a', kind: 'file', label: 'x', path: 'x.txt', junk: true },
      { id: 'b', kind: 'nope', label: 'y' },
      { id: 'c', kind: 'image', label: 'p', mediaType: 'image/png', dataUrl: 'data:image/png;base64,AAAA' },
    ]),
    [
      { id: 'a', kind: 'file', label: 'x', path: 'x.txt' },
      { id: 'c', kind: 'image', label: 'p', mediaType: 'image/png', dataUrl: 'data:image/png;base64,AAAA' },
    ],
  );
  assert.deepEqual(parseTags('nope'), []);
});

test('a token with whitespace is quoted and only matches on token boundaries', () => {
  assert.equal(selectionToken('a.txt', 1, 2), '@a.txt:1-2');
  assert.equal(selectionToken('my file.txt', 1, 2), '"@my file.txt:1-2"');
  assert.equal(selectionIncluded('看看 @a.txt:1-2', '@a.txt:1-2'), true);
  assert.equal(selectionIncluded('看看@a.txt:1-2', '@a.txt:1-2'), false);
  assert.equal(selectionIncluded('看看 @a.txt:1-2。', '@a.txt:1-2'), true);
});

// --- the real extension code with a scripted Host ---

let activeEditor;
let workspaceFiles = [];
let workspaceSymbols = [];
let diagnostics = [];
let warningCalls = 0;
let infoCalls = 0;
let findFilesCalls = 0;
let workspaceFolderHandlers = [];
let fileCreated;
let modelsCalls = 0;
let modelsFailures = 0;

class CancellationTokenSource {
  constructor() {
    this.token = { isCancellationRequested: false };
  }
  cancel() {
    this.token.isCancellationRequested = true;
  }
  dispose() {}
}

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
  CancellationTokenSource,
  Uri: { file: uri, joinPath: (base, ...parts) => uri(join(base.fsPath, ...parts)) },
  workspace: partial({
    isTrusted: true,
    textDocuments: [],
    findFiles: async () => {
      findFilesCalls += 1;
      return workspaceFiles;
    },
    onDidChangeWorkspaceFolders: (handler) => {
      workspaceFolderHandlers.push(handler);
      return { dispose() {} };
    },
    createFileSystemWatcher: () => ({
      onDidCreate: (handler) => {
        fileCreated = handler;
        return { dispose() {} };
      },
      onDidDelete: () => ({ dispose() {} }),
      dispose() {},
    }),
  }),
  window: partial({
    visibleTextEditors: [],
    get activeTextEditor() {
      return activeEditor;
    },
    showWarningMessage: async () => {
      warningCalls += 1;
      return undefined;
    },
    showInformationMessage: async () => {
      infoCalls += 1;
      return undefined;
    },
  }),
  commands: partial({ executeCommand: async () => workspaceSymbols }),
  languages: partial({ getDiagnostics: () => diagnostics }),
});
const load = Module._load;
Module._load = function (name, ...rest) {
  if (name === 'vscode') return vscode;
  if (String(name).endsWith('desktop.node')) return { DesktopHost: Sidecar, Foreground };
  return load.call(this, name, ...rest);
};
let endpoint;
const { Project } = createRequire(import.meta.url)('../extension/out/project.js');

const catalog = {
  providers: [{ id: 'fixture', label: 'fixture', configured: true }],
  models: [
    {
      provider: 'fixture',
      id: 'local-chat',
      displayName: 'Local Chat',
      api: 'openai-completions',
      modelType: 'chat',
      configured: true,
      reasoning: false,
    },
    {
      provider: 'fixture',
      id: 'local-vision',
      displayName: 'Local Vision',
      api: 'openai-completions',
      modelType: 'chat',
      configured: true,
      reasoning: false,
    },
    {
      provider: 'fixture',
      id: 'hidden',
      displayName: 'Hidden',
      api: 'openai-completions',
      modelType: 'chat',
      configured: false,
      reasoning: false,
    },
    {
      provider: 'fixture',
      id: 'embed',
      displayName: 'Embed',
      api: 'openai-completions',
      modelType: 'embedding',
      configured: true,
      reasoning: false,
    },
  ],
};

async function open(t, options = {}) {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'kiana-composer-')));
  writeFileSync(join(root, 'note.txt'), 'alpha\nbeta\ngamma\n');
  activeEditor = undefined;
  workspaceFiles = [];
  workspaceSymbols = [];
  diagnostics = [];
  warningCalls = 0;
  infoCalls = 0;
  findFilesCalls = 0;
  workspaceFolderHandlers = [];
  modelsCalls = 0;
  modelsFailures = options.modelsFailures ?? 0;

  const host = {
    seq: 0,
    turn: undefined,
    interruption: undefined,
    approvals: [],
    history: [],
    prompts: [],
    promptCalls: [],
    steerCalls: [],
    interruptCalls: [],
    modelSetCalls: [],
    modelGetCalls: 0,
    activePut: 0,
    activeBodies: [],
    steerMode: 'ok',
    currentModel: options.noModel
      ? null
      : {
          provider: 'fixture',
          id: 'local-chat',
          name: 'Local Chat',
          input: options.imageModel ? ['text', 'image'] : ['text'],
        },
    visionModels: [],
    planning: undefined,
    planningCalls: [],
    run: () => host.emit('run.started'),
  };
  let stream;
  const view = () => ({
    session_id: 's1',
    watermark_seq: host.seq,
    active_turn: host.turn,
    approvals: host.approvals.map((id) => ({ status: 'Pending', binding: { approval_id: id } })),
    focus: { resolution: 'none', focus_epoch: 0 },
    ...(host.interruption ? { interruption: host.interruption } : {}),
    ...(host.planning ? { planning: host.planning } : {}),
  });
  host.emit = (type, payload = {}) => {
    const frame = { kind: 'event', type, seq: ++host.seq, payload };
    stream?.write('data: ' + JSON.stringify(frame) + '\n\n');
  };
  const rpc = {
    hello: () => ({ protocol: 1 }),
    'foreground.snapshot': view,
    'session.planning.get': () => host.planning ?? null,
    'session.planning.update': (params) => {
      host.planningCalls.push(params);
      const mode =
        params.action === 'enter' ? 'plan' : params.action === 'leave' ? 'normal' : host.planning.mode;
      host.planning = { ...host.planning, mode, revision: host.planning.revision + 1 };
      return host.planning;
    },
    'config.get': () => ({ values: { editor: [] }, version: 1 }),
    'sessions.messages': () => ({ items: host.history }),
    'sessions.list': () => ({ items: [] }),
    get_session_stats: () => ({}),
    'session.prompt': (params) => {
      host.promptCalls.push(params);
      host.prompts.push(params.text);
      host.turn = { turn_id: 't1', conversation_scope: { conversation_id: 'c1' } };
      host.emit('run.accepted');
      const accepted_seq = host.seq;
      setImmediate(() => host.run());
      return { turn_id: 't1', accepted_seq };
    },
    steer: (params) => {
      host.steerCalls.push(params);
      if (host.steerMode === 'conflict')
        return { __error: { code: 'E_CONFLICT', data: { reason: '这一轮已经结束' } } };
      return { accepted: true, queued: false, anchors: [] };
    },
    'session.interrupt': (params) => {
      host.interruptCalls.push(params);
      return {};
    },
    'session.model.get': () => {
      host.modelGetCalls += 1;
      return { model: host.currentModel, visionModels: host.visionModels };
    },
    'session.model.set': (params) => {
      host.modelSetCalls.push(params);
      const previous = host.currentModel;
      const next =
        params.id === 'local-vision'
          ? { provider: params.provider, id: params.id, name: 'Local Vision', input: ['text', 'image'] }
          : { provider: params.provider, id: params.id, name: 'Local Chat', input: ['text'] };
      host.currentModel = next;
      return { model: next, previous: { provider: previous.provider, id: previous.id } };
    },
  };
  const rest = {
    '/api/v1/spaces': [{ space_id: 'space', root_path: root }],
    '/api/v1/models/active': options.noModel
      ? { configured: false }
      : { configured: true, provider: 'p', model_id: 'm' },
    '/api/v1/models': catalog,
    '/events/latest': { events: [] },
    '/extension/ui/pending': { requests: [] },
    '/api/v1/spaces/space/review/start': { turn: 'r1' },
    '/api/v1/spaces/space/review/finish': { files: [], preexisting: {}, incomplete: false, git: true },
    '/api/v1/spaces/space/git/status': { changelists: [{ files: [{ path: 'note.txt' }] }] },
  };
  const server = createServer(async (request, response) => {
    let raw = '';
    for await (const part of request) raw += part;
    const url = new URL(request.url, 'http://local');
    if (url.searchParams.get('stream')) {
      startHostStream(response, host.seq);
      stream = response;
      return;
    }
    if (request.method === 'PUT' && url.pathname === '/api/v1/models/active') {
      host.activePut += 1;
      host.activeBodies.push(JSON.parse(raw));
      if (options.activateModel) {
        const selected = JSON.parse(raw);
        host.currentModel = { provider: selected.provider, id: selected.model_id, input: ['text'] };
      }
    }
    if (url.pathname === '/api/v1/models') {
      modelsCalls += 1;
      if (modelsFailures > 0) {
        modelsFailures -= 1;
        response.writeHead(500, { 'Content-Type': 'application/json' });
        response.end('{}');
        return;
      }
    }
    const call = url.pathname === '/rpc' ? JSON.parse(raw) : undefined;
    let body;
    if (call) {
      const out = rpc[call.method](call.params);
      body = out && out.__error ? { error: out.__error } : { result: out };
    } else {
      body = url.pathname === '/api/v1/providers/fixture' ? catalog : rest[url.pathname];
    }
    response.writeHead(body ? 200 : 404, { 'Content-Type': 'application/json' });
    response.end(JSON.stringify(body ?? {}));
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  endpoint = 'http://127.0.0.1:' + server.address().port + '/';

  let state = {};
  const posted = [];
  const panel = {
    context: {
      asAbsolutePath: () => tmpdir(),
      workspaceState: { get: () => undefined, update: async () => {} },
    },
    activity: { render() {} },
    projects: [],
    updateProjects() {},
    view: {
      webview: {
        postMessage: async (message) => {
          posted.push(message);
          if (message.action === 'state') state = message;
        },
      },
    },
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
  project.webviewReady();
  return {
    host,
    state: () => state,
    posted,
    root,
    project,
    panel,
    receive: (message) =>
      project.safe(() =>
        project.receive(
          ['queue', 'queueEdit', 'queueResume', 'candidates'].includes(message.action)
            ? {
                mode: state.mode,
                conversationId: state.conversationId,
                queueRevision: state.queueRevision,
                ...(message.action === 'queueResume' ? { id: state.queue[0]?.id } : {}),
                ...message,
              }
            : message,
        ),
      ),
    send: (text, extra = {}) => project.safe(() => project.receive({ action: 'send', text, ...extra })),
    settled: () => waitFor(() => state.ready && !state.busy, 'Still busy: ' + JSON.stringify(state)),
  };
}

test('an unconfigured session exposes no placeholder model', async (t) => {
  const { host, state } = await open(t, { noModel: true });
  await waitFor(() => host.modelGetCalls > 0, 'Session model was not fetched');
  await waitFor(() => state().sessionModelId === '', 'Unexpected session model');
  assert.equal(state().sessionModelProvider, '');
  assert.equal(state().model, '');
});

test('saving a default model refreshes the current session model', async (t) => {
  const { host, state, receive } = await open(t, { activateModel: true, noModel: true });
  await waitFor(() => host.modelGetCalls > 0, 'Initial session model did not load');
  assert.equal(state().model, '');
  await receive({ action: 'providers', op: 'list', seq: 1, id: 'fixture' });
  await receive({
    action: 'providers',
    op: 'model',
    seq: 2,
    id: 'fixture',
    model: 'local-vision',
    label: 'Local Vision',
    api: 'openai-completions',
    contextWindow: null,
    maxOutputTokens: null,
    reasoning: false,
    activate: true,
  });
  assert.equal(host.activePut, 1);
  assert.equal(host.activeBodies[0].apply_to, 'unconfigured');
  await waitFor(() => state().model === 'local-vision', 'Current session retained the old model');
});

test('saving a default preserves the session model returned by the Host', async (t) => {
  const { host, state, receive, posted } = await open(t);
  await receive({ action: 'sessionModel', provider: 'fixture', id: 'local-vision' });
  await waitFor(() => state().model === 'local-vision', 'Explicit session model did not load');
  await receive({ action: 'providers', op: 'list', seq: 1, id: 'fixture' });
  const reads = host.modelGetCalls;
  const after = posted.length;
  await receive({
    action: 'providers',
    op: 'model',
    seq: 2,
    id: 'fixture',
    model: 'local-chat',
    label: 'Local Chat',
    api: 'openai-completions',
    contextWindow: null,
    maxOutputTokens: null,
    reasoning: false,
    activate: true,
  });
  assert.equal(host.activeBodies[0].apply_to, 'unconfigured');
  await waitFor(
    () => host.modelGetCalls > reads && posted.length > after,
    'Session model was not refreshed',
  );
  assert.equal(state().model, 'local-vision');
});

test('a message typed while a turn runs is steered through the steer RPC', async (t) => {
  const { host, state, send, receive } = await open(t);
  await send('Write a note');
  await waitFor(() => state().busy && state().turnId === 't1', 'The turn never started');
  await receive({ action: 'steer', text: '顺带看下 README', tags: [] });
  assert.equal(host.steerCalls.length, 1);
  assert.deepEqual(host.steerCalls[0], {
    session_id: 's1',
    text: '顺带看下 README',
    expected_turn_id: 't1',
    expected_scope: { conversation_id: 'c1' },
    anchors: [],
  });
  assert.equal(host.promptCalls.length, 1);
  assert.equal(state().composerNotice, '已插话。');
});

test('a steer that arrives after the turn ended puts the text back in the input', async (t) => {
  const { host, state, send, receive } = await open(t);
  await send('Write a note');
  await waitFor(() => state().busy && state().turnId === 't1', 'The turn never started');
  host.steerMode = 'conflict';
  await receive({ action: 'steer', text: '补一句', tags: [] });
  assert.equal(state().unsent.text, '补一句');
  assert.match(state().error, /这一轮已经结束，插话没有发出/);
  assert.equal(host.promptCalls.length, 1);
});

test('a steer does not take an image', async (t) => {
  const { host, state, send, receive } = await open(t);
  await send('Write a note');
  await waitFor(() => state().busy && state().turnId === 't1', 'The turn never started');
  await receive({
    action: 'steer',
    text: '看这个',
    tags: [
      {
        id: 'i1',
        kind: 'image',
        label: 'pic.png',
        mediaType: 'image/png',
        dataUrl: 'data:image/png;base64,AAAA',
      },
    ],
  });
  assert.equal(host.steerCalls.length, 0);
  assert.match(state().composerNotice, /插话不支持图片/);
  assert.equal(state().unsent.text, '看这个');
  assert.equal(state().unsent.tags.length, 1);
  assert.equal(state().unsent.tags[0].kind, 'image');
});

test('a steer with only an image goes back to the input instead of vanishing', async (t) => {
  const { host, state, send, receive } = await open(t);
  await send('Write a note');
  await waitFor(() => state().busy && state().turnId === 't1', 'The turn never started');
  await receive({
    action: 'steer',
    text: '',
    tags: [
      {
        id: 'i1',
        kind: 'image',
        label: 'pic.png',
        mediaType: 'image/png',
        dataUrl: 'data:image/png;base64,AAAA',
      },
    ],
  });
  assert.equal(host.steerCalls.length, 0);
  assert.match(state().composerNotice, /插话不支持图片/);
  assert.equal(state().unsent.text, '');
  assert.equal(state().unsent.tags.length, 1);
});

test('a steer with no active turn puts the text back in the input', async (t) => {
  const { host, state, send, receive } = await open(t);
  await send('Write a note');
  await waitFor(() => state().busy && state().turnId === 't1', 'The turn never started');
  host.turn = undefined;
  host.emit('run.settled', {});
  await waitFor(() => !state().busy, 'The turn never settled');
  await receive({ action: 'steer', text: '迟到的一句', tags: [] });
  assert.equal(host.steerCalls.length, 0);
  assert.match(state().composerNotice, /当前没有正在执行的轮次/);
  assert.ok(state().unsent);
  assert.equal(state().unsent.text, '迟到的一句');
});

test('a steer that quotes a sensitive file needs the same confirmation as sending', async (t) => {
  const { host, state, send, receive, root } = await open(t);
  writeFileSync(join(root, '.env'), 'KEY=1\n');
  await send('Write a note');
  await waitFor(() => state().busy && state().turnId === 't1', 'The turn never started');
  const tag = { id: 'sec1', kind: 'file', label: '.env', path: '.env' };
  await receive({ action: 'steer', text: '看这个', tags: [tag] });
  assert.equal(host.steerCalls.length, 0);
  assert.match(state().composerNotice, /疑似密钥文件/);
  assert.equal(state().unsent.text, '看这个');
  await receive({ action: 'steer', text: '看这个', tags: [tag], confirmSensitive: true });
  assert.equal(host.steerCalls.length, 1);
  assert.equal(host.steerCalls[0].text, '看这个\n@.env');
});

test('the queue holds 16 messages and the next one is sent when the turn ends', async (t) => {
  const { host, state, send, receive } = await open(t);
  await send('First');
  await waitFor(() => state().busy && state().turnId === 't1', 'The turn never started');
  for (let i = 0; i < 16; i++) await receive({ action: 'queue', text: 'Q' + i });
  assert.equal(state().queue.length, 16);
  await receive({ action: 'queue', text: 'Q16' });
  assert.equal(state().queue.length, 16);
  assert.match(state().composerNotice, /排队已满/);
  assert.equal(state().unsent.text, 'Q16');
  assert.equal(state().history.includes('First'), true);

  host.turn = undefined;
  host.emit('run.settled', {});
  await waitFor(() => host.promptCalls.length === 2, 'The next queued message was not sent');
  assert.equal(host.promptCalls[1].text, 'Q0');
  await waitFor(() => state().queue.length === 15, 'The sent message stayed in the queue');
  assert.equal(state().queue[0].text, 'Q1');
});

test('stopping a turn pauses the queue until the user resumes it', async (t) => {
  const { host, state, send, receive } = await open(t);
  await send('First');
  await waitFor(() => state().busy && state().turnId === 't1', 'The turn never started');
  await receive({ action: 'queue', text: 'Next' });
  assert.equal(state().queue.length, 1);
  await receive({ action: 'stop', id: 'not-t1' });
  assert.equal(host.interruptCalls.length, 0);
  await receive({ action: 'stop', id: 't1' });
  assert.equal(host.interruptCalls.length, 1);
  assert.match(state().queuePaused, /已停止/);
  host.turn = undefined;
  host.emit('run.settled', { aborted: true });
  await waitFor(() => !state().busy, 'The stopped turn never settled');
  assert.equal(host.promptCalls.length, 1);
  assert.equal(state().queue.length, 1);

  await receive({ action: 'queueResume' });
  await waitFor(() => host.promptCalls.length === 2, 'The resumed queue never sent');
  assert.equal(host.promptCalls[1].text, 'Next');
});

test('a provider error pauses the queue instead of sending the next message', async (t) => {
  const { host, state, send, receive } = await open(t);
  await send('First');
  await waitFor(() => state().busy && state().turnId === 't1', 'The turn never started');
  await receive({ action: 'queue', text: 'Next' });
  host.turn = undefined;
  host.emit('run.failed', { error: { code: 'provider_error' } });
  await waitFor(() => state().queuePaused, 'The queue was not paused');
  assert.match(state().queuePaused, /这一轮失败了/);
  assert.equal(host.promptCalls.length, 1);
  assert.equal(state().queue.length, 1);
});

test('an image-only message can be queued and goes out when the turn ends', async (t) => {
  const { host, state, send, receive } = await open(t, { imageModel: true });
  await send('First');
  await waitFor(() => state().busy && state().turnId === 't1', 'The turn never started');
  const dataUrl = 'data:image/png;base64,AAAA';
  await receive({
    action: 'queue',
    text: '',
    tags: [{ id: 'i1', kind: 'image', label: 'pic.png', mediaType: 'image/png', dataUrl }],
  });
  assert.equal(state().queue.length, 1);
  assert.equal(state().queue[0].images, 1);
  host.turn = undefined;
  host.emit('run.settled', {});
  await waitFor(() => host.promptCalls.length === 2, 'The queued image was not sent');
  assert.deepEqual(host.promptCalls[1].attachments, [{ attachment_ref: dataUrl, media_type: 'image/png' }]);
  assert.equal(host.promptCalls[1].text, '');
});

test('a queued message that cannot be sent pauses the queue and goes back to the input', async (t) => {
  const { host, state, send, receive } = await open(t);
  await send('First');
  await waitFor(() => state().busy && state().turnId === 't1', 'The turn never started');
  await receive({
    action: 'queue',
    text: '看这个',
    tags: [{ id: 'sec1', kind: 'file', label: '.env', path: '.env' }],
  });
  await receive({ action: 'queue', text: 'Next' });
  assert.equal(state().queue.length, 2);
  host.turn = undefined;
  host.emit('run.settled', {});
  await waitFor(() => state().queuePaused, 'The failed queue item did not pause the queue');
  assert.match(state().queuePaused, /排队消息没有发出/);
  assert.equal(host.promptCalls.length, 1);
  assert.equal(state().unsent.text, '看这个');
  assert.equal(state().queue.length, 1);
  assert.equal(state().queue[0].text, 'Next');
});

test('an interrupted turn pauses the queue instead of sending the next message', async (t) => {
  const { host, state, send, receive } = await open(t);
  await send('First');
  await waitFor(() => state().busy && state().turnId === 't1', 'The turn never started');
  await receive({ action: 'queue', text: 'Next' });
  host.turn = undefined;
  host.interruption = {
    v: 1,
    last_message: 'm1',
    user_id: 'u1',
    original: '原来的话',
    has_images: false,
  };
  host.emit('run.settled', {});
  await waitFor(() => state().queuePaused, 'The interrupted turn did not pause the queue');
  assert.match(state().queuePaused, /被中断/);
  assert.equal(host.promptCalls.length, 1);
  assert.equal(state().queue.length, 1);
});

test('a model change after a failed turn keeps the queue paused until the model is switched back', async (t) => {
  const { host, state, send, receive } = await open(t);
  await waitFor(() => state().sessionModelId === 'local-chat', 'The session model was never fetched');
  await send('First');
  await waitFor(() => state().busy && state().turnId === 't1', 'The turn never started');
  await receive({ action: 'queue', text: 'Next' });
  host.turn = undefined;
  host.emit('run.failed', { error: { code: 'provider_error' } });
  await waitFor(() => /这一轮失败了/.test(state().queuePaused ?? ''), 'The queue was not paused');
  await waitFor(() => !state().busy, 'The failed turn never settled');

  await receive({ action: 'sessionModel', provider: 'fixture', id: 'local-vision' });
  await waitFor(() => state().sessionModelId === 'local-vision', 'The model did not switch');
  assert.match(state().queuePaused, /对话、模型或计划模式已改变/);
  assert.equal(host.promptCalls.length, 1);
  assert.equal(state().queue.length, 1);

  await receive({ action: 'queueResume' });
  assert.match(state().queuePaused, /对话、模型或计划模式已改变/);
  assert.equal(host.promptCalls.length, 1);
  assert.equal(state().queue.length, 1);

  await receive({ action: 'sessionModel', provider: 'fixture', id: 'local-chat' });
  await waitFor(() => state().sessionModelId === 'local-chat', 'The model did not switch back');
  assert.equal(host.promptCalls.length, 1);
  await receive({ action: 'queueResume' });
  await waitFor(() => host.promptCalls.length === 2, 'The queue did not send after switching back');
  assert.equal(host.promptCalls[1].text, 'Next');
  assert.equal(state().queue.length, 0);
});

test('a plan mode change during a turn pauses the queue when the turn ends', async (t) => {
  const { host, state, send, receive, project } = await open(t);
  host.planning = {
    permission: null,
    mode: 'normal',
    revision: 1,
    available: true,
    can_start_ask_only: true,
    can_leave_plan: false,
    document: null,
    steps: [],
  };
  await project.safe(() => project.refresh());
  await waitFor(() => state().planning?.mode === 'normal', 'The planning state never loaded');
  await send('First');
  await waitFor(() => state().busy && state().turnId === 't1', 'The turn never started');
  await receive({ action: 'queue', text: 'Next' });
  await receive({ action: 'planningMode', value: 'enter' });
  assert.equal(host.planningCalls.length, 1);
  assert.equal(state().planning?.mode, 'plan');
  assert.match(state().queuePaused, /对话、模型或计划模式已改变/);
  assert.equal(host.promptCalls.length, 1);

  host.turn = undefined;
  host.emit('run.settled', {});
  await waitFor(() => !state().busy, 'The turn never settled');
  await new Promise((resolve) => setTimeout(resolve, 30));
  assert.equal(host.promptCalls.length, 1);
  assert.equal(state().queue.length, 1);
  assert.match(state().queuePaused, /对话、模型或计划模式已改变/);
});

test('enqueueing while the queue is paused keeps it paused and does not send the old head', async (t) => {
  const { host, state, send, receive } = await open(t);
  await send('First');
  await waitFor(() => state().busy && state().turnId === 't1', 'The turn never started');
  await receive({ action: 'queue', text: 'One' });
  host.turn = undefined;
  host.emit('run.failed', { error: { code: 'provider_error' } });
  await waitFor(() => /这一轮失败了/.test(state().queuePaused ?? ''), 'The queue was not paused');
  await waitFor(() => !state().busy, 'The failed turn never settled');

  await receive({ action: 'queue', text: 'Two' });
  assert.equal(state().queue.length, 2);
  assert.match(state().queuePaused, /这一轮失败了/);
  assert.match(state().composerNotice, /已加入排队；队列处于暂停/);
  assert.equal(host.promptCalls.length, 1);

  await receive({ action: 'queueResume' });
  await waitFor(() => host.promptCalls.length === 2, 'The resumed queue never sent');
  assert.equal(host.promptCalls[1].text, 'One');
});

test('an image tag becomes a prompt attachment and a selection tag expands into the text', async (t) => {
  const { host, state, send } = await open(t, { imageModel: true });
  const dataUrl = 'data:image/png;base64,AAAA';
  await send('看这个', {
    tags: [{ id: 'img1', kind: 'image', label: 'pic.png', mediaType: 'image/png', dataUrl }],
  });
  await waitFor(() => host.promptCalls.length === 1, 'The image prompt was not sent');
  assert.deepEqual(host.promptCalls[0].attachments, [{ attachment_ref: dataUrl, media_type: 'image/png' }]);
  assert.equal(host.promptCalls[0].text, '看这个');

  host.turn = undefined;
  host.emit('run.settled', {});
  await waitFor(() => !state().busy, 'The turn never settled');

  await send('看看', {
    tags: [{ id: 'sel1', kind: 'selection', label: 'note.txt:2-3', path: 'note.txt', start: 2, end: 3 }],
  });
  await waitFor(() => host.promptCalls.length === 2, 'The selection prompt was not sent');
  assert.equal(
    host.promptCalls[1].text,
    '看看\n@note.txt:2-3\n\n--- @note.txt:2-3 ---\nbeta\ngamma\n--- 引用结束 ---',
  );
  assert.deepEqual(host.promptCalls[1].attachments, []);
});

test('a tag pointing at a sensitive file needs a second confirmation', async (t) => {
  const { host, state, send } = await open(t);
  const tag = { id: 'sec1', kind: 'file', label: '.env', path: '.env' };
  await send('看这个', { tags: [tag] });
  assert.equal(host.promptCalls.length, 0);
  assert.match(state().error, /疑似密钥文件/);
  assert.equal(state().unsent.text, '看这个');

  await send('看这个', { tags: [tag], confirmSensitive: true });
  await waitFor(() => host.promptCalls.length === 1, 'The confirmed prompt was not sent');
  assert.equal(host.promptCalls[0].text, '看这个\n@.env');
});

test('an image without a vision model explains how to make one available', async (t) => {
  const { host, state, send, receive, project } = await open(t);
  await waitFor(() => state().sessionModelId === 'local-chat', 'The session model was never fetched');
  assert.equal(state().hasVisionModels, false);
  assert.equal(state().visionAvailable, false);
  const image = {
    id: 'i1',
    kind: 'image',
    label: 'pic.png',
    mediaType: 'image/png',
    dataUrl: 'data:image/png;base64,AAAA',
  };
  await send('看这个', { tags: [image] });
  assert.equal(host.promptCalls.length, 0);
  assert.match(state().composerNotice, /没有可用的图片模型/);
  assert.equal(state().unsent.tags.length, 1);

  host.visionModels = [{ provider: 'fixture', id: 'local-vision', name: 'Local Vision' }];
  await project.safe(() => project.refresh());
  await waitFor(() => state().hasVisionModels === true, 'The vision models were not loaded');
  assert.equal(state().visionAvailable, true);
  await send('看这个', { tags: [image] });
  assert.equal(host.promptCalls.length, 0);
  assert.match(state().composerNotice, /换一个能看图的模型/);

  await receive({ action: 'sessionModel', provider: 'fixture', id: 'local-vision' });
  await waitFor(() => state().imageCapable === true, 'The vision model was not chosen');
  await send('看这个', { tags: [image] });
  await waitFor(() => host.promptCalls.length === 1, 'The image was not sent with the vision model');
});

test('switching the model for this conversation uses session.model.set without the default dialog', async (t) => {
  const { host, state, receive } = await open(t);
  await waitFor(() => state().modelChoices.length === 2, 'The model choices never loaded');
  assert.deepEqual(state().modelChoices, [
    { provider: 'fixture', id: 'local-chat', label: 'Local Chat' },
    { provider: 'fixture', id: 'local-vision', label: 'Local Vision' },
  ]);
  await receive({ action: 'sessionModel', provider: 'fixture', id: 'local-vision' });
  await waitFor(() => state().sessionModelId === 'local-vision', 'The session model did not change');
  assert.equal(host.modelSetCalls.length, 1);
  assert.deepEqual(host.modelSetCalls[0], { session_id: 's1', provider: 'fixture', id: 'local-vision' });
  assert.equal(host.activePut, 0);
  assert.equal(warningCalls, 0);
  assert.equal(state().imageCapable, true);
});

test('the session model is fetched even when no message has an image', async (t) => {
  const { state } = await open(t);
  await waitFor(
    () => state().sessionModelId === 'local-chat',
    'The session model was never fetched for a text-only session',
  );
  assert.equal(state().sessionModelProvider, 'fixture');
  assert.equal(state().imageCapable, false);
});

test('model choices load again after the first request fails', async (t) => {
  const { state, project } = await open(t, { modelsFailures: 1 });
  await waitFor(() => modelsCalls >= 1, 'The model list was never requested');
  await waitFor(async () => {
    await project.safe(() => project.refresh());
    return state().modelChoices.length === 2;
  }, 'The model choices were not retried');
  assert.ok(modelsCalls >= 2);
});

test('@ candidates list project files and the active file', async (t) => {
  const { host, state, posted, receive, project, root } = await open(t);
  workspaceFiles = [uri(join(root, 'note.txt')), uri(join(root, 'other.txt'))];
  await receive({ action: 'candidates', seq: 7, query: 'note' });
  let message = posted.filter((m) => m.action === 'candidates').at(-1);
  assert.equal(message.seq, 7);
  assert.equal(message.scope, state().scope);
  assert.ok(
    message.items.some(
      (item) => item.kind === 'file' && item.path === 'note.txt' && item.token === '@note.txt',
    ),
  );
  assert.ok(!message.items.some((item) => item.path === 'other.txt'));

  activeEditor = { document: { uri: uri(join(root, 'note.txt')), fileName: join(root, 'note.txt') } };
  await project.safe(() => project.refresh());
  await waitFor(() => state().activeFile === 'note.txt', 'The active file was not tracked');
  await receive({ action: 'candidates', seq: 8, query: 'note' });
  message = posted.filter((m) => m.action === 'candidates').at(-1);
  assert.ok(message.items.some((item) => item.kind === 'current' && item.token === '@note.txt'));
  activeEditor = undefined;
  assert.equal(host.promptCalls.length, 0);
});

test('@ publishes the current file, then files, before slower sources finish', async (t) => {
  const { project, posted, receive, root, state } = await open(t);
  activeEditor = { document: { uri: uri(join(root, 'note.txt')), fileName: join(root, 'note.txt') } };
  await project.safe(() => project.refresh());
  await waitFor(() => state().activeFile === 'note.txt', 'The active file was not tracked');
  const files = Promise.withResolvers();
  const symbols = Promise.withResolvers();
  workspaceFiles = files.promise;
  workspaceSymbols = symbols.promise;
  const replies = () => posted.filter((m) => m.action === 'candidates' && m.seq === 31);
  const pending = receive({ action: 'candidates', seq: 31, query: '' });
  assert.deepEqual(replies()[0]?.items, [
    { kind: 'current', label: 'note.txt', path: 'note.txt', token: '@note.txt' },
  ]);
  files.resolve([uri(join(root, 'src/app.ts')), uri(join(root, '..', 'outside.txt'))]);
  await waitFor(() => replies().length === 2, 'File candidates waited for the symbol service');
  const firstFiles = replies()[1].items;
  assert.deepEqual(
    firstFiles.map((item) => item.token),
    ['@note.txt', '@src/app.ts', '@src/'],
  );
  symbols.resolve([{ name: 'app', location: { uri: uri(join(root, 'src/app.ts')) } }]);
  await pending;
  const result = replies().at(-1).items;
  assert.deepEqual(result.slice(0, firstFiles.length), firstFiles);
  assert.deepEqual(
    result.map((item) => item.kind),
    ['current', 'file', 'folder', 'symbol', 'diff'],
  );

  const cachedSymbols = Promise.withResolvers();
  workspaceSymbols = cachedSymbols.promise;
  const cached = receive({ action: 'candidates', seq: 32, query: 'app' });
  await waitFor(
    () =>
      posted.some((m) => m.action === 'candidates' && m.seq === 32 && m.items[0]?.token === '@src/app.ts'),
    'Cached files waited for symbols',
  );
  fileCreated(uri(join(root, 'unrelated.txt')));
  assert.equal(project.candidateCache, undefined);
  cachedSymbols.resolve([{ name: 'app', location: { uri: uri(join(root, 'src/app.ts')) } }]);
  await cached;
  assert.ok(
    posted
      .filter((m) => m.action === 'candidates' && m.seq === 32)
      .at(-1)
      .items.some((item) => item.kind === 'symbol'),
  );
  assert.equal(findFilesCalls, 1);
});

test('@ does not publish or cache a superseded, cancelled or invalidated scan', async (t) => {
  const { posted, receive, root, project, panel } = await open(t);
  const query = (seq) => receive({ action: 'candidates', seq, query: '' });
  const stale = Promise.withResolvers();
  workspaceFiles = stale.promise;
  const first = query(41);
  workspaceFiles = [uri(join(root, 'new.txt'))];
  await query(42);
  stale.resolve([uri(join(root, 'stale.txt'))]);
  await first;
  await query(43);
  assert.ok(
    posted.some((m) => m.action === 'candidates' && m.seq === 43 && m.items[0]?.token === '@new.txt'),
  );

  const invalidate = () => workspaceFolderHandlers.forEach((handler) => handler());
  const abandon = async (seq, change) => {
    invalidate();
    const files = Promise.withResolvers();
    workspaceFiles = files.promise;
    const calls = findFilesCalls;
    const pending = query(seq);
    assert.equal(findFilesCalls, calls + 1);
    await change();
    files.resolve([uri(join(root, 'stale.txt'))]);
    await pending;
    assert.equal(project.candidateCache, undefined);
  };
  await abandon(44, () => receive({ action: 'cancelCandidates', seq: 44 }));
  await abandon(45, invalidate);
  await abandon(46, () => project.webviewReady());
  await abandon(47, () => project.visible(false));
  await abandon(48, () => {
    panel.selectionRevision = 1;
  });
  const replies = posted.filter((m) => m.action === 'candidates');
  assert.ok(replies.every((m) => [42, 43].includes(m.seq)));
});

test('@ skips untrusted workspaces, stale sessions and Work', async (t) => {
  const { receive, posted, panel } = await open(t);
  const query = { action: 'candidates', seq: 51, query: '' };
  panel.view.visible = false;
  await receive(query);
  panel.view.visible = true;
  vscode.workspace.isTrusted = false;
  try {
    await receive(query);
  } finally {
    vscode.workspace.isTrusted = true;
  }
  await receive({ ...query, conversationId: 'previous' });
  await receive({ action: 'mode', value: 'work' });
  await receive(query);
  assert.equal(findFilesCalls, 0);
  assert.ok(!posted.some((m) => m.action === 'candidates'));
});

test('@ candidates search the whole workspace and cache the file list', async (t) => {
  const { posted, receive, root } = await open(t);
  workspaceFiles = Array.from({ length: 260 }, (_, i) => uri(join(root, 'f' + i + '.txt')));
  workspaceFiles.push(uri(join(root, 'needle.txt')));
  await receive({ action: 'candidates', seq: 21, query: 'needle' });
  let message = posted.filter((m) => m.action === 'candidates').at(-1);
  assert.equal(message.seq, 21);
  assert.ok(message.items.some((item) => item.kind === 'file' && item.path === 'needle.txt'));
  assert.equal(findFilesCalls, 1);

  await receive({ action: 'candidates', seq: 22, query: 'needle' });
  assert.equal(findFilesCalls, 1, 'the cached file list should be reused');

  for (const handler of workspaceFolderHandlers) handler();
  await receive({ action: 'candidates', seq: 23, query: 'needle' });
  assert.equal(findFilesCalls, 2, 'the cache should be dropped when the workspace changes');
});

test('the editor selection command adds a selection tag to the webview', async (t) => {
  const { state, posted, project, root } = await open(t);
  activeEditor = {
    document: { uri: uri(join(root, 'note.txt')), fileName: join(root, 'note.txt') },
    selection: { start: { line: 1, character: 0 }, end: { line: 2, character: 0 } },
  };
  await project.addSelection();
  const message = posted.filter((m) => m.action === 'addTag').at(-1);
  assert.equal(message.scope, state().scope);
  assert.equal(message.focus, true);
  assert.deepEqual(message.tag, {
    id: 'selection:note.txt:2-2',
    kind: 'selection',
    label: 'note.txt:2-2',
    path: 'note.txt',
    start: 2,
    end: 2,
    chars: 4,
  });
  activeEditor = undefined;
});

test('addSelection waits for the panel to open and delivers the tag on webviewReady', async (t) => {
  const { posted, project, root, panel } = await open(t);
  activeEditor = {
    document: { uri: uri(join(root, 'note.txt')), fileName: join(root, 'note.txt') },
    selection: { start: { line: 1, character: 0 }, end: { line: 2, character: 0 } },
  };
  const current = panel.current;
  panel.current = undefined;
  await project.addSelection();
  assert.equal(posted.filter((m) => m.action === 'addTag').length, 0);
  panel.current = current;
  project.webviewReady();
  const message = posted.filter((m) => m.action === 'addTag').at(-1);
  assert.equal(message.tag.id, 'selection:note.txt:2-2');
  assert.equal(message.focus, true);
  activeEditor = undefined;
});

test('addSelection explains why a file outside the workspace cannot be referenced', async (t) => {
  const { posted, project } = await open(t);
  activeEditor = {
    document: { uri: uri('/tmp/outside-203.txt'), fileName: '/tmp/outside-203.txt' },
    selection: { start: { line: 1, character: 0 }, end: { line: 1, character: 0 } },
  };
  await project.addSelection();
  assert.equal(infoCalls, 1);
  assert.equal(posted.filter((m) => m.action === 'addTag').length, 0);
  activeEditor = undefined;
});

test('queued messages can be reordered, deleted and edited', async (t) => {
  const { state, posted, send, receive } = await open(t);
  await send('First');
  await waitFor(() => state().busy, 'The turn never started');
  await receive({ action: 'queue', text: 'One' });
  await receive({ action: 'queue', text: 'Two' });
  const ids = state().queue.map((item) => item.id);
  assert.equal(state().queue.length, 2);

  await receive({ action: 'queueMove', id: ids[0], delta: 1 });
  assert.deepEqual(
    state().queue.map((item) => item.text),
    ['Two', 'One'],
  );
  await receive({ action: 'queueDelete', id: state().queue[1].id });
  assert.deepEqual(
    state().queue.map((item) => item.text),
    ['Two'],
  );

  await receive({ action: 'queueEdit', id: state().queue[0].id });
  assert.equal(state().queue.length, 0);
  const message = posted.filter((m) => m.action === 'queueEdit').at(-1);
  assert.equal(message.text, 'Two');
  assert.deepEqual(message.tags, []);
});

test('late edit and resume actions cannot take a paused Agent item across a mode switch', async (t) => {
  const { host, state, posted, send, receive, project } = await open(t);
  await send('First');
  await waitFor(() => state().busy, 'The turn never started');
  await receive({ action: 'queue', text: 'One' });
  host.turn = undefined;
  host.emit('run.failed', { error: { code: 'provider_error' } });
  await waitFor(() => state().queuePaused && !state().busy, 'The queue was not paused');
  const old = {
    mode: 'agent',
    id: state().queue[0].id,
    conversationId: state().conversationId,
    queueRevision: state().queueRevision,
  };
  await receive({ action: 'mode', value: 'work' });
  await project.receive({ ...old, action: 'queueEdit' });
  await project.receive({ ...old, action: 'queueResume' });
  await receive({ action: 'mode', value: 'agent' });
  await project.receive({ ...old, action: 'queueEdit' });
  await project.receive({ ...old, action: 'queueResume' });
  const wrongSession = { ...old, queueRevision: state().queueRevision, conversationId: 'other' };
  await project.receive({ ...wrongSession, action: 'queueEdit' });
  await project.receive({ ...wrongSession, action: 'queueResume' });
  assert.equal(
    posted.some((message) => message.action === 'queueEdit'),
    false,
  );
  assert.equal(state().queue[0].id, old.id);
  assert.ok(state().queuePaused);
  assert.equal(host.promptCalls.length, 1);
  await receive({ action: 'queueEdit', id: old.id });
  const edit = posted.findLast((message) => message.action === 'queueEdit');
  assert.equal(edit.text, 'One');
  assert.equal(edit.conversationId, old.conversationId);
  assert.equal(edit.queueRevision, state().queueRevision);
  assert.equal(state().queue.length, 0);
});

test('an edit in transit cannot also be sent and failed delivery leaves it paused', async (t) => {
  const { host, state, send, receive, panel } = await open(t);
  await send('First');
  await waitFor(() => state().busy, 'The turn never started');
  await receive({ action: 'queue', text: 'Keep' });
  const id = state().queue[0].id;
  const post = panel.view.webview.postMessage;
  let release;
  const blocked = new Promise((resolve) => {
    release = resolve;
  });
  panel.view.webview.postMessage = (m) => (m.action === 'queueEdit' ? blocked : post(m));
  const editing = receive({ action: 'queueEdit', id });
  try {
    host.turn = undefined;
    host.emit('run.settled', {});
    await waitFor(() => !state().busy, 'The turn did not settle');
    assert.equal(host.promptCalls.length, 1);
    assert.equal(state().queue[0].id, id);
  } finally {
    release(false);
    panel.view.webview.postMessage = post;
  }
  await editing;
  assert.ok(state().queuePaused);
  assert.equal(state().queue[0].id, id);
  await receive({ action: 'queueResume' });
  await waitFor(() => host.promptCalls.length === 2, 'Resume did not send the retained item');
  assert.equal(host.promptCalls[1].text, 'Keep');
});

test('switching modes during a delivered edit pauses the remaining queue for review', async (t) => {
  const { host, state, send, receive, panel } = await open(t);
  await send('First');
  await waitFor(() => state().busy, 'The turn never started');
  await receive({ action: 'queue', text: 'Keep' });
  await receive({ action: 'queue', text: 'Next' });
  const id = state().queue[0].id;
  const post = panel.view.webview.postMessage;
  let release;
  const blocked = new Promise((resolve) => {
    release = resolve;
  });
  panel.view.webview.postMessage = (m) => (m.action === 'queueEdit' ? blocked : post(m));
  const editing = receive({ action: 'queueEdit', id });
  try {
    await receive({ action: 'mode', value: 'work' });
    await receive({ action: 'mode', value: 'agent' });
    host.turn = undefined;
    host.emit('run.settled', {});
    await waitFor(() => !state().busy, 'The turn did not settle');
    assert.equal(host.promptCalls.length, 1);
    assert.equal(state().queue[0].id, id);
  } finally {
    release(true);
    panel.view.webview.postMessage = post;
  }
  await editing;
  assert.ok(state().queuePaused);
  assert.equal(state().queue.length, 1);
  assert.notEqual(state().queue[0].id, id);
  await receive({ action: 'queueResume' });
  await waitFor(() => host.promptCalls.length === 2, 'Resume did not send the retained item');
  assert.equal(host.promptCalls[1].text, 'Next');
});

test('queueEdit keeps the queued item when the webview is not ready', async (t) => {
  const { state, send, receive, panel, project } = await open(t);
  await send('First');
  await waitFor(() => state().busy, 'The turn never started');
  await receive({ action: 'queue', text: 'One' });
  const id = state().queue[0].id;
  const current = panel.current;
  panel.current = undefined;
  await receive({ action: 'queueEdit', id });
  await new Promise((resolve) => setTimeout(resolve, 20));
  panel.current = current;
  project.render();
  assert.equal(state().queue.length, 1);
  assert.equal(state().queue[0].id, id);
  await receive({ action: 'queueEdit', id });
  await waitFor(() => state().queue.length === 0, 'The edited item was not taken out of the queue');
});

test('late Agent queue drafts never enter Work and remain attached to the original conversation', async (t) => {
  const { host, state, receive, posted, project } = await open(t);
  const old = {
    action: 'queue',
    mode: 'agent',
    conversationId: state().conversationId,
    queueRevision: state().queueRevision,
  };
  const first = { id: 'one', kind: 'file', label: 'one.txt', path: 'one.txt' };
  const second = { id: 'two', kind: 'file', label: 'two.txt', path: 'two.txt' };
  await receive({ action: 'mode', value: 'work' });
  const workRevision = state().queueRevision;
  const start = posted.length;
  await project.receive({ ...old, text: 'agent-one', tags: [first] });
  await project.receive({ ...old, text: 'agent-two', tags: [second] });
  assert.equal(state().mode, 'work');
  assert.equal(state().unsent, undefined);
  assert.doesNotMatch(JSON.stringify(posted.slice(start)), /agent-one|agent-two|one\.txt|two\.txt/);
  assert.equal(host.promptCalls.length, 0);
  await receive({ action: 'mode', value: 'agent' });
  assert.notEqual(state().queueRevision, old.queueRevision);
  assert.equal(state().unsent.text, 'agent-one\n\nagent-two');
  assert.deepEqual(
    state().unsent.tags.map((tag) => tag.id),
    ['one', 'two'],
  );
  await project.receive({ ...old, text: 'still-old' });
  assert.equal(state().unsent.text, 'still-old');
  assert.equal(state().queue.length, 0);
  assert.equal(host.promptCalls.length, 0);
  const next = { ...old, queueRevision: state().queueRevision };
  project.work.tickets.push({ taskId: 'ticket', objective: 'review', state: 'running' });
  project.panel.view.visible = false;
  project.focusWorkTicket('ticket');
  assert.equal(state().mode, 'agent');
  assert.equal(state().queueRevision, next.queueRevision);
  assert.ok(!posted.some((m) => m.action === 'focusWorkTicket'));
  project.panel.view.visible = true;
  project.focusWorkTicket('ticket');
  assert.equal(state().mode, 'work');
  assert.ok(posted.some((m) => m.action === 'focusWorkTicket' && m.id === 'ticket'));
  await project.receive({ ...next, text: 'ticket-late', tags: [first] });
  assert.equal(state().unsent, undefined);
  assert.equal(host.promptCalls.length, 0);
  await receive({ action: 'mode', value: 'agent' });
  assert.equal(state().unsent.text, 'ticket-late');
  assert.equal(state().unsent.tags[0].path, 'one.txt');
  await project.receive({ ...old, mode: 'work', queueRevision: workRevision, text: 'old-work' });
  assert.equal(state().unsent.text, 'ticket-late');
  project.panel.view = { ...project.panel.view };
  await project.receive({ ...old, text: 'before-ready-one' });
  await project.receive({ ...old, text: 'before-ready-two' });
  assert.equal(state().unsent.text, 'ticket-late');
  project.webviewReady();
  assert.equal(state().unsent.text, 'before-ready-one\n\nbefore-ready-two');
  await receive({ action: 'queue', text: 'current' });
  await waitFor(() => host.promptCalls.length > 0, 'fresh Agent queue did not advance');
  assert.deepEqual(
    host.promptCalls.map((call) => call.text),
    ['current'],
  );
});

test('Work mode refuses references, images, queueing and steering instead of dropping them', async (t) => {
  const { host, state, send, receive } = await open(t);
  await receive({ action: 'mode', value: 'work' });
  assert.equal(state().mode, 'work');
  await send('看看', { tags: [{ id: 'f1', kind: 'file', label: 'note.txt', path: 'note.txt' }] });
  assert.equal(host.promptCalls.length, 0);
  assert.match(state().error, /Work 模式暂不支持引用和图片/);
  assert.equal(state().unsent.text, '看看');
  assert.equal(state().unsent.tags.length, 1);

  await receive({ action: 'queue', text: '排一下' });
  assert.match(state().composerNotice, /Work 模式暂不支持排队/);
  assert.equal(state().unsent.text, '排一下');

  await receive({ action: 'steer', text: '插一句', tags: [] });
  assert.match(state().composerNotice, /Work 模式暂不支持插话/);
  assert.equal(state().unsent.text, '插一句');

  await receive({ action: 'mode', value: 'agent' });
  assert.equal(state().mode, 'agent');
});

test('Git 状态入口展示分组和子模块范围并打开所选子模块', async () => {
  const oldPick = vscode.window.showQuickPick;
  const oldExecute = vscode.commands.executeCommand;
  const calls = [];
  try {
    vscode.window.showQuickPick = async (items) => {
      assert.ok(items.some((item) => item.label === 'sub' && /Staged/.test(item.description)));
      assert.ok(items.some((item) => item.label === 'file' && /Working Tree/.test(item.description)));
      assert.ok(
        items.some((item) => /内部修改/.test(item.description) && /范围未知/.test(item.description)),
      );
      return items.find((item) => /范围未知/.test(item.description));
    };
    vscode.commands.executeCommand = async (...args) => calls.push(args);
    const host = {
      ready: true,
      syncVersion: 1,
      project: async (route) => {
        assert.equal(route, 'git/status?submodules=1');
        return {
          changelists: [
            { label: 'Staged', files: [{ path: 'sub', status: 'modified' }] },
            { label: 'Working Tree', files: [{ path: 'file', status: 'untracked' }] },
          ],
          submodules: [
            {
              path: 'sub',
              pointer_changed: false,
              tracked_modified: true,
              untracked: true,
              scope: 'unknown',
            },
          ],
        };
      },
    };
    const project = {
      host,
      root: '/project',
      name: 'Project',
      selected: true,
      panel: { selectionRevision: 1 },
    };
    await Project.prototype.gitStatus.call(project);
    assert.equal(calls[0][0], 'vscode.openFolder');
    assert.equal(calls[0][1].fsPath, join(project.root, 'sub'));
    assert.equal(calls[0][2], true);
    calls.length = 0;
    vscode.window.showQuickPick = async (items) => {
      project.panel.selectionRevision += 1;
      return items[0];
    };
    await Project.prototype.gitStatus.call(project);
    assert.equal(calls.length, 0);
    vscode.window.showQuickPick = async (items) => {
      host.syncVersion += 1;
      return items[0];
    };
    await Project.prototype.gitStatus.call(project);
    assert.equal(calls.length, 0);
  } finally {
    vscode.window.showQuickPick = oldPick;
    vscode.commands.executeCommand = oldExecute;
  }
});
