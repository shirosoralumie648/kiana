// Issue #244 Desk model switching, image thumbnails and failure reasons.
// Zero browser/Chrome dependency: Part A runs the real desk-kit.js + desk.js in node:vm,
// Part B runs against the real `kiana work --web` HTTP server.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { readdir, readFile, stat, writeFile } from 'node:fs/promises';
import { createServer as createNetServer } from 'node:net';
import { dirname, join } from 'node:path';
import test from 'node:test';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';
import { deflateSync } from 'node:zlib';
import { fixture } from './personal_desk_fixture.mjs';

const REPO_ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const DESK_DIR = join(REPO_ROOT, 'crates/kiana-server/src/daemon/desk');
const KIT_SRC = readFileSync(join(DESK_DIR, 'desk-kit.js'), 'utf8');
const DESK_SRC = readFileSync(join(DESK_DIR, 'desk.js'), 'utf8');
const INDEX_HTML = readFileSync(join(DESK_DIR, 'index.html'), 'utf8');

if (!process.env.KIANA_TEST_BIN) {
  throw new Error('KIANA_TEST_BIN must point to the kiana binary for desk image tests');
}

const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c >>> 0;
  }
  return table;
})();

function crc32(buf) {
  let c = 0xffffffff;
  for (const b of buf) c = CRC_TABLE[(c ^ b) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length);
  const typeAndData = Buffer.concat([Buffer.from(type, 'ascii'), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(typeAndData));
  return Buffer.concat([len, typeAndData, crc]);
}

function noisePng(width, height) {
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8;
  ihdr[9] = 2;
  const stride = width * 3 + 1;
  const raw = Buffer.alloc(stride * height);
  let state = 0x24412345;
  for (let y = 0; y < height; y++) {
    const row = y * stride;
    raw[row] = 0;
    for (let x = 0; x < width * 3; x++) {
      state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
      raw[row + 1 + x] = state >>> 24;
    }
  }
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', deflateSync(raw)),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
}

async function closedPortBaseUrl() {
  const server = createNetServer();
  await new Promise((ok, fail) => server.once('error', fail).listen(0, '127.0.0.1', ok));
  const { port } = server.address();
  await new Promise(ok => server.close(ok));
  return `http://127.0.0.1:${port}/v1`;
}

async function newestJsonl(dir) {
  const found = [];
  async function walk(current) {
    for (const entry of await readdir(current, { withFileTypes: true })) {
      const full = join(current, entry.name);
      if (entry.isDirectory()) await walk(full);
      else if (entry.isFile() && full.endsWith('.jsonl')) {
        found.push([((await stat(full)).mtimeMs), full]);
      }
    }
  }
  await walk(dir);
  assert.ok(found.length > 0, `no .jsonl under ${dir}`);
  found.sort((a, b) => b[0] - a[0]);
  return found[0][1];
}

function deferred() {
  let resolve;
  const promise = new Promise(r => { resolve = r; });
  return { promise, resolve };
}

function textOf(el) {
  if (!el) return '';
  let out = el.textContent || '';
  for (const child of el.children || []) out += textOf(child);
  return out;
}

function findAll(el, pred, acc = []) {
  if (!el) return acc;
  if (pred(el)) acc.push(el);
  for (const child of el.children || []) findAll(child, pred, acc);
  return acc;
}

function deskVmSandbox() {
  const byId = new Map();
  const byTag = new Map();
  let optionCreates = 0;
  let imgCreates = 0;
  let activeElement = null;

  const makeEl = tag => {
    const tagName = String(tag || 'div').toUpperCase();
    const el = {
      tagName,
      nodeName: tagName,
      children: [],
      childNodes: [],
      parentNode: null,
      value: '',
      textContent: '',
      className: '',
      src: '',
      alt: '',
      id: '',
      title: '',
      type: '',
      placeholder: '',
      href: '',
      hidden: false,
      disabled: false,
      open: false,
      checked: false,
      dataset: {},
      style: { setProperty() {}, removeProperty() {} },
      classList: {
        _s: new Set(),
        add(c) { this._s.add(c); },
        remove(c) { this._s.delete(c); },
        toggle(c, force) {
          const next = force === undefined ? !this._s.has(c) : !!force;
          if (next) this._s.add(c); else this._s.delete(c);
          return next;
        },
        contains(c) { return this._s.has(c); },
      },
      setAttribute(k, v) { if (k === 'value') el.value = v; el[k] = String(v); },
      removeAttribute(k) { delete el[k]; },
      getAttribute(k) { return el[k] ?? null; },
      hasAttribute(k) { return k in el; },
      append(...ns) {
        for (const n of ns) {
          if (n && typeof n === 'object') {
            n.parentNode = el;
            el.children.push(n);
            el.childNodes.push(n);
          } else {
            el.textContent += String(n);
          }
        }
      },
      appendChild(n) { el.append(n); return n; },
      insertBefore(n, ref) {
        if (n && typeof n === 'object') n.parentNode = el;
        const i = el.childNodes.indexOf(ref);
        if (i >= 0) {
          el.childNodes.splice(i, 0, n);
          const j = el.children.indexOf(ref);
          if (j >= 0) el.children.splice(j, 0, n);
          else el.children.push(n);
        } else {
          el.append(n);
        }
        return n;
      },
      replaceChildren(...ns) {
        for (const c of el.children) c.parentNode = null;
        el.children = [];
        el.childNodes = [];
        el.textContent = '';
        el.append(...ns);
      },
      remove() {
        if (el.parentNode) {
          el.parentNode.children = el.parentNode.children.filter(c => c !== el);
          el.parentNode.childNodes = el.parentNode.childNodes.filter(c => c !== el);
          el.parentNode = null;
        }
      },
      addEventListener() {},
      removeEventListener() {},
      focus() { activeElement = el; },
      blur() { if (activeElement === el) activeElement = null; },
      click() { if (typeof el.onclick === 'function') el.onclick({ preventDefault() {} }); },
      scrollIntoView() {},
      querySelector: () => null,
      querySelectorAll: () => [],
      closest: () => null,
      showModal() {},
      close() {},
      select() {},
    };
    return el;
  };

  const doc = {
    get activeElement() { return activeElement; },
    set activeElement(v) { activeElement = v; },
    hidden: false,
    createElement(tag) {
      if (tag === 'option') optionCreates++;
      if (tag === 'img') imgCreates++;
      return makeEl(tag);
    },
    createElementNS(_, tag) { return makeEl(tag); },
    addEventListener() {},
    removeEventListener() {},
    querySelectorAll: () => [],
    querySelector(sel) {
      if (typeof sel !== 'string') return null;
      if (sel.startsWith('#') && !/[\s.\[]/.test(sel)) {
        const id = sel.slice(1);
        if (!byId.has(id)) {
          const el = makeEl('div');
          el.id = id;
          byId.set(id, el);
        }
        return byId.get(id);
      }
      if (sel === '#composer textarea') {
        if (!byId.has('composer-textarea')) {
          const el = makeEl('textarea');
          el.id = 'composer-textarea';
          byId.set('composer-textarea', el);
        }
        return byId.get('composer-textarea');
      }
      if (/^[a-zA-Z][a-zA-Z0-9-]*$/.test(sel)) {
        const tag = sel.toLowerCase();
        if (!byTag.has(tag)) byTag.set(tag, makeEl(tag));
        return byTag.get(tag);
      }
      return null;
    },
  };
  doc.body = makeEl('body');
  doc.documentElement = makeEl('html');

  for (const m of INDEX_HTML.matchAll(/<([a-zA-Z0-9-]+)\b[^>]*\bid="([^"]+)"/g)) {
    const el = makeEl(m[1]);
    el.id = m[2];
    byId.set(m[2], el);
  }
  for (const m of INDEX_HTML.matchAll(/\bid="([^"]+)"[^>]*>/g)) {
    if (!byId.has(m[1])) {
      const el = makeEl('div');
      el.id = m[1];
      byId.set(m[1], el);
    }
  }

  const widgetStub = {
    open() {}, close() {}, update() {}, clear() {}, reset() {},
    home() {}, openRun() {}, render() {}, show() {}, routeMessage: () => null,
    settings: { open() {}, close() {} },
  };
  const location = { hash: '', href: 'http://127.0.0.1/' };
  const sandbox = {
    document: doc,
    window: {
      addEventListener() {}, removeEventListener() {}, location,
      matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    },
    location,
    history: { replaceState() {}, pushState() {} },
    navigator: { userAgent: 'node', language: 'zh-CN' },
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    innerWidth: 1200,
    innerHeight: 800,
    fetch: (url, opts) => sandbox.fetchImpl(url, opts),
    fetchImpl: () => new Promise(() => {}),
    setTimeout: () => 1,
    clearTimeout() {},
    setInterval: () => 1,
    clearInterval() {},
    requestAnimationFrame: () => 1,
    cancelAnimationFrame() {},
    AbortSignal,
    AbortController,
    URL,
    Blob,
    TextEncoder,
    TextDecoder,
    console,
    CustomEvent: class {},
    Event: class {},
    setupSettings: () => widgetStub,
    setupProjectReply: () => widgetStub,
    setupDevices: () => widgetStub,
    setupDispatch: () => widgetStub,
    setupBrief: () => widgetStub,
    setupWork: () => widgetStub,
  };
  vm.createContext(sandbox);
  const epilogue = `
globalThis.__deskTest = {
  controls,
  switchDeskModel,
  switchBackDeskModel,
  getView: () => view,
  setView: (v) => { view = v; },
  getState: () => ({ localWarning, previousDeskModel, modelSwitchError, modelSwitching }),
  setWarning: (w) => { localWarning = w; },
  setSecret: (v) => { secret = v; },
  setRefreshImpl: (fn) => { refreshImpl = fn; },
};
`;
  vm.runInContext(KIT_SRC + '\n' + DESK_SRC + '\n' + epilogue, sandbox, { filename: 'desk-bundle.js' });
  const $ = sel => doc.querySelector(sel);
  return {
    sandbox,
    doc,
    $,
    api: sandbox.__deskTest,
    counts: () => ({ optionCreates, imgCreates }),
  };
}

