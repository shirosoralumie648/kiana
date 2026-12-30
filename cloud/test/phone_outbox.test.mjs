import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';
import * as pairingCrypto from '../web/phone-e2ee.mjs';

const source = readFileSync(new URL('../web/phone.js', import.meta.url), 'utf8')
  .replace(/^import .*$/m, '')
  .replace(/\nboot\(\);\s*$/, '\n');

function makeElement(tag = '') {
  return {
    tagName: String(tag).toUpperCase(),
    className: '',
    textContent: '',
    hidden: false,
    value: '',
    disabled: false,
    children: [],
    listeners: new Map(),
    append(...items) {
      this.children.push(...items);
    },
    replaceChildren() {
      this.children = [];
    },
    addEventListener(event, handler) {
      this.listeners.set(event, handler);
    },
    querySelectorAll() {
      return [];
    },
    querySelector() {
      return null;
    },
  };
}

function load({ fragment = '', paired = true } = {}) {
  const elements = new Map();
  const get = (id) => {
    if (!elements.has(id)) elements.set(id, makeElement(id));
    return elements.get(id);
  };
  const document = {
    getElementById: get,
    createElement: (tag) => makeElement(tag),
    body: { scrollHeight: 0 },
    querySelectorAll: () => [],
    querySelector: () => null,
    documentElement: {},
  };
  const context = vm.createContext({
    document,
    location: { hash: fragment, pathname: '/phone', search: '', protocol: 'https:', host: 'example.test' },
    history: {
      replaceState(_state, _unused, url) {
        assert.equal(url, '/phone');
        context.location.hash = '';
      },
    },
    window: { scrollTo() {}, addEventListener() {} },
    crypto: globalThis.crypto,
    TextEncoder,
    TextDecoder,
    Uint8Array,
    setTimeout,
    clearTimeout,
    setInterval,
    clearInterval,
    fetch: async () => {
      throw new Error('unexpected fetch');
    },
    DESKTOP_TO_PHONE: pairingCrypto.DESKTOP_TO_PHONE,
    PHONE_TO_DESKTOP: pairingCrypto.PHONE_TO_DESKTOP,
    seal: async (...args) => ({ algorithm: 'test', aad_seq: args[4] }),
    open: async () => new Uint8Array(),
    generateKeyPair: () => ({ publicKey: 'pub', privateKey: 'priv' }),
    b64urlEncode: () => '',
    b64urlDecode: () => new Uint8Array(),
  });
  vm.runInContext(source, context, { filename: 'phone.js' });
  const api = vm.runInContext(
    '({ app, boot, stop, sendCommand, decide, enqueueCommand, retryOutbox, acceptAwaiting })',
    context,
  );
  if (paired) {
    api.app.keys = { privateKey: {}, publicKey: {} };
    api.app.desktopPub = {};
    api.app.pairId = 'pair-1';
  } else {
    Object.assign(context, pairingCrypto);
  }
  return { context, api, get };
}

const flush = async () => {
  for (let i = 0; i < 8; i++) await new Promise((resolve) => setImmediate(resolve));
};

const okResponse = (seq) => ({
  ok: true,
  status: 200,
  json: async () => ({ ok: true, offline: false, seq }),
});

test('outbox pump keeps one fetch in flight and sends in seq order', async () => {
  const { context, api } = load();
  const calls = [];
  const releases = [];
  context.fetch = (url, init) => {
    const body = JSON.parse(init.body);
    calls.push(body);
    return new Promise((resolve) => releases.push(() => resolve(okResponse(body.seq))));
  };
  const first = api.sendCommand('send', { type: 'send', text: 'a' });
  const second = api.sendCommand('send', { type: 'send', text: 'b' });
  await flush();
  assert.equal(calls.length, 1, 'only one request may be in flight');
  assert.equal(calls[0].seq, 1);
  releases.shift()();
  await flush();
  assert.equal(calls.length, 2);
  assert.equal(calls[1].seq, 2);
  releases.shift()();
  const results = await Promise.all([first, second]);
  assert.deepEqual(results.map((result) => result.ok), [true, true]);
  assert.equal(api.app.outbox.length, 0);
});

