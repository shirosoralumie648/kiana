import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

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
    append(...items) {
      this.children.push(...items);
    },
    replaceChildren() {
      this.children = [];
    },
    addEventListener() {},
    querySelectorAll() {
      return [];
    },
    querySelector() {
      return null;
    },
  };
}

function load() {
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
    location: { hash: '', pathname: '/phone', search: '', protocol: 'https:', host: 'example.test' },
    history: { replaceState() {} },
    window: { scrollTo() {} },
    crypto: globalThis.crypto,
    TextEncoder,
    TextDecoder,
    URLSearchParams,
    setTimeout,
    clearTimeout,
    setInterval,
    clearInterval,
    fetch: async () => {
      throw new Error('unexpected fetch');
    },
    seal: async (...args) => ({ algorithm: 'test', aad_seq: args[3] }),
    open: async () => new Uint8Array(),
    generateKeyPair: () => ({ publicKey: 'pub', privateKey: 'priv' }),
    b64urlEncode: () => '',
    b64urlDecode: () => new Uint8Array(),
  });
  vm.runInContext(source, context, { filename: 'phone.js' });
  const api = vm.runInContext(
    '({ app, sendCommand, decide, enqueueCommand, retryOutbox, acceptAwaiting })',
    context,
  );
  api.app.keys = { privateKey: {}, publicKey: {} };
  api.app.desktopPub = {};
  api.app.pairId = 'pair-1';
  return { context, api };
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