function baseDeskView() {
  const options = [
    { provider: 'fixture', id: 'pm-test', label: 'pm-test · fixture', vision: false },
    { provider: 'fixture', id: 'pm-vision', label: 'pm-vision · fixture', vision: true },
    { provider: 'other', id: 'third', label: 'third · other', vision: true },
  ];
  return {
    revision: 5,
    model: 'pm-test',
    pending: null,
    problem: null,
    modelInfo: { ...options[0], name: 'pm-test' },
    modelOptions: options,
    imageCount: 0,
    imageItems: [],
  };
}

test('desk VM: model select keeps DOM identity and focus selection across refreshes', () => {
  const env = deskVmSandbox();
  const { api, doc, $, counts } = env;
  const view = baseDeskView();
  api.setView(view);
  api.controls();

  const select = $('#model-select');
  const beforeCount = counts().optionCreates;
  const beforeChildren = select.children.slice();
  assert.equal(beforeChildren.length, 3);
  assert.equal(select.value, '0');
  assert.equal($('#model-vision').hidden, false);

  select.focus();
  select.value = '2';
  for (let i = 0; i < 5; i++) {
    api.setView({ ...view, revision: view.revision + i + 1, pending: i % 2 ? 'running' : null, imageCount: i });
    api.controls();
  }
  assert.equal(counts().optionCreates, beforeCount, 'unchanged options must not recreate <option>');
  assert.equal(select.children.length, beforeChildren.length);
  for (let i = 0; i < beforeChildren.length; i++) {
    assert.equal(select.children[i], beforeChildren[i], 'option node identity preserved');
  }
  assert.equal(select.value, '2', 'focused select keeps user choice');
  assert.equal(doc.activeElement, select);

  select.blur();
  api.setView({ ...view, modelInfo: { ...view.modelOptions[1], name: 'Vision' } });
  api.controls();
  assert.equal(select.value, '1', 'blurred select syncs to active model');
  assert.equal(counts().optionCreates, beforeCount, 'still no option churn');
});