test('a 409 phone_seq retries the same entry with a fresh seq and the same client_id', async () => {
  const { context, api } = load();
  const calls = [];
  context.fetch = async (url, init) => {
    const body = JSON.parse(init.body);
    calls.push(body);
    if (calls.length === 1) return { ok: false, status: 409, json: async () => ({ error: 'phone_seq' }) };
    return okResponse(body.seq);
  };
  const result = await api.sendCommand('send', { type: 'send', text: 'x' });
  assert.equal(result.ok, true);
  assert.equal(calls.length, 2);
  assert.equal(calls[0].client_id, calls[1].client_id);
  assert.ok(calls[1].seq > calls[0].seq, 'seq must move past the 409');
  assert.equal(api.app.outbox.length, 0);
});

test('a network failure keeps the entry and retryOutbox reuses its client_id', async () => {
  const { context, api } = load();
  const calls = [];
  let offline = true;
  context.fetch = async (url, init) => {
    const body = JSON.parse(init.body);
    calls.push(body);
    if (offline) throw new Error('offline');
    return okResponse(body.seq);
  };
  const result = await api.sendCommand('send', { type: 'send', text: 'hi' });
  assert.equal(result.error, 'network');
  assert.equal(api.app.outbox.length, 1);
  assert.equal(calls.length, 1);
  const pending = api.app.outbox[0];
  offline = false;
  api.retryOutbox();
  await flush();
  assert.equal(api.app.outbox.length, 0);
  assert.equal(calls.length, 2);
  assert.equal(calls[1].client_id, pending.client_id);
  assert.equal(calls[1].seq, pending.seq);
});

test('decide reuses the same outbox entry and client_id when retried after a network failure', async () => {
  const { context, api } = load();
  const calls = [];
  let offline = true;
  context.fetch = async (url, init) => {
    const body = JSON.parse(init.body);
    calls.push(body);
    if (offline) throw new Error('offline');
    return okResponse(body.seq);
  };
  const card = { querySelectorAll: () => [] };
  await api.decide('a1', 'allow_once', card);
  assert.match(api.app.approvalState.get('a1'), /^error:/);
  assert.equal(api.app.outbox.length, 1);
  const clientId = api.app.outbox[0].client_id;
  offline = false;
  await api.decide('a1', 'allow_once', card);
  assert.equal(api.app.outbox.length, 0);
  assert.equal(calls.length, 2);
  assert.equal(calls[1].client_id, clientId, 'retry must not mint a new client_id');
  assert.equal(calls[1].seq, calls[0].seq);
  assert.equal(api.app.approvalState.get('a1'), 'sent');
});

test('acceptAwaiting retries the pending outbox after a snapshot lands', async () => {
  const { context, api } = load();
  const calls = [];
  context.fetch = async (url, init) => {
    const body = JSON.parse(init.body);
    calls.push(body);
    return okResponse(body.seq);
  };
  const entry = api.enqueueCommand('send', { type: 'send', text: 'queued' });
  const doc = {
    title: 't',
    state: 'idle',
    model: null,
    permission: null,
    messages: [],
    todos: [],
    approvals: [],
    tools: [],
  };
  const part = { type: 'snapshot-part', id: 's1', index: 0, total: 1, data: JSON.stringify(doc) };
  context.open = async () => new TextEncoder().encode(JSON.stringify(part));
  const ws = { readyState: 1, send() {} };
  api.app.awaiting = true;
  await api.acceptAwaiting(ws, { seq: 1, envelope: { aad_seq: 1 } });
  await flush();
  assert.equal(calls.length, 1);
  assert.equal(calls[0].client_id, entry.client_id);
  assert.equal(api.app.outbox.length, 0);
});

const key = new Uint8Array(32).fill(6);
const token = pairingCrypto.b64urlEncode(new Uint8Array(32).fill(8));
const keyText = pairingCrypto.b64urlEncode(key);
const desktopEvent = {
  type: 'snapshot',
  messages: [{ role: 'assistant', text: '你好' }],
  approvals: [{ id: 'a1', tool: '确认操作', allow_once: true }],
};

