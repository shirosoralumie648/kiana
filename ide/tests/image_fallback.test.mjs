import assert from 'node:assert/strict';
import { once } from 'node:events';
import { mkdtempSync, readFileSync, realpathSync, rmSync } from 'node:fs';
import { createServer } from 'node:http';
import Module, { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import vm from 'node:vm';
import { startHostStream, waitFor } from './fixture.mjs';

// Real extension code with a scripted Host. Only the editor API and the native
// bridge are stand-ins, so assertions cover the real HTTP and panel paths.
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
let pickHandler = async (items) => items[0];
const vscode = partial({
  EventEmitter,
  Uri: { file: uri, joinPath: (base, ...parts) => uri(join(base.fsPath, ...parts)) },
  workspace: partial({ isTrusted: true, textDocuments: [] }),
  window: partial({
    visibleTextEditors: [],
    showQuickPick: (...args) => pickHandler(...args),
  }),
});
const load = Module._load;
Module._load = function (name, ...rest) {
  if (name === 'vscode') return vscode;
  if (String(name).endsWith('desktop.node')) return { DesktopHost: Sidecar, Foreground };
  return load.call(this, name, ...rest);
};
const require = createRequire(import.meta.url);
const { Project } = require('../extension/out/project.js');
const {
  Host,
  HostError,
  asMessage,
  describeModelError,
  httpStatusOf,
  isVisionCapabilityError,
} = require('../extension/out/host.js');

const LONG_DATA_URL = 'data:image/png;base64,' + 'A'.repeat(60000);
const SVG_REASON = '仅支持 PNG、JPEG、GIF、WebP 图片预览，原图仍保留在会话中。';
const AUTH_TEXT = '密钥无效或没有权限；请重新填写 API 密钥后重试。';
const QUOTA_TEXT = '请求额度已用完，请等待额度重置或换用其他模型。';
const RATE_TEXT = '上游限流，请稍后重试或换用其他模型。';
const BALANCE_TEXT = '账户余额不足，无法继续请求；请充值或换用其他模型。';
const CONTEXT_TEXT = '当前对话太长，超过了模型上下文；请压缩上下文或换用上下文更大的模型。';
const BLOCKED_TEXT = '请求内容被服务方拦截，可能触发了内容安全限制；请修改内容后重试或换用其他模型。';
const REGION_TEXT = '当前地区不支持这个模型或服务；请换用其他模型或服务地址。';
const OFFLINE_TEXT = '这个模型已下线或在上游不存在；请换用其他模型。';
const OFFLINE_404_TEXT =
  '这个模型在上游不存在，或者服务地址不对（HTTP 404）；请换一个模型，或检查服务地址。';
const SERVICE_TEXT = '模型服务持续出错，请稍后重试或换用其他模型。';
const VISION_TEXT = '当前模型不支持图片输入；历史中的原图已保留，换用支持图片的模型后重试。';
const MEDIA_TEXT =
  '当前模型不支持该附件类型（如声音或文件）；对话中的内容已保留，可换用支持该类型的模型或改用文字描述后重试。';
const IMAGE_REJECTED =
  '当前模型或上游拒绝了图片输入；原图已保留，可换用支持图片的模型重试，或调整图片尺寸/格式后重试。';
const NET_TEXT = '无法连接到模型服务，请检查网络、代理和服务地址后重试。';

test('model error explanations mirror the shared classification and never leak secrets', () => {
  const vectors = [
    ['401 Unauthorized: bad key sk-LIVESECRET', AUTH_TEXT],
    ['HTTP 403 forbidden', AUTH_TEXT],
    ['HTTP 429: quota exceeded', QUOTA_TEXT],
    ['429 too many requests', RATE_TEXT],
    ['HTTP 402: payment required', BALANCE_TEXT],
    ['402 insufficient balance', BALANCE_TEXT],
    ['400 maximum context length exceeded', CONTEXT_TEXT],
    ['400 content policy violation', BLOCKED_TEXT],
    ['403 unsupported country or region', REGION_TEXT],
    ['404 model not found', OFFLINE_404_TEXT],
    ['model_not_found', OFFLINE_TEXT],
    ['401 audio not supported', AUTH_TEXT],
    ['401 image model does not support image sk-LIVESECRET', AUTH_TEXT],
    ['missing manifest:vision, adapter:vision', VISION_TEXT],
    ['model does not support image input', VISION_TEXT],
    ['model is unsupported for vision input', VISION_TEXT],
    ['400 audio input not supported', MEDIA_TEXT],
    ['audio input not supported', MEDIA_TEXT],
    ['422 unsupported pdf attachment', MEDIA_TEXT],
    ['400 image input rejected by upstream', IMAGE_REJECTED],
    ['415 vision mime rejected', IMAGE_REJECTED],
    [
      '400 invalid temperature',
      '模型拒绝了本次请求的内容或参数（HTTP 400）；请调整输入或换用其他模型后重试。',
    ],
    ['422: {"code": 500}', '模型拒绝了本次请求的内容或参数（HTTP 422）；请调整输入或换用其他模型后重试。'],
    ['400: {"code": 500}', '模型拒绝了本次请求的内容或参数（HTTP 400）；请调整输入或换用其他模型后重试。'],
    ['HTTP 503 upstream down', SERVICE_TEXT],
    ['500 internal error', SERVICE_TEXT],
    ['503 overloaded', SERVICE_TEXT],
    ['418 teapot', '模型服务返回错误（HTTP 418）；请稍后重试或换用其他模型。'],
    ['connection refused at http://127.0.0.1:54321', NET_TEXT],
    [
      'Network error from a refused connection to the local service. Target endpoint http://127.0.0.1:41065. Start the local model service',
      NET_TEXT,
    ],
    ['request timed out', NET_TEXT],
    ['{"error":{"code":401,"message":"Invalid image input"}}', AUTH_TEXT],
    ['{"error":{"code":429,"message":"quota"}}', RATE_TEXT],
    ['AccessDeniedException: User: arn:aws:iam::123456789012:user/bob is not authorized', AUTH_TEXT],
    ['UnrecognizedClientException: security token invalid', AUTH_TEXT],
    ['Throttling error: Rate exceeded', RATE_TEXT],
    [
      'Kiana Cloud weekly quota reached (HTTP 429)',
      'Kiana 托管模型本周额度已用完。运行 kiana devices usage 查看用量，或换用自己的上游。',
    ],
    ['400 Invalid image file format', IMAGE_REJECTED],
    ['400 Invalid image attachment', IMAGE_REJECTED],
    ['400 Unsupported image size: dimensions exceed maximum of 8192 pixels', IMAGE_REJECTED],
  ];
  for (const [raw, expected] of vectors) {
    assert.equal(describeModelError(raw), expected, raw);
    assert(!expected.includes('请检查上游、凭据和当前模型'));
    assert(!expected.includes('/login'));
    assert(!expected.includes('/model'));
  }
  assert.equal(httpStatusOf('model-404 not found'), undefined);
  assert.equal(httpStatusOf('error sending request: connection refused http://127.0.0.1:54321'), undefined);
  assert.equal(httpStatusOf('API error (status 429): quota'), 429);
  assert(!isVisionCapabilityError('401 image model does not support image'));
  assert(!isVisionCapabilityError('429 model does not support vision'));
  assert(isVisionCapabilityError('missing manifest:vision'));
  assert(!isVisionCapabilityError('400 Unsupported image size: dimensions exceed maximum of 8192 pixels'));
  assert(isVisionCapabilityError('manifest:vision unsupported image size'));
  assert(new HostError('E_CONFLICT', 'focus_epoch_mismatch').message.includes('操作状态已变化'));
  assert.equal(
    new HostError('unknown_command', 'unknown_command').message,
    'Host 未能完成此操作。请刷新后重试。',
  );
  assert.equal(new HostError('E_CONFLICT', '缺少 API 密钥').message, '缺少 API 密钥');
  for (const raw of [
    'Invalid api_key=sk-liveSecret123456',
    "weird 'sk-liveSecret123456' failed",
    'weird AIzaSyA1b2C3d4E5f6G7h8 failed',
    'weird ghp_16C7e42F292c6912E7710c838347 failed',
    'weird gho_A1b2C3d4E5f6G7h8 failed',
  ]) {
    const out = describeModelError(raw);
    for (const secret of ['liveSecret123456', 'AIzaSy', '16C7e42', 'ghp_', 'gho_']) {
      assert(!out.includes(secret), `${raw} -> ${out}`);
    }
  }

  for (const raw of ['Request aborted: timeout after 30s', 'model-404 not found']) {
    assert.notEqual(describeModelError(raw), NET_TEXT, raw);
  }
  const aborted = describeModelError('Request aborted: timeout after 30s');
  assert(aborted.startsWith('Request aborted: timeout after 30s'));

  const leaky =
    'weird failure Authorization: Bearer toksecret999 x sk-LIVESECRET {"api_key":"toksecret999"}\u0007';
  const clean = describeModelError(leaky);
  assert(clean.includes('Bearer ***') && clean.includes('sk-***'), clean);
  for (const secret of ['LIVESECRET', 'toksecret999', 'api_key', '{', '\u0007']) {
    assert(!clean.includes(secret), clean);
  }
  assert(Array.from(clean).length <= 160, clean);
  const blank = describeModelError('\u0000\n');
  assert(blank.startsWith('模型请求未完成'), blank);
  assert(Array.from(describeModelError('长'.repeat(500))).length <= 160);

  const fallbackOnly = describeModelError('provider failure');
  assert(!fallbackOnly.includes('请检查上游、凭据和当前模型'));
  assert(!fallbackOnly.includes('/login') && !fallbackOnly.includes('/model'));
});

test('asMessage carries image references without changing zero-image rows', () => {
  const plainTool = {
    entry_id: 'e0',
    message: {
      role: 'toolResult',
      toolName: 'read',
      content: [{ type: 'text', text: 'hello' }],
      isError: false,
    },
  };
  assert.deepEqual(asMessage(plainTool), [
    { id: 'e0', role: 'tool', purpose: 'read', text: 'hello', failed: false },
  ]);

  const fourBlocks = {
    entry_id: 'e1',
    message: {
      role: 'toolResult',
      toolName: 'read',
      content: [
        { type: 'text', text: 'first' },
        { type: 'image', data: 'AAA', mimeType: 'image/png' },
        { type: 'text', text: 'second' },
        { type: 'image', data: 'BBB', mimeType: 'image/svg+xml' },
      ],
    },
  };
  const toolRows = asMessage(fourBlocks);
  assert.equal(toolRows.length, 1);
  assert.deepEqual(toolRows[0].images, [
    { entryId: 'e1', blockIndex: 1 },
    { entryId: 'e1', blockIndex: 3 },
  ]);
  assert.equal(toolRows[0].text, 'first\nsecond');

  const failedAssistant = asMessage({
    entry_id: 'e2',
    message: { role: 'assistant', content: [], errorMessage: '401 Unauthorized' },
  });
  assert.equal(failedAssistant.length, 1);
  assert.equal(failedAssistant[0].text, describeModelError('401 Unauthorized'));
  assert.equal(failedAssistant[0].errorDetail, '401 Unauthorized');
  assert.equal(failedAssistant[0].errorText, undefined);
  assert(!failedAssistant[0].text.includes('请检查上游'));

  // A half-finished answer keeps its text, explains the failure, and folds the
  // sanitized raw detail under 错误详情.
  const partial = asMessage({
    entry_id: 'e2b',
    message: {
      role: 'assistant',
      content: '半截回答',
      errorMessage: 'HTTP 503: bad sk-LIVESECRET {"api_key":"toksecret999"}',
    },
  });
  assert.equal(partial.length, 1);
  assert.equal(partial[0].text, '半截回答');
  assert.equal(partial[0].errorText, SERVICE_TEXT);
  assert.equal(partial[0].errorDetail, 'HTTP 503: bad sk-***');
  assert(!partial[0].errorDetail.includes('LIVESECRET'));
  assert(!partial[0].errorDetail.includes('toksecret999'));
  assert(!partial[0].errorDetail.includes('{'));

  // Ordinary rows never grow the new fields.
  const plainAssistant = asMessage({
    entry_id: 'e2c',
    message: { role: 'assistant', content: 'ok', timestamp: 5 },
  });
  assert.deepEqual(Object.keys(plainAssistant[0]).sort(), ['id', 'role', 'text', 'timestamp', 'usage']);

  const pureImageUser = asMessage({
    entry_id: 'e3',
    message: {
      role: 'user',
      content: [{ type: 'image', data: 'AAA', mimeType: 'image/png' }],
    },
  });
  assert.equal(pureImageUser.length, 1);
  assert.equal(pureImageUser[0].text, '');
  assert.deepEqual(pureImageUser[0].images, [{ entryId: 'e3', blockIndex: 0 }]);
});

test('webview CSP allows data images while keeping scripts nonce-only and buttons unique', () => {
  const html = readFileSync(new URL('../extension/media/index.html', import.meta.url), 'utf8');
  assert(html.includes('img-src $CSP data:;'));
  assert(html.includes("script-src 'nonce-$NONCE'"));
  assert(!html.includes('img-src $CSP;'));
  for (const id of ['visionModel', 'modelBack', 'modelSwitchError']) {
    assert.equal(html.split('id="' + id + '"').length - 1, 1, id);
    assert(html.indexOf('id="' + id + '"') > html.indexOf('<main id="scroll">'), id + ' outside #config');
  }
});

function deferred() {
  let resolve;
  const promise = new Promise((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

async function openVision(t) {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'kiana-vision-')));
  const textModel = { provider: 'fixture', id: 'local-chat', name: 'local-chat', input: ['text'] };
  const hostState = {
    sessionId: 's1',
    seq: 0,
    turn: undefined,
    history: [
      {
        entry_id: 'e-img',
        message: {
          role: 'toolResult',
          toolName: 'read',
          content: [
            { type: 'text', text: 'read image' },
            { type: 'image', data: 'AAA', mimeType: 'image/png' },
            { type: 'text', text: 'and vector' },
            { type: 'image', data: 'BBB', mimeType: 'image/svg+xml' },
          ],
          timestamp: 1,
        },
      },
    ],
    currentModel: { ...textModel, input: ['text'] },
    s2Model: { provider: 'fixture', id: 's2-text', name: 's2-text', input: ['text'] },
    visionModels: [
      { provider: 'fixture', id: 'local-vision', name: 'Local Vision' },
      { provider: 'fixture', id: 'local-vision-2', name: 'Local Vision 2' },
    ],
    modelGetGate: null,
    gatedModel: null,
    gatedCalls: 0,
    gatedResponded: 0,
    modelGetStatus: 200,
    modelGetCalls: 0,
    failedModelGets: 0,
    setMode: 'ok',
    breakSnapshotAfterSet: false,
    brokenSnapshotOnce: 0,
    modelSetCalls: [],
    previewCalls: [],
    putActiveCount: 0,
    prompts: [],
  };
  let stream;
  const view = () => ({
    session_id: hostState.sessionId,
    watermark_seq: hostState.seq,
    active_turn: hostState.turn,
    approvals: [],
    focus: { resolution: 'none', focus_epoch: 0 },
  });
  hostState.emit = (type, payload = {}) => {
    const frame = { kind: 'event', type, seq: ++hostState.seq, payload };
    stream?.write('data: ' + JSON.stringify(frame) + '\n\n');
  };
  const modelForSession = (sid) => (sid === 's2' ? hostState.s2Model : hostState.currentModel);
  const modelFromId = (provider, id) => ({
    provider,
    id,
    name: id,
    input: id.includes('vision') ? ['text', 'image'] : ['text'],
  });

  const server = createServer(async (request, response) => {
    let raw = '';
    for await (const part of request) raw += part;
    const url = new URL(request.url, 'http://local');
    if (url.searchParams.get('stream')) {
      startHostStream(response, hostState.seq);
      stream = response;
      return;
    }
    const json = (status, body) => {
      response.writeHead(status, { 'Content-Type': 'application/json' });
      response.end(JSON.stringify(body));
    };
    if (url.pathname !== '/rpc') {
      if (request.method === 'PUT' && url.pathname === '/api/v1/models/active') {
        hostState.putActiveCount++;
        return json(200, { configured: true, provider: 'fixture', model_id: 'local-chat' });
      }
      const rest = {
        '/api/v1/spaces': [{ space_id: 'space', root_path: root }],
        '/api/v1/models/active': { configured: true, provider: 'fixture', model_id: 'local-chat' },
        '/events/latest': { events: [] },
        '/extension/ui/pending': { requests: [] },
      };
      return json(rest[url.pathname] ? 200 : 404, rest[url.pathname] ?? {});
    }
    const call = JSON.parse(raw);
    const ok = (result) => json(200, { id: call.id, result });
    switch (call.method) {
      case 'hello':
        return ok({ protocol: 1 });
      case 'foreground.snapshot':
        if (hostState.brokenSnapshotOnce > 0) {
          hostState.brokenSnapshotOnce--;
          return json(503, {});
        }
        return ok(view());
      case 'session.planning.get':
        return ok(null);
      case 'config.get':
        return ok({ values: { editor: [] }, version: 1 });
      case 'sessions.messages':
        return ok({ items: hostState.history });
      case 'session.model.get': {
        hostState.modelGetCalls++;
        const sid = call.params.session_id;
        const gate = hostState.modelGetGate;
        if (gate) {
          const snapshotModel = hostState.gatedModel ?? modelForSession(sid);
          hostState.gatedCalls++;
          await gate.promise;
          hostState.gatedResponded++;
          return ok({ model: snapshotModel, visionModels: hostState.visionModels });
        }
        if (hostState.modelGetStatus !== 200) {
          hostState.failedModelGets++;
          return json(hostState.modelGetStatus, {});
        }
        return ok({ model: modelForSession(sid), visionModels: hostState.visionModels });
      }
      case 'session.model.set': {
        const { session_id: sid, provider, id } = call.params;
        hostState.modelSetCalls.push({ session_id: sid, provider, id });
        const mode = hostState.setMode;
        if (mode === 'busy') {
          return json(503, {
            id: call.id,
            error: {
              code: 'E_SESSION_BUSY',
              message: 'busy',
              data: { retry_after_ms: 250 },
            },
          });
        }
        if (mode === 'busy-flat') {
          return json(400, { code: 'E_SESSION_BUSY', data: { reason: '自定义忙原因' } });
        }
        if (mode === 'conflict') {
          return json(200, {
            id: call.id,
            error: { code: 'E_CONFLICT', message: 'conflict', data: { reason: '缺少 API 密钥' } },
          });
        }
        if (mode === 'invalid-model') {
          return json(400, {
            error: {
              code: 'E_INVALID_PARAMS',
              message: 'bad model',
              data: { reason: '该模型不是可用的对话模型。' },
            },
          });
        }
        if (mode === 'evil-reason') {
          return json(200, {
            id: call.id,
            error: {
              code: 'E_CONFLICT',
              message: 'conflict',
              data: { reason: 'bad\n\u0000reason ' + 'x'.repeat(500) },
            },
          });
        }
        const previous = hostState.currentModel;
        hostState.currentModel = modelFromId(provider, id);
        if (mode === 'drop-after-apply') {
          response.destroy();
          request.socket.destroy();
          return;
        }
        if (hostState.breakSnapshotAfterSet) hostState.brokenSnapshotOnce = 1;
        return ok({ model: hostState.currentModel, previous });
      }
      case 'session.image.preview': {
        hostState.previewCalls.push({
          session_id: call.params.session_id,
          entry_id: call.params.entry_id,
          block_index: call.params.block_index,
        });
        const entry = hostState.history.find((h) => h.entry_id === call.params.entry_id);
        const block = Array.isArray(entry?.message?.content)
          ? entry.message.content[call.params.block_index]
          : undefined;
        if (!entry || block?.type !== 'image') {
          return json(400, {
            id: call.id,
            error: {
              code: 'E_NOT_FOUND',
              message: 'no image at entry_id',
              data: { reason: '图片已不在当前上下文' },
            },
          });
        }
        if (call.params.block_index === 3) {
          return ok({ status: 'unsupported_format', reason: SVG_REASON });
        }
        return ok({ status: 'ok', dataUrl: LONG_DATA_URL, width: 64, height: 64 });
      }
      case 'session.prompt': {
        hostState.prompts.push(call.params.text);
        hostState.turn = { turn_id: 't1' };
        hostState.emit('run.accepted');
        const accepted_seq = hostState.seq;
        if (hostState.run) setImmediate(() => hostState.run());
        return ok({ turn_id: 't1', accepted_seq });
      }
      default:
        return ok(null);
    }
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
  const project = new Project(panel, root, 'Vision');
  panel.current = project;
  pickHandler = async (items) => items[0];
  t.after(async () => {
    await project.close();
    server.closeAllConnections();
    server.close();
    rmSync(root, { recursive: true, force: true });
  });
  await project.safe(() => project.connect());
  await waitFor(() => state.ready && !state.busy, 'The scripted Host never connected', 5000);
  await waitFor(() => state.sessionModelId === 'local-chat', 'Initial session model not loaded', 5000);
  return {
    project,
    hostState,
    state: () => state,
    row: (id = 'e-img') => state.messages.find((m) => m.id === id),
    send: (text) => project.safe(() => project.receive({ action: 'send', text })),
  };
}

test('request and rpc surface HostError codes and sanitized reasons over real HTTP', async (t) => {
  const { project, hostState } = await openVision(t);
  const attempt = async (mode) => {
    hostState.setMode = mode;
    try {
      await project.host.setSessionModel('s1', 'fixture', 'local-vision');
    } catch (err) {
      return err;
    }
    assert.fail('expected setSessionModel to reject in mode ' + mode);
  };

  const conflict = await attempt('conflict');
  assert(conflict instanceof HostError, String(conflict));
  assert.equal(conflict.code, 'E_CONFLICT');
  assert.equal(conflict.message, '缺少 API 密钥');

  const busy = await attempt('busy');
  assert(busy instanceof HostError);
  assert.equal(busy.code, 'E_SESSION_BUSY');
  assert.equal(busy.message, '当前仍有任务正在处理。');

  const busyFlat = await attempt('busy-flat');
  assert(busyFlat instanceof HostError);
  assert.equal(busyFlat.code, 'E_SESSION_BUSY');
  assert.equal(busyFlat.message, '自定义忙原因');

  const invalid = await attempt('invalid-model');
  assert(invalid instanceof HostError);
  assert.equal(invalid.code, 'E_INVALID_PARAMS');
  assert.equal(invalid.message, '该模型不是可用的对话模型。');

  const evil = await attempt('evil-reason');
  assert(evil instanceof HostError);
  assert(evil.message.length <= 200, evil.message);
  assert(!evil.message.includes('\n') && !evil.message.includes('\u0000'));
});

test('session model fetch never blocks refresh and decorates images once loaded', async (t) => {
  const { project, hostState, state, row } = await openVision(t);
  const gate = deferred();
  hostState.modelGetGate = gate;
  hostState.gatedModel = { provider: 'fixture', id: 'local-chat', name: 'local-chat', input: ['text'] };
  let finished = false;
  let watchdog;
  const p = project
    .safe(() => project.refresh())
    .then(() => {
      finished = true;
    });
  try {
    await Promise.race([
      p,
      new Promise((_, rej) => {
        watchdog = setTimeout(() => rej(new Error('refresh blocked on session.model.get')), 2000);
      }),
    ]);
  } finally {
    clearTimeout(watchdog);
  }
  assert.equal(finished, true);
  await waitFor(() => hostState.gatedCalls >= 1, 'gated session.model.get never started', 5000);
  hostState.modelGetGate = null;
  gate.resolve();
  await waitFor(
    () => row()?.imageNotice === '当前模型看不到这张图',
    'imageNotice missing after model.get resolved: ' + JSON.stringify(row()),
    5000,
  );
  assert.equal(row().images.length, 2);
  assert.equal(row().images[0].blockIndex, 1);
  assert.equal(row().images[1].blockIndex, 3);
  assert.equal(row().images[0].dataUrl, LONG_DATA_URL);
  assert.equal(row().images[1].dataUrl, undefined);
  assert(row().images[1].note.includes(SVG_REASON));
  assert.equal(state().visionAvailable, true);
  assert.equal(row().canSwitchVision, true);
});

test('evicted thumbnails show a cache-limit note instead of loading forever', async (t) => {
  const { project, hostState, state, row } = await openVision(t);
  await waitFor(
    () => row()?.images?.[0]?.dataUrl === LONG_DATA_URL && row()?.images?.[1]?.note?.includes(SVG_REASON),
    'initial thumbnails never settled',
    5000,
  );

  const originalHistory = hostState.history;
  hostState.sessionId = 's2';
  hostState.history = Array.from({ length: 65 }, (_, i) => ({
    entry_id: 'img-' + i,
    message: {
      role: 'toolResult',
      toolName: 'read',
      content: [{ type: 'image', data: 'AAA', mimeType: 'image/png' }],
      timestamp: i + 1,
    },
  }));
  const before = hostState.previewCalls.length;
  await project.safe(() => project.refresh());
  const imageRows = () => state().messages.flatMap((m) => m.images ?? []);
  await waitFor(
    () => {
      const imgs = imageRows();
      return (
        imgs.length === 65 &&
        imgs.filter((im) => im.dataUrl).length === 64 &&
        imgs.some((im) => !im.dataUrl && im.note?.includes('缓存上限'))
      );
    },
    '65 images did not settle to 64 cached thumbnails: ' +
      JSON.stringify(imageRows().map((im) => [im.entryId, !!im.dataUrl, im.note])),
    10000,
  );
  const imgs = imageRows();
  assert.equal(hostState.previewCalls.length - before, 65);
  const evicted = imgs.filter((im) => !im.dataUrl);
  assert.equal(evicted.length, 1);
  assert.match(evicted[0].entryId, /^img-[0-3]$/, 'oldest batch image should be evicted first');
  assert.ok(evicted[0].note && evicted[0].note !== '图片预览加载中…', String(evicted[0].note));
  assert.ok(evicted[0].note.includes('缓存上限'), evicted[0].note);
  for (const im of imgs) {
    if (im === evicted[0]) continue;
    assert.equal(im.dataUrl, LONG_DATA_URL, im.entryId);
    assert.equal(im.note, undefined, im.entryId);
  }

  // Evicted keys stay requested, so rescheduling must not spin on them.
  project.scheduleThumbnails();
  await new Promise((r) => setImmediate(r));
  await new Promise((r) => setImmediate(r));
  assert.equal(hostState.previewCalls.length - before, 65);

  // Switching sessions drops the eviction state together with the cache.
  hostState.history = originalHistory;
  hostState.sessionId = 's1';
  await project.safe(() => project.refresh());
  await waitFor(
    () => {
      const first = state().messages.find((m) => m.id === 'e-img');
      return (
        first?.images?.[0]?.dataUrl === LONG_DATA_URL && first?.images?.[1]?.note?.includes(SVG_REASON)
      );
    },
    'session switch did not reload thumbnails',
    5000,
  );
});

test('switching to a vision model and back is session-scoped and keeps original images', async (t) => {
  const { project, hostState, state, row } = await openVision(t);
  await waitFor(() => row()?.imageNotice === '当前模型看不到这张图', 'initial imageNotice missing', 5000);

  pickHandler = async (items) => items[1];
  await project.safe(() => project.receive({ action: 'switchVisionModel' }));
  assert.deepEqual(hostState.modelSetCalls.at(-1), {
    session_id: 's1',
    provider: 'fixture',
    id: 'local-vision-2',
  });
  assert.equal(hostState.putActiveCount, 0);
  await waitFor(() => row()?.imageNotice === undefined, 'imageNotice did not clear', 5000);
  assert.equal(row().images.length, 2);
  assert.equal(state().canSwitchBack, true);
  assert.equal(state().modelSwitchError, '');
  assert.equal(state().model, 'local-vision-2');

  await project.safe(() => project.receive({ action: 'switchModelBack' }));
  assert.deepEqual(hostState.modelSetCalls.at(-1), {
    session_id: 's1',
    provider: 'fixture',
    id: 'local-chat',
  });
  assert.equal(hostState.putActiveCount, 0);
  await waitFor(
    () => state().canSwitchBack === false && row()?.imageNotice === '当前模型看不到这张图',
    'switch back did not restore notice',
    5000,
  );
  assert.equal(state().model, 'local-chat');
  assert.ok(
    hostState.previewCalls.length > 0 &&
      hostState.previewCalls.every((c) => c.entry_id === 'e-img' && c.session_id === 's1'),
    JSON.stringify(hostState.previewCalls),
  );
  assert.equal(
    (
      await project.host.imagePreview('s1', 'missing-entry', 1).then(
        () => null,
        (e) => e.message,
      )
    ).includes('图片已不在当前上下文'),
    true,
  );
  assert.equal(row().images.length, 2);
});

test('a new stream reads the same session model without waiting for the old stream', async (t) => {
  const { project, hostState, state } = await openVision(t);
  const gate = deferred();
  hostState.modelGetGate = gate;
  try {
    await project.refresh();
    await waitFor(() => hostState.gatedCalls === 1, 'old stream did not request the model');
    const oldRead = project.modelRpcInflight.done;
    hostState.modelGetGate = null;
    hostState.currentModel = hostState.s2Model;
    const reads = hostState.modelGetCalls;
    assert.equal(await project.host.resync((id) => id === hostState.sessionId), true);
    await waitFor(
      () => state().ready && state().sessionModelId === hostState.currentModel.id,
      'new stream did not read the current model',
    );
    assert.equal(hostState.modelGetCalls, reads + 1);
    gate.resolve();
    await oldRead;
    assert.equal(state().sessionModelId, hostState.currentModel.id);
  } finally {
    gate.resolve();
  }
});

test('late model.get response from a previous session is discarded', async (t) => {
  const { project, hostState, state } = await openVision(t);
  const gate = deferred();
  hostState.gatedModel = { provider: 'fixture', id: 's1-old-model', name: 's1-old-model', input: ['text'] };
  hostState.modelGetGate = gate;
  await project.safe(() => project.refresh());
  await waitFor(() => hostState.gatedCalls >= 1, 's1 gated model.get did not start', 5000);

  hostState.sessionId = 's2';
  hostState.s2Model = { provider: 'fixture', id: 's2-text', name: 's2-text', input: ['text'] };
  hostState.modelGetGate = null;
  await project.safe(() => project.refresh());
  await waitFor(() => state().sessionModelId === 's2-text', 's2 model did not load', 5000);
  assert.equal(state().canSwitchBack, false);

  gate.resolve();
  await waitFor(() => hostState.gatedResponded >= 1, 's1 gated response was not sent', 5000);
  await project.host.sessionModel('s2').catch(() => {});
  await new Promise((r) => setImmediate(r));
  await project.host.sessionModel('s2').catch(() => {});
  await new Promise((r) => setImmediate(r));
  assert.equal(state().sessionModelId, 's2-text');
});

test('model switch failures explain the reason and reconcile uncertain results', async (t) => {
  await t.test('conflict reason is shown verbatim without touching state.error', async (t) => {
    const { project, hostState, state } = await openVision(t);
    hostState.setMode = 'conflict';
    pickHandler = async (items) => items[1];
    await project.safe(() => project.receive({ action: 'switchVisionModel' }));
    assert.equal(state().modelSwitchError, '模型未能切换：缺少 API 密钥');
    assert(!state().modelSwitchError.includes('原模型未变'));
    assert(!state().error.includes('模型未能切换'));
    assert.equal(state().sessionModelId, 'local-chat');
    assert.equal(state().canSwitchBack, false);
  });

  await t.test('session busy maps to busy explanation', async (t) => {
    const { project, hostState, state } = await openVision(t);
    hostState.setMode = 'busy';
    await project.safe(() => project.receive({ action: 'switchVisionModel' }));
    assert.equal(state().modelSwitchError, '当前仍有任务正在处理，模型未切换。');
    assert.equal(state().sessionModelId, 'local-chat');
  });

  await t.test('dropped response after apply reports uncertainty and converges', async (t) => {
    const { project, hostState, state } = await openVision(t);
    hostState.setMode = 'drop-after-apply';
    pickHandler = async (items) => items[1];
    await project.safe(() => project.receive({ action: 'switchVisionModel' }));
    assert.equal(state().modelSwitchError, '未能确认切换结果，请查看最新模型状态。');
    assert(!state().modelSwitchError.includes('原模型未变'));
    await waitFor(
      () =>
        state().sessionModelId === 'local-vision-2' &&
        state().modelSwitchError === '未能确认切换结果，请查看最新模型状态。',
      'model did not converge to applied target: ' + JSON.stringify(state().sessionModelId),
      5000,
    );
  });

  await t.test('failed refresh after a successful switch keeps switch success', async (t) => {
    const { project, hostState, state } = await openVision(t);
    hostState.breakSnapshotAfterSet = true;
    pickHandler = async (items) => items[1];
    await project.safe(() => project.receive({ action: 'switchVisionModel' }));
    assert.equal(state().modelSwitchError, '');
    assert.equal(state().error, '');
    await waitFor(() => state().sessionModelId === 'local-vision-2', 'local switch not applied', 5000);
    assert.equal(state().modelSwitchError, '');
    assert.equal(state().error, '');
  });

  await t.test('background session.model.get failure does not write errors', async (t) => {
    const { project, hostState, state } = await openVision(t);
    const errorBefore = state().error;
    const switchErrorBefore = state().modelSwitchError;
    hostState.modelGetStatus = 500;
    await project.safe(() => project.refresh());
    await waitFor(() => hostState.failedModelGets >= 1, 'failing model.get never requested', 5000);
    await project.host.sessionModel('s1').catch(() => {});
    await new Promise((r) => setImmediate(r));
    assert.equal(state().modelSwitchError, switchErrorBefore);
    assert.equal(state().modelSwitchError, '');
    assert.equal(state().error, errorBefore);
  });
});

test('provider_error run.failed keeps its row and does not hand back the prompt', async (t) => {
  const { project, hostState, state, send } = await openVision(t);
  hostState.run = () => {
    hostState.turn = undefined;
    hostState.emit('run.failed', { error: { code: 'authentication_failed' } });
  };
  await send('draft text');
  await waitFor(() => state().unsent, 'auth failure did not return the draft', 5000);
  await waitFor(() => !state().busy, 'auth failure did not settle the turn', 5000);
  assert.equal(state().unsent.text, 'draft text');
  assert.match(state().error, /没有可用的凭据/);

  // A second message: started, then provider_error arrives. The failed model
  // request has its own row in history, so the draft must not be handed back.
  hostState.history.push(
    { entry_id: 'u-prov', message: { role: 'user', content: 'draft with image', timestamp: 2 } },
    {
      entry_id: 'a-prov',
      message: {
        role: 'assistant',
        content: '',
        errorMessage: '401 image model does not support image',
        timestamp: 3,
      },
    },
  );
  hostState.run = () => {
    hostState.emit('run.started');
    hostState.turn = undefined;
    hostState.emit('run.failed', { error: { code: 'provider_error' } });
    hostState.emit('run.settled', {});
  };
  await send('draft with image');
  await waitFor(
    () => state().messages.some((m) => m.id === 'a-prov') && !state().busy,
    'provider error assistant row missing',
    5000,
  );
  await project.host.rpc('config.get', { key: 'editor' });
  await new Promise((r) => setImmediate(r));
  const errorRow = state().messages.find((m) => m.id === 'a-prov');
  assert.equal(errorRow.text, AUTH_TEXT);
  assert(!errorRow.text.includes('请检查上游'));
  assert.equal(state().unsent, undefined);
});

test('fallback switch names the real model and reason next to the answer', async (t) => {
  const { hostState, state, send } = await openVision(t);
  hostState.history.push({
    entry_id: 'u-fb',
    message: { role: 'user', content: 'hello', timestamp: 10 },
  });
  hostState.run = () => {
    hostState.emit('run.started');
    hostState.emit('run.model_switched', {
      from: 'local-chat',
      to: 'backup-model',
      reason: 'insufficient_balance',
      attempts: 1,
      warning: '主模型余额不足，这次由备用模型回答',
    });
    hostState.history.push({
      entry_id: 'a-fb',
      message: { role: 'assistant', content: '备用回答', timestamp: 11 },
    });
    hostState.turn = undefined;
    hostState.emit('run.finished');
    hostState.emit('run.settled', {});
  };
  await send('hello');
  await waitFor(() => state().fallbackNotice && !state().busy, 'fallback notice was not shown', 5000);
  assert.equal(state().fallbackNotice, '主模型余额不足，这次由备用模型回答（实际模型：backup-model）');
  assert(state().messages.some((m) => m.id === 'a-fb' && m.text === '备用回答'));
});

function fakeDom() {
  const make = (tag, namespaceURI = null) => {
    const el = {
      tagName: tag,
      namespaceURI: namespaceURI || '',
      children: [],
      parentNode: null,
      className: '',
      textContent: '',
      src: '',
      alt: '',
      type: '',
      id: '',
      hidden: false,
      open: false,
      style: {},
      dataset: {},
      classList: { add() {}, remove() {}, toggle() {} },
      setAttribute(k, v) {
        this[k] = String(v);
      },
      getAttribute() {
        return null;
      },
      append(...nodes) {
        for (const raw of nodes) {
          const n =
            raw && typeof raw === 'object'
              ? raw
              : { nodeType: 3, tagName: '', textContent: String(raw), children: [], parentNode: null };
          if (n.parentNode) {
            const sibs = n.parentNode.children;
            const at = sibs.indexOf(n);
            if (at >= 0) sibs.splice(at, 1);
          }
          n.parentNode = el;
          el.children.push(n);
        }
      },
      appendChild(n) {
        el.append(n);
        return n;
      },
      insertBefore(n, ref) {
        if (n.parentNode) {
          const sibs = n.parentNode.children;
          const at = sibs.indexOf(n);
          if (at >= 0) sibs.splice(at, 1);
        }
        const idx = ref ? el.children.indexOf(ref) : -1;
        if (idx < 0) el.children.push(n);
        else el.children.splice(idx, 0, n);
        n.parentNode = el;
        return n;
      },
      remove() {
        if (this.parentNode) {
          const sibs = this.parentNode.children;
          const at = sibs.indexOf(this);
          if (at >= 0) sibs.splice(at, 1);
          this.parentNode = null;
        }
      },
      replaceChildren(...nodes) {
        for (const c of el.children) c.parentNode = null;
        el.children = [];
        el.append(...nodes);
      },
      addEventListener() {},
      removeEventListener() {},
    };
    Object.defineProperties(el, {
      firstChild: {
        get() {
          return el.children[0] ?? null;
        },
      },
      nextSibling: {
        get() {
          if (!el.parentNode) return null;
          const sibs = el.parentNode.children;
          return sibs[sibs.indexOf(el) + 1] ?? null;
        },
      },
    });
    return el;
  };
  return {
    document: {
      createElement: (tag) => make(tag),
      createElementNS: (ns, tag) => make(tag, ns),
    },
    make,
  };
}

function walk(root) {
  const out = [];
  const visit = (n) => {
    out.push(n);
    for (const c of n.children ?? []) visit(c);
  };
  visit(root);
  return out;
}

function textOf(root) {
  return walk(root)
    .map((n) => n.textContent || '')
    .join(' ');
}

test('conversation view renders thumbnails, notes, notice and vision switch button', () => {
  const src = readFileSync(new URL('../extension/media/conversation.js', import.meta.url), 'utf8');
  const dom = fakeDom();
  const sandbox = {
    document: dom.document,
    navigator: { clipboard: { writeText: async () => {} } },
    console,
    setTimeout,
    clearTimeout,
    URL,
  };
  vm.runInNewContext(src + '\nthis.__cv = conversationView;', sandbox);
  const host = dom.make('div');
  const posted = [];
  const render = sandbox.__cv(host, (action, extra) => posted.push([action, extra]));

  render(
    [
      {
        id: 'm1',
        role: 'tool',
        purpose: 'read',
        text: 'ok',
        images: [
          { entryId: 'e', blockIndex: 1, dataUrl: LONG_DATA_URL },
          { entryId: 'e', blockIndex: 3, note: SVG_REASON },
        ],
        imageNotice: '当前模型看不到这张图',
        canSwitchVision: true,
      },
    ],
    'scope1',
  );
  const imgs = walk(host).filter((n) => n.tagName === 'img');
  assert.equal(imgs.length, 1);
  assert.equal(imgs[0].src, LONG_DATA_URL);
  const text = textOf(host);
  assert(text.includes('图片 2 张'), text);
  assert(text.includes('当前模型看不到这张图'), text);
  assert(text.includes(SVG_REASON), text);
  const buttons = walk(host).filter(
    (n) => n.tagName === 'button' && n.textContent === '换一个能看图的模型',
  );
  assert.equal(buttons.length, 1);
  buttons[0].onclick();
  assert.equal(posted.at(-1)[0], 'switchVisionModel');

  // Switching model updates the same row id: notice and button go away, image stays.
  render(
    [
      {
        id: 'm1',
        role: 'tool',
        purpose: 'read',
        text: 'ok',
        images: [
          { entryId: 'e', blockIndex: 1, dataUrl: LONG_DATA_URL },
          { entryId: 'e', blockIndex: 3, note: SVG_REASON },
        ],
        canSwitchVision: false,
      },
    ],
    'scope1',
  );
  const text2 = textOf(host);
  assert(text2.includes('图片 2 张'), text2);
  assert(!text2.includes('当前模型看不到这张图'), text2);
  assert.equal(walk(host).filter((n) => n.tagName === 'img').length, 1);
  assert(!walk(host).some((n) => n.textContent === '换一个能看图的模型'));

  // Pure non-renderable image (no dataUrl): no img tag, only its reason note.
  const host2 = dom.make('div');
  const render2 = sandbox.__cv(host2, () => {});
  render2(
    [{ id: 'm2', role: 'user', text: '', images: [{ entryId: 'e2', blockIndex: 0, note: SVG_REASON }] }],
    'scope1',
  );
  assert.equal(walk(host2).filter((n) => n.tagName === 'img').length, 0);
  assert(textOf(host2).includes(SVG_REASON));

  // A partial answer keeps its text and folds the sanitized raw error under 错误详情.
  const host3 = dom.make('div');
  const render3 = sandbox.__cv(host3, () => {});
  render3(
    [
      {
        id: 'm3',
        role: 'assistant',
        text: '半截回答',
        errorText: SERVICE_TEXT,
        errorDetail: 'HTTP 503: bad sk-***',
      },
    ],
    'scope1',
  );
  const rendered = textOf(host3);
  assert(rendered.includes('半截回答'), rendered);
  assert(rendered.includes(SERVICE_TEXT), rendered);
  assert(rendered.includes('错误详情'), rendered);
  assert(rendered.includes('HTTP 503: bad sk-***'), rendered);
  const details = walk(host3).find((n) => n.tagName === 'details');
  assert.equal(details?.className, 'message-error-detail');
  assert.equal(details.open, false);
});

test('an empty visionModels list clears visionAvailable and switch reports config hint', async (t) => {
  const { project, hostState, state, row } = await openVision(t);
  await waitFor(() => row()?.imageNotice === '当前模型看不到这张图', 'initial imageNotice missing', 5000);
  assert.equal(state().visionAvailable, true);
  assert.equal(state().hasVisionModels, true);
  hostState.visionModels = [];
  const getsBefore = hostState.modelGetCalls;
  await project.host.sessionModel('s1').catch(() => {});
  await project.safe(() => project.refresh());
  await waitFor(
    () =>
      hostState.modelGetCalls > getsBefore &&
      state().visionAvailable === false &&
      state().hasVisionModels === false &&
      project.sessionModel?.visionModels?.length === 0,
    'visionAvailable not cleared with empty visionModels',
    5000,
  );
  assert.equal(row().canSwitchVision, false);
  await project.safe(() => project.receive({ action: 'switchVisionModel' }));
  assert.ok(state().modelSwitchError.includes('配置支持图片的模型'), state().modelSwitchError);
  assert.equal(hostState.modelSetCalls.length, 0);
});

test('panel.js shows vision switch buttons, error text and posts actions (vm)', () => {
  const elements = new Map();
  const element = (id) => {
    if (!elements.has(id)) {
      elements.set(id, {
        id,
        hidden: false,
        textContent: '',
        value: '',
        innerHTML: '',
        scrollTop: 0,
        scrollHeight: 0,
        clientHeight: 0,
        children: [],
        style: {},
        dataset: {},
        addEventListener() {},
        setAttribute() {},
        removeAttribute() {},
        append(...nodes) {
          this.children.push(...nodes);
        },
        replaceChildren(...nodes) {
          this.children = nodes;
        },
        focus() {},
      });
    }
    return elements.get(id);
  };
  const posted = [];
  let messageHandler;
  const sandbox = {
    console,
    Option: class {
      constructor(label, value) {
        this.label = label;
        this.value = value;
      }
    },
    Event: class {},
    requestAnimationFrame: (cb) => cb(),
    acquireVsCodeApi: () => ({ postMessage: (m) => posted.push(m) }),
    providerEditor: () => ({ state() {}, update() {}, clear() {} }),
    conversationView: () => () => {},
    renderPlanning: () => {},
    document: Object.assign(new EventTarget(), {
      hidden: false,
      getElementById: (id) => element(id),
      createElement: (tag) => ({ ...element('__anon_' + Math.random()), tagName: tag.toUpperCase() }),
      querySelectorAll: () => [],
    }),
    window: {
      addEventListener: (type, fn) => {
        if (type === 'message') messageHandler = fn;
      },
    },
  };
  vm.createContext(sandbox);
  vm.runInContext(readFileSync(new URL('../extension/media/panel.js', import.meta.url), 'utf8'), sandbox, {
    filename: 'panel.js',
  });
  const emit = (extra) =>
    messageHandler({
      data: {
        action: 'state',
        scope: 's',
        mode: 'agent',
        ready: true,
        folder: '/tmp',
        model: 'text-model',
        messages: [],
        tickets: [],
        changes: [],
        approvals: [],
        reviewTurns: [],
        reviewSelected: '',
        projects: [{ name: 'p', scope: 's' }],
        ...extra,
      },
    });

  emit({ visionAvailable: true, canSwitchBack: false, modelSwitchError: '' });
  assert.equal(element('visionModel').hidden, false);
  assert.equal(element('modelBack').hidden, true);
  assert.equal(element('modelSwitchError').hidden, true);
  assert.equal(element('fallbackNotice').hidden, true);
  emit({
    visionAvailable: false,
    canSwitchBack: false,
    modelSwitchError: '',
    fallbackNotice: '主模型余额不足，这次由备用模型回答（实际模型：backup-model）',
  });
  assert.equal(element('fallbackNotice').hidden, false);
  assert.ok(element('fallbackNotice').textContent.includes('backup-model'));
  element('visionModel').onclick();
  assert.equal(posted.at(-1).action, 'switchVisionModel');

  emit({
    visionAvailable: false,
    canSwitchBack: true,
    modelSwitching: false,
    modelSwitchError: '没有可用的图片模型，请先在设置中配置支持图片的模型。',
  });
  assert.equal(element('visionModel').hidden, true);
  assert.equal(element('modelBack').hidden, false);
  assert.equal(element('modelSwitchError').hidden, false);
  assert.ok(element('modelSwitchError').textContent.includes('支持图片的模型'));
  element('modelBack').onclick();
  assert.equal(posted.at(-1).action, 'switchModelBack');

  for (const [id, typed] of [
    [101, ''],
    [102, 'B 的新草稿'],
  ]) {
    emit({ conversationId: 's1' });
    element('prompt').value = 'A 的原文 ' + id;
    element('send').onclick();
    assert.equal(posted.at(-1).action, 'send');
    assert.equal(posted.at(-1).conversationId, 's1');
    assert.equal(posted.at(-1).mode, 'agent');
    emit({ conversationId: 's2' });
    element('prompt').value = typed;
    emit({ conversationId: 's2' });
    assert.equal(element('prompt').value, typed);
    emit({ conversationId: 's1', unsent: { id, text: 'A 的原文 ' + id } });
    assert.equal(element('prompt').value, 'A 的原文 ' + id);
    emit({ conversationId: 's2' });
    assert.equal(element('prompt').value, typed);
  }

  const visibility = (hidden) => {
    sandbox.document.hidden = hidden;
    sandbox.document.dispatchEvent(new Event('visibilitychange'));
  };
  visibility(true);
  visibility(false);
  assert.equal(element('prompt').value, 'B 的新草稿');
  assert.equal(element('prompt').disabled, false);

  emit({ mode: 'work', workEpoch: 1, workDraft: 'desk-a' });
  assert.equal(element('prompt').disabled, false);
  visibility(true);
  assert.equal(element('prompt').disabled, true);
  visibility(false);
  assert.equal(element('prompt').disabled, true);
  emit({ mode: 'work', workEpoch: 2, workDraft: 'desk-b' });
  assert.equal(element('prompt').disabled, false);
});