test('desk VM: provider problem takes priority over local warning and restores afterwards', () => {
  const { api, $ } = deskVmSandbox();
  api.setView(baseDeskView());
  api.setWarning('本地警告');
  api.controls();
  assert.equal($('#notice').textContent, '本地警告');
  assert.equal($('#notice').hidden, false);

  const reason = '密钥无效或没有权限；请重新填写 API 密钥后重试。';
  api.setView({ ...baseDeskView(), problem: reason });
  api.controls();
  assert.equal($('#notice').textContent, reason);
  assert.equal($('#notice').hidden, false);

  api.setView({ ...baseDeskView(), problem: null });
  api.controls();
  assert.equal($('#notice').textContent, '本地警告');
});

test('desk VM: forward switch and switch back update model and previous target without touching settings', async () => {
  const { api, $, sandbox } = deskVmSandbox();
  const calls = [];
  sandbox.fetchImpl = async (url, opts) => {
    calls.push({ url: String(url), opts });
    assert.ok(String(url).endsWith('/api/model'), `unexpected fetch: ${url}`);
    const body = JSON.parse(opts.body);
    const isBack = body.id === 'pm-test';
    return {
      ok: true,
      status: 200,
      json: async () => ({
        revision: body.revision + 1,
        model: body.id,
        previous: isBack
          ? { provider: 'fixture', id: 'pm-vision' }
          : { provider: 'fixture', id: 'pm-test' },
      }),
      text: async () => '',
    };
  };
  const view = baseDeskView();
  api.setView(view);
  api.controls();

  const nextVision = { provider: 'fixture', id: 'pm-vision', vision: true, name: 'Vision' };
  api.setRefreshImpl(async () => {
    const cur = api.getView();
    api.setView({ ...cur, revision: cur.revision + 1, modelInfo: nextVision, model: 'pm-vision' });
  });

  await api.switchDeskModel('fixture', 'pm-vision');
  let posts = calls.filter(c => c.url.endsWith('/api/model'));
  assert.equal(posts.length, 1);
  assert.equal(posts[0].opts.method, 'POST');
  assert.deepEqual(JSON.parse(posts[0].opts.body), { revision: 5, provider: 'fixture', id: 'pm-vision' });
  assert.equal(posts[0].opts.headers['Content-Type'], 'application/json');
  assert.ok(!JSON.stringify(posts[0]).includes('LIVESECRET'));
  assert.deepEqual(JSON.parse(JSON.stringify(api.getState().previousDeskModel)), { provider: 'fixture', id: 'pm-test' });
  assert.equal($('#model-back').hidden, false);
  assert.equal($('#model-switch-error').hidden, true);

  api.setRefreshImpl(async () => {
    const cur = api.getView();
    api.setView({ ...cur, revision: cur.revision + 1, modelInfo: { ...view.modelOptions[0], name: 'pm-test' }, model: 'pm-test' });
  });
  await api.switchBackDeskModel();
  posts = calls.filter(c => c.url.endsWith('/api/model'));
  assert.equal(posts.length, 2);
  assert.deepEqual(JSON.parse(posts[1].opts.body), { revision: 6, provider: 'fixture', id: 'pm-test' });
  assert.equal(api.getState().previousDeskModel, null);
  assert.equal($('#model-back').hidden, true);
  assert.ok(!calls.some(c => c.url.includes('/api/settings')), 'never touches global settings');
});