function setupScan(fragment, relayVersion = 2) {
  const { context, api, get } = load({ fragment, paired: false });
  const desktop = pairingCrypto.generateKeyPair();
  const requests = [];
  const desktopCommands = [];
  const socketFrames = [];
  context.WebSocket = class {
    readyState = 1;
    constructor(url) {
      assert.equal(url, 'wss://example.test/api/phone/watch/pair-1');
    }
    send(value) {
      socketFrames.push(JSON.parse(value));
    }
    close() {
      this.readyState = 3;
    }
  };
  context.fetch = async (url, init) => {
    assert.equal(context.location.hash, '');
    assert.ok(!JSON.stringify({ url, init }).includes(keyText));
    requests.push(url);
    if (url === '/api/auth/status') return { ok: true };
    const body = JSON.parse(init.body);
    if (url === '/api/phone/pair/claim') {
      assert.deepEqual(Object.keys(body).sort(), ['phone_pub_b64', 'token', 'version']);
      assert.equal(body.version, 2);
      assert.equal(body.token, token);
      return {
        ok: true,
        json: async () => ({
          pair_id: 'pair-1',
          desktop_pub: pairingCrypto.b64urlEncode(desktop.publicKey),
          version: relayVersion,
        }),
      };
    }
    assert.equal(url, '/api/phone/send');
    const plain = await pairingCrypto.open(
      desktop.privateKey, desktop.publicKey, key, pairingCrypto.PHONE_TO_DESKTOP, 'pair-1', body.envelope, body.seq,
    );
    desktopCommands.push(JSON.parse(new TextDecoder().decode(plain)));
    return okResponse(body.seq);
  };

  async function receiveDesktopEvent() {
    const envelope = await pairingCrypto.seal(
      key, api.app.keys.publicKey, pairingCrypto.DESKTOP_TO_PHONE, 'pair-1', 1,
      new TextEncoder().encode(JSON.stringify(desktopEvent)),
    );
    await api.app.ws.onmessage({ data: JSON.stringify({ t: 'event', seq: 1, envelope }) });
  }

  return { context, api, get, requests, desktopCommands, socketFrames, receiveDesktopEvent };
}

test('a new scan can exchange a message and approval with the desktop', async (t) => {
  const { api, get, requests, desktopCommands, socketFrames, receiveDesktopEvent } = setupScan(`#pair=${token}.${keyText}`);
  t.after(() => api.stop(''));
  await api.boot();
  assert.deepEqual(requests, ['/api/auth/status', '/api/phone/pair/claim']);
  await receiveDesktopEvent();
  assert.equal(get('messages').children[0].children[1].textContent, '你好');
  assert.equal(get('approvals').hidden, false);
  assert.deepEqual(socketFrames, [{ t: 'ack', seq: 1 }]);

  get('input').value = '收到';
  await get('compose').listeners.get('submit')({ preventDefault() {} });
  await get('approval-list').children[0].children[2].onclick();
  assert.deepEqual(desktopCommands, [
    { type: 'send', text: '收到' },
    { type: 'approve', approval_id: 'a1', decision: 'allow_once' },
  ]);
});

test('the browser needs a complete new scan before pairing', async () => {
  const samples = [
    '',
    `#t=${token}`,
    `#pair=${token}`,
    `#pair=${token}.`,
    `#pair=${token}.${keyText}=`,
    `#pair=${token}.${keyText.slice(0, -1)}B`,
    `#pair=${token}.${keyText}&other=value`,
  ];
  for (const fragment of samples) {
    const { api, context, get, requests } = setupScan(fragment);
    await api.boot();
    assert.equal(context.location.hash, '');
    assert.deepEqual(requests, ['/api/auth/status']);
    assert.equal(api.app.pairingKey, null);
    assert.equal(api.app.ws, null);
    assert.equal(get('app').hidden, true);
    if (fragment.startsWith('#t=')) assert.match(get('gate-text').textContent, /更新电脑.*刷新手机.*扫描/);
  }
});

test('a different scan does not apply desktop messages or approvals', async (t) => {
  const otherKeyText = pairingCrypto.b64urlEncode(new Uint8Array(32).fill(7));
  const { api, get, socketFrames, receiveDesktopEvent } = setupScan(`#pair=${token}.${otherKeyText}`);
  t.after(() => api.stop(''));
  await api.boot();
  await receiveDesktopEvent();
  assert.equal(get('messages').children.length, 0);
  assert.equal(get('approvals').hidden, true);
  assert.equal(api.app.lastSeq, 0);
  assert.ok(socketFrames.every((frame) => frame.t !== 'ack'));
});

test('a new scan checks the version before opening a phone connection', async () => {
  const { api, get, requests } = setupScan(`#pair=${token}.${keyText}`, 1);
  await api.boot();
  assert.deepEqual(requests, ['/api/auth/status', '/api/phone/pair/claim']);
  assert.match(get('gate-text').textContent, /更新电脑.*刷新手机.*扫描/);
  assert.equal(api.app.ws, null);
  assert.equal(api.app.pairingKey, null);
  assert.equal(get('app').hidden, true);
});