test('desk VM: focused select restores current model when switch fails', async () => {
  const { api, doc, $, counts, sandbox } = deskVmSandbox();
  const view = baseDeskView();
  api.setView(view);
  api.controls();
  const select = $('#model-select');
  const beforeOptionCreates = counts().optionCreates;
  select.focus();
  select.value = '2';
  sandbox.fetchImpl = async () => ({
    ok: false,
    status: 409,
    text: async () => 'E_CONFLICT: revision mismatch',
    json: async () => ({}),
  });
  await api.switchDeskModel('other', 'third');
  assert.equal(select.value, '0', 'failed switch restores select to current model even while focused');
  assert.equal(doc.activeElement, select, 'focus is not stolen on failure');
  assert.equal(counts().optionCreates, beforeOptionCreates, 'options are not rebuilt');
  assert.equal($('#model-switch-error').hidden, false);
  assert.ok($('#model-switch-error').textContent.includes('revision mismatch'));
});

test('desk VM: failed model switches keep previous model and local warning isolated', async () => {
  const { api, $, sandbox } = deskVmSandbox();
  const view = baseDeskView();
  api.setView(view);
  // Seed previousDeskModel through a successful forward switch first.
  const prev = { provider: 'fixture', id: 'pm-test' };
  sandbox.fetchImpl = async () => ({
    ok: true,
    status: 200,
    json: async () => ({ revision: 6, model: 'pm-vision', previous: prev }),
    text: async () => '',
  });
  await api.switchDeskModel('fixture', 'pm-vision');
  assert.deepEqual(JSON.parse(JSON.stringify(api.getState().previousDeskModel)), prev);

  api.setWarning('本地草稿提醒');
  let refreshCalls = 0;
  api.setRefreshImpl(async () => { refreshCalls++; });

  // 1. HTTP 409 failure: previous model and local warning unchanged, server reason shown.
  sandbox.fetchImpl = async () => ({
    ok: false,
    status: 409,
    text: async () => '当前会话正忙或页面状态已过期，请刷新后重试。',
    json: async () => ({}),
  });
  await api.switchBackDeskModel();
  let st = api.getState();
  assert.deepEqual(JSON.parse(JSON.stringify(st.previousDeskModel)), prev);
  assert.equal(st.localWarning, '本地草稿提醒');
  assert.equal($('#model-switch-error').hidden, false);
  assert.match($('#model-switch-error').textContent, /当前会话正忙/);
  assert.doesNotMatch($('#model-switch-error').textContent, /原模型未变/);
  assert.equal(refreshCalls, 0, 'HTTP rejection does not trigger refresh');

  // 2. Network error (unknown outcome): explicit uncertain message, still no state clobber.
  sandbox.fetchImpl = async () => { throw new Error('socket hang up'); };
  await api.switchBackDeskModel();
  st = api.getState();
  assert.deepEqual(JSON.parse(JSON.stringify(st.previousDeskModel)), prev);
  assert.equal(st.localWarning, '本地草稿提醒');
  assert.equal(st.modelSwitchError, '未能确认切换结果，请查看最新模型状态。');
  assert.equal(refreshCalls, 1, 'uncertain network outcome refreshes latest state');

  // 3. HTTP 200 but refresh throws: switch itself succeeded.
  sandbox.fetchImpl = async () => ({
    ok: true,
    status: 200,
    json: async () => ({ revision: 8, model: 'pm-vision', previous: { provider: 'fixture', id: 'pm-vision' } }),
    text: async () => '',
  });
  api.setRefreshImpl(async () => { throw new Error('network down'); });
  await api.switchDeskModel('fixture', 'pm-vision');
  st = api.getState();
  assert.equal(st.modelSwitchError, '');
  assert.deepEqual(JSON.parse(JSON.stringify(st.previousDeskModel)), { provider: 'fixture', id: 'pm-vision' });
});

test('desk VM: Send stays disabled while a model switch is in flight', async () => {
  const { api, $, sandbox } = deskVmSandbox();
  api.setView(baseDeskView());
  api.setSecret('a'.repeat(64));
  const ta = $('#composer textarea');
  ta.value = 'hello';
  api.controls();
  assert.equal($('#send').disabled, false, 'baseline Send is enabled with a draft');

  const gate = deferred();
  sandbox.fetchImpl = () => gate.promise;
  api.setRefreshImpl(async () => {});
  const pending = api.switchDeskModel('fixture', 'pm-vision');
  assert.equal(api.getState().modelSwitching, true);
  assert.equal($('#send').disabled, true, 'Send disabled while model switch is in flight');
  assert.equal($('#model-select').disabled, true);
  await api.switchDeskModel('fixture', 'pm-vision');
  assert.equal($('#send').disabled, true, 'second switch attempt does not unlock Send');

  gate.resolve({
    ok: true,
    status: 200,
    json: async () => ({ revision: 6, model: 'pm-vision', previous: { provider: 'fixture', id: 'pm-test' } }),
    text: async () => '',
  });
  await pending;
  assert.equal(api.getState().modelSwitching, false);
  assert.equal($('#send').disabled, false, 'Send re-enabled after the switch settles');

  // Snapshot-reported in-flight switch from another page also locks every
  // model control and ignores competing switch requests.
  api.setView({ ...baseDeskView(), modelSwitching: true });
  api.controls();
  assert.equal($('#send').disabled, true, 'server-reported modelSwitching disables Send');
  assert.equal($('#model-select').disabled, true, 'server-reported modelSwitching disables model select');
  assert.equal($('#model-vision').hidden, true, 'server-reported modelSwitching hides vision switch');
  assert.equal($('#model-back').hidden, true, 'server-reported modelSwitching hides model back');
  let serverSwitchFetches = 0;
  sandbox.fetchImpl = async () => {
    serverSwitchFetches += 1;
    return { ok: true, status: 200, json: async () => ({}), text: async () => '' };
  };
  await api.switchDeskModel('fixture', 'pm-vision');
  await api.switchBackDeskModel();
  assert.equal(serverSwitchFetches, 0, 'switch requests are ignored while another page is switching');
  assert.equal(api.getState().modelSwitching, false, 'ignored switch does not set local switching state');
  api.setView({ ...baseDeskView(), modelSwitching: false });
  api.controls();
  assert.equal($('#send').disabled, false);
  assert.equal($('#model-select').disabled, false, 'model select re-enabled after server switch settles');
  assert.equal($('#model-vision').hidden, false);
  assert.equal($('#model-back').hidden, false);

  // A rejected switch (409) also releases the Send lock.
  sandbox.fetchImpl = async () => ({
    ok: false,
    status: 409,
    text: async () => '当前会话正忙',
    json: async () => ({}),
  });
  await api.switchDeskModel('fixture', 'pm-vision');
  assert.equal(api.getState().modelSwitching, false);
  assert.equal($('#send').disabled, false, 'Send re-enabled after a rejected switch');
});

test('desk VM: image thumbnails render full data URL, counts, and capability notice', () => {
  const { api, $ } = deskVmSandbox();
  const BIG_URL = 'data:image/png;base64,' + 'A'.repeat(60000);
  const SVG_REASON = 'SVG 图片不支持预览，原图仍保留在会话中。';
  const view = {
    ...baseDeskView(),
    modelInfo: { provider: 'fixture', id: 'pm-test', name: 'PM', vision: false },
    imageCount: 2,
    imageItems: [
      { key: 'a', status: 'ok', dataUrl: BIG_URL },
      { key: 'b', status: 'unsupported_format', reason: SVG_REASON },
    ],
  };
  api.setView(view);
  api.controls();
  const hostEl = $('#desk-images');
  const imgs = findAll(hostEl, el => el.tagName === 'IMG');
  assert.equal(imgs.length, 1);
  assert.equal(imgs[0].src, BIG_URL, 'full dataUrl assigned without truncation');
  assert.equal(imgs[0].alt, '会话图片缩略图');
  const txt = textOf(hostEl);
  assert.ok(txt.includes('图片 2 张'), txt);
  assert.ok(txt.includes('当前模型看不到这张图'), txt);
  assert.ok(txt.includes(SVG_REASON), txt);

  api.setView({ ...view, modelInfo: { ...view.modelInfo, vision: true } });
  api.controls();
  const txt2 = textOf(hostEl);
  assert.ok(txt2.includes('图片 2 张'), txt2);
  assert.ok(!txt2.includes('当前模型看不到这张图'), txt2);
});


const timeoutReject = (ms, label) => new Promise((_, reject) => {
  const t = setTimeout(() => reject(new Error(`timeout waiting for ${label}`)), ms);
  t.unref();
});

test('desk HTTP API switches session model, previews images and reports real failures', { timeout: 180000 }, async t => {
  const holdEntered = deferred();
  const holdGate = deferred();
  const deadBaseUrl = await closedPortBaseUrl();
  const png = noisePng(1600, 1200);
  const pngBase64 = png.toString('base64');
  const sawImageFlags = [];
  const seenBase64s = [];

  const f = await fixture(
    t,
    async input => {
      const messages = input.messages || [];
      const lastUserIdx = messages.findLastIndex(m => m.role === 'user');
      const lastUser = lastUserIdx >= 0 ? JSON.stringify(messages[lastUserIdx].content) : '';
      if (lastUser.includes('DESK_HOLD') && !messages.slice(lastUserIdx + 1).some(m => m.role === 'tool')) {
        holdEntered.resolve();
        await Promise.race([holdGate.promise, timeoutReject(20000, 'hold gate')]);
        return 'DESK_HELD_DONE';
      }
      const raw = JSON.stringify(messages);
      const b64s = [];
      for (const m of messages) {
        if (!Array.isArray(m.content)) continue;
        for (const part of m.content) {
          const url = part?.image_url?.url || '';
          if (typeof url === 'string' && url.startsWith('data:')) b64s.push(url.split(',')[1] || '');
        }
      }
      seenBase64s.push(b64s);
      if (b64s.length > 0) {
        sawImageFlags.push(true);
        return 'DESK_VISION_SAW_IMAGE';
      }
      sawImageFlags.push(false);
      return 'DESK_TEXT_OK';
    },
    undefined,
    [{ id: 'pm-vision', name: 'Vision', contextWindow: 64000, maxTokens: 2048, input: ['text', 'image'] }],
    {
      deadprov: {
        api: 'openai-completions',
        baseUrl: deadBaseUrl,
        apiKey: 'DUMMY_SECRET',
        models: [{ id: 'pm-dead', name: 'Dead', contextWindow: 64000, maxTokens: 2048, input: ['text'] }],
      },
    },
  );

  const firstWeb = await f.open();
  let firstView = await firstWeb.read();
  assert.equal((await firstWeb.post('turn', { revision: firstView.revision, text: '开场确认 1+1' })).status, 202);
  firstView = await firstWeb.idle();
  assert.equal(firstView.problem, null);
  await f.close();

  const agentDir = f.env.KIANA_CODING_AGENT_DIR;
  const settingsPath = join(agentDir, 'settings.json');
  const settingsBefore = readFileSync(settingsPath);
  const jsonlPath = await newestJsonl(agentDir);
  const lines = (await readFile(jsonlPath, 'utf8')).trim().split('\n').filter(Boolean);
  let parentId = null;
  for (const line of lines) {
    const row = JSON.parse(line);
    if (row.id) parentId = row.id;
  }
  assert.ok(parentId, 'session journal has entries');
  const stamp = new Date().toISOString();
  const userEntry = {
    type: 'message',
    id: 'img-seed-user',
    parentId,
    timestamp: stamp,
    message: {
      role: 'user',
      content: [
        { type: 'text', text: '先看这张图 SEED_IMAGE' },
        { type: 'image', data: pngBase64, mimeType: 'image/png' },
      ],
      timestamp: Date.now(),
    },
  };
  const assistantEntry = {
    type: 'message',
    id: 'img-seed-assistant',
    parentId: 'img-seed-user',
    timestamp: stamp,
    message: {
      role: 'assistant',
      content: [{ type: 'text', text: '已记录图片。' }],
      api: 'openai-completions',
      provider: 'fixture',
      model: 'pm-test',
      usage: { input: 10, output: 5, cacheRead: 0, cacheWrite: 0, totalTokens: 15, cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } },
      stopReason: 'stop',
      timestamp: Date.now(),
    },
  };
  const indexedTag = lines.map(l => JSON.parse(l)).find(r => r.type === 'custom' && r.customType === 'kiana.pm.desk_turn.v1');
  assert.ok(indexedTag, 'desk turn produced an index tag with scope key');
  const indexEntry = {
    type: 'custom',
    customType: 'kiana.pm.desk_turn.v1',
    data: {
      ...indexedTag.data,
      user: userEntry.id,
      answer: assistantEntry.id,
      origin: userEntry.id,
      steering: [],
    },
    id: 'img-seed-index',
    parentId: assistantEntry.id,
    timestamp: stamp,
  };
  await writeFile(
    jsonlPath,
    lines.join('\n') + '\n' + [userEntry, assistantEntry, indexEntry].map(e => JSON.stringify(e)).join('\n') + '\n',
  );

  const web = await f.open();
  const token = new URL(web.url).hash.slice(1);
  const rawPost = (headers, body) => fetch(web.origin + '/api/model', {
    method: 'POST',
    headers,
    body: typeof body === 'string' ? body : JSON.stringify(body),
  });
  const goodHeaders = { authorization: 'Bearer ' + token, origin: web.origin, 'content-type': 'application/json' };
  const switchModel = (revision, provider, id) => rawPost(goodHeaders, { revision, provider, id });

  const page = await web.query('/');
  const csp = page.headers.get('content-security-policy') || '';
  assert.ok(csp.includes("img-src 'self' data:;"), `CSP must allow data: images: ${csp}`);
  assert.ok(!csp.includes("img-src 'self';"), `old img-src policy still present: ${csp}`);
  assert.ok(csp.includes("script-src 'self'") && csp.includes("frame-ancestors 'none'"), csp);
  const script = await (await web.query('/desk.js')).text();
  assert.ok(script.includes('renderModelControls') && script.includes('renderDeskImages'), 'desk.js exposes model/image renderers');
  assert.ok(!script.includes('innerHTML'), 'desk.js must never use innerHTML');

  let view = await web.read();
  assert.equal(view.modelInfo?.id, 'pm-test');
  assert.equal(view.modelInfo?.vision, false);
  assert.ok(view.modelOptions?.some(o => o.id === 'pm-test' && !o.vision), JSON.stringify(view.modelOptions));
  assert.ok(view.modelOptions?.some(o => o.id === 'pm-vision' && o.vision), JSON.stringify(view.modelOptions));
  assert.equal(view.imageCount, 1);
  assert.equal(view.imageItems?.length, 1);
  const thumb = view.imageItems[0];
  assert.equal(thumb.status, 'ok', JSON.stringify(thumb));
  assert.equal(thumb.originalWidth, 1600);
  assert.ok(thumb.width <= 1024 && thumb.height <= 1024, JSON.stringify(thumb));
  assert.match(thumb.dataUrl, /^data:image\/(png|jpeg);base64,/);
  const thumbBytes = Buffer.from(thumb.dataUrl.split(',')[1], 'base64');
  assert.ok(thumbBytes.length > 0 && thumbBytes.length < png.length, `thumb ${thumbBytes.length} vs original ${png.length}`);

  // Guards on POST /api/model.
  assert.equal((await rawPost({ ...goodHeaders, origin: 'https://evil.invalid' }, { revision: view.revision, provider: 'fixture', id: 'pm-vision' })).status, 403);
  assert.equal((await rawPost({ origin: web.origin, 'content-type': 'application/json' }, { revision: view.revision, provider: 'fixture', id: 'pm-vision' })).status, 401);
  assert.equal((await rawPost({ ...goodHeaders, 'content-type': 'text/plain' }, JSON.stringify({ revision: view.revision, provider: 'fixture', id: 'pm-vision' }))).status, 403);
  assert.equal((await rawPost({ ...goodHeaders, origin: '' }, { revision: view.revision, provider: 'fixture', id: 'pm-vision' })).status, 403);
  assert.equal((await switchModel(view.revision + 999, 'fixture', 'pm-vision')).status, 409);
  assert.equal((await rawPost(goodHeaders, { revision: view.revision, provider: 'fixture', id: 'pm-vision', extra: 1 })).status, 400);
  const badModel = await switchModel(view.revision, 'fixture', 'no-such-model');
  assert.equal(badModel.status, 400);
  assert.match(await badModel.text(), /该模型不是可用的对话模型/);
  assert.equal((await web.query('/api/model', { method: 'GET' })).status, 404);
  assert.equal(view.revision, (await web.read()).revision);

  // Text model projects the seeded image away and keeps answering follow-ups.
  assert.equal((await web.post('turn', { revision: view.revision, text: '只用文字回答：1+1 等于几' })).status, 202);
  view = await web.idle();
  assert.equal(view.problem, null);
  assert.match(view.messages.at(-1)[1], /DESK_TEXT_OK/);
  for (const req of f.requests) {
    assert.ok(!JSON.stringify(req.messages).includes('image_url'), 'text model request must not carry image_url');
  }

  // Busy turn rejects switching with 409 without changing the model.
  assert.equal((await web.post('turn', { revision: view.revision, text: 'DESK_HOLD 稍等' })).status, 202);
  await Promise.race([holdEntered.promise, timeoutReject(15000, 'hold turn entered provider')]);
  const busyView = await web.read();
  const busySwitch = await switchModel(busyView.revision, 'fixture', 'pm-vision');
  assert.equal(busySwitch.status, 409);
  holdGate.resolve();
  view = await web.idle();
  assert.equal(view.problem, null);
  assert.match(view.messages.at(-1)[1], /DESK_HELD_DONE/);
  assert.equal(view.modelInfo.id, 'pm-test');

  // Switch to vision model: original image restored in provider requests, settings untouched.
  const toVision = await switchModel(view.revision, 'fixture', 'pm-vision');
  assert.equal(toVision.status, 200, await toVision.clone().text());
  const visionBody = await toVision.json();
  assert.equal(visionBody.previous?.id, 'pm-test');
  view = await web.read();
  assert.equal(view.modelInfo.id, 'pm-vision');
  assert.equal(view.modelInfo.vision, true);
  const reqBeforeVision = f.requests.length;
  assert.equal((await web.post('turn', { revision: view.revision, text: '这张图里有什么？' })).status, 202);
  view = await web.idle();
  assert.equal(view.problem, null);
  assert.match(view.messages.at(-1)[1], /DESK_VISION_SAW_IMAGE/);
  assert.ok(sawImageFlags.at(-1) === true, 'vision provider call saw image_url');
  assert.ok(f.requests.length > reqBeforeVision);
  assert.ok(
seenBase64s.at(-1).includes(pngBase64), 'last vision call carries exact original png base64');
  assert.ok((await readFile(jsonlPath, 'utf8')).includes('"type":"image"'), 'original image kept in .jsonl');
  assert.deepEqual(readFileSync(settingsPath), settingsBefore, 'session-only model switch must not touch settings.json');

  // Switch back to text model, then to an unreachable provider to test failure reporting.
  assert.equal((await switchModel(view.revision, 'fixture', 'pm-test')).status, 200);
  const reqBeforeBackText = seenBase64s.length;
  assert.equal((await web.post('turn', { revision: (await web.read()).revision, text: '切回纯文字模型再确认' })).status, 202);
  view = await web.idle();
  assert.equal(view.problem, null);
  assert.ok(seenBase64s.length > reqBeforeBackText);
  assert.deepEqual(seenBase64s.at(-1), [], 'switched-back text model request carries 0 images');
  const lastBackReq = JSON.stringify(f.requests.at(-1)?.messages || []);
  assert.ok(lastBackReq.includes('当前模型看不到'), lastBackReq.slice(0, 400));
  assert.equal((await switchModel((await web.read()).revision, 'deadprov', 'pm-dead')).status, 200);
  view = await web.read();
  assert.equal(view.modelInfo.id, 'pm-dead');
  const beforeCount = view.messages.length;
  assert.equal((await web.post('turn', { revision: view.revision, text: 'hello fail' })).status, 202);
  view = await web.idle();
  assert.ok(typeof view.problem === 'string' && view.problem.length > 0, JSON.stringify(view.problem));
  assert.match(view.problem, /网络连接失败或超时/, view.problem);
  assert.doesNotMatch(view.problem, /请检查本机模型和会话|没有收到完整答复|DUMMY_SECRET|sk-/, view.problem);
  assert.equal(view.messages.length, beforeCount);

  assert.equal((await switchModel(view.revision, 'fixture', 'pm-test')).status, 200);
  view = await web.read();
  assert.equal(view.problem, null, 'successful switch clears previous problem');
  assert.equal(view.modelInfo.id, 'pm-test');
  assert.equal((await web.post('turn', { revision: view.revision, text: '切回后验证 1+1' })).status, 202);
  view = await web.idle();
  assert.equal(view.problem, null);
  assert.match(view.messages.at(-1)[1], /DESK_TEXT_OK/);
});
