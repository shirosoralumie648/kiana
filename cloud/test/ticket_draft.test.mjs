import {test} from 'node:test';
import assert from 'node:assert/strict';

// Minimal DOM stub covering the APIs used by ticket.js, console-components.js
// and console-data-page.js. Kept dependency-free so it runs under plain node --test.

class StubElement {
  constructor(tag, doc, text = '') {
    this.ownerDocument = doc;
    this.tagName = tag.toUpperCase();
    this.childNodes = [];
    this.parentNode = null;
    this.attributes = {};
    this.dataset = {};
    this.listeners = new Map();
    this.value = '';
    this.selectionStart = 0;
    this.selectionEnd = 0;
    this._text = text;
    if (this.tagName === 'DETAILS') this.open = false;
    if (this.tagName === 'DIALOG') {
      this.open = false;
      this.returnValue = '';
    }
  }
  get textContent() {
    return this._text + this.childNodes.map(child => child.textContent).join('');
  }
  set textContent(value) {
    for (const child of this.childNodes) child.parentNode = null;
    this.childNodes = [];
    this._text = String(value ?? '');
  }
  get isConnected() {
    let node = this;
    while (node) {
      if (node === this.ownerDocument.root) return true;
      node = node.parentNode;
    }
    return false;
  }
  append(...items) {
    for (const item of items) {
      const node = item instanceof StubElement ? item : new StubElement('#text', this.ownerDocument, String(item));
      if (node.parentNode) node.parentNode.removeChild(node);
      node.parentNode = this;
      this.childNodes.push(node);
    }
  }
  replaceChildren(...items) {
    for (const child of this.childNodes) child.parentNode = null;
    this.childNodes = [];
    this._text = '';
    this.append(...items);
    const active = this.ownerDocument.activeElement;
    if (active && active !== this.ownerDocument.body && !active.isConnected) {
      this.ownerDocument.activeElement = this.ownerDocument.body;
    }
  }
  removeChild(node) {
    const index = this.childNodes.indexOf(node);
    if (index >= 0) this.childNodes.splice(index, 1);
    node.parentNode = null;
  }
  remove() { this.parentNode?.removeChild(this); }
  setAttribute(name, value) { this.attributes[name] = String(value); }
  getAttribute(name) { return Object.hasOwn(this.attributes, name) ? this.attributes[name] : null; }
  addEventListener(type, fn) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(fn);
  }
  removeEventListener(type, fn) {
    this.listeners.set(type, (this.listeners.get(type) ?? []).filter(item => item !== fn));
  }
  dispatchEvent(event) {
    event.target ??= this;
    for (const fn of [...(this.listeners.get(event.type) ?? [])]) fn.call(this, event);
    return true;
  }
  focus() {
    if (this.isConnected) this.ownerDocument.activeElement = this;
  }
  setSelectionRange(start, end) { this.selectionStart = start; this.selectionEnd = end; }
  showModal() { this.open = true; }
  close(returnValue = '') {
    if (!this.open) return;
    this.returnValue = returnValue;
    this.open = false;
    this.dispatchEvent({type: 'close'});
  }
  click() {
    this.dispatchEvent({type: 'click', defaultPrevented: false, preventDefault() { this.defaultPrevented = true; }});
    let form = this.parentNode;
    while (form && form.tagName !== 'FORM') form = form.parentNode;
    if (form?.method === 'dialog' && this.type !== 'button') {
      let dialog = form.parentNode;
      while (dialog && dialog.tagName !== 'DIALOG') dialog = dialog.parentNode;
      dialog?.close(this.value || '');
    }
  }
  createCaption() { const caption = new StubElement('caption', this.ownerDocument); this.append(caption); return caption; }
  createTHead() { const head = new StubElement('thead', this.ownerDocument); this.append(head); return head; }
  createTBody() { const body = new StubElement('tbody', this.ownerDocument); this.append(body); return body; }
  insertRow() { const row = new StubElement('tr', this.ownerDocument); this.append(row); return row; }
  insertCell() { const cell = new StubElement('td', this.ownerDocument); this.append(cell); return cell; }
  matches(selector) {
    // Supports tag, [attr], tag[attr] and tag[attr="value"] selectors.
    const match = /^([a-z0-9-]*)?(?:\[([a-zA-Z-]+)(?:="([^"]*)")?\])?$/iu.exec(selector);
    if (!match || (!match[1] && !match[2])) return false;
    if (match[1] && this.tagName !== match[1].toUpperCase()) return false;
    if (!match[2]) return true;
    const attr = match[2];
    if (attr.startsWith('data-')) {
      const key = attr.slice(5).replace(/-([a-z])/gu, (_, ch) => ch.toUpperCase());
      if (!Object.hasOwn(this.dataset, key)) return false;
      return match[3] === undefined || this.dataset[key] === match[3];
    }
    const present = attr === 'open' ? Boolean(this.open) : this.getAttribute(attr) !== null;
    if (!present) return false;
    return match[3] === undefined || this.getAttribute(attr) === match[3];
  }
  querySelectorAll(selector) {
    const found = [];
    const walk = node => {
      for (const child of node.childNodes) {
        if (child.matches(selector)) found.push(child);
        walk(child);
      }
    };
    walk(this);
    return found;
  }
  querySelector(selector) { return this.querySelectorAll(selector)[0] ?? null; }
}

function makeDocument() {
  const doc = {};
  doc.root = new StubElement('html', doc);
  doc.documentElement = doc.root;
  doc.root.lang = 'zh-CN';
  doc.body = new StubElement('body', doc);
  doc.root.append(doc.body);
  const state = new StubElement('div', doc);
  state.id = 'state';
  const ticket = new StubElement('article', doc);
  ticket.id = 'ticket';
  doc.body.append(state, ticket);
  doc.activeElement = doc.body;
  doc.hidden = false;
  doc.getElementById = id => {
    if (id === 'state') return state;
    if (id === 'ticket') return ticket;
    return doc.body.querySelectorAll('*').find(el => el.id === id) ?? null;
  };
  doc.createElement = tag => new StubElement(tag, doc);
  doc.createTextNode = text => {
    const node = new StubElement('#text', doc, text);
    return node;
  };
  doc.querySelectorAll = selector => doc.root.querySelectorAll(selector);
  doc.querySelector = selector => doc.root.querySelector(selector);
  return doc;
}

async function until(check, label, timeoutMs = 2000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const value = check();
    if (value) return value;
    await new Promise(resolve => setTimeout(resolve, 5));
  }
  throw new Error('Timed out waiting for: ' + label);
}

let caseSeq = 0;

async function openPage(t, initial) {
  const doc = makeDocument();
  const windowEvents = new Map();
  const sockets = [];
  const requests = [];
  const posts = [];
  let consumed = 0;
  let navigated = null;
  let accountId = 'account-a';
  let detail = structuredClone(initial);
  let detailStatus = 200;
  const location = new URL('https://console.example/ticket?id=t1');
  location.assign = href => { navigated = href; };

  class FakeWebSocket {
    constructor(url) { this.url = String(url); this.closed = false; sockets.push(this); }
    close() { this.closed = true; }
    push(data = 'refresh') { this.onmessage?.({data}); }
  }

  globalThis.document = doc;
  globalThis.location = location;
  globalThis.window = {
    addEventListener(type, fn) {
      if (!windowEvents.has(type)) windowEvents.set(type, []);
      windowEvents.get(type).push(fn);
    }
  };
  globalThis.WebSocket = FakeWebSocket;

  const json = (value, status = 200) => new Response(JSON.stringify(value), {
    status, headers: {'content-type': 'application/json'}
  });
  globalThis.fetch = async (url, options = {}) => {
    const path = new URL(String(url)).pathname;
    const headers = new Headers(options.headers);
    requests.push({path, headers, method: options.method ?? 'GET', body: options.body});
    if (path === '/api/auth/status') {
      if (detailStatus === 401) return json({error: 'unauthorized'}, 401);
      return json({accountId, expiresAt: Date.now() + 60000});
    }
    if (path === '/api/pm/tickets/t1') {
      const denied = headers.get('x-kiana-account') !== accountId || detailStatus !== 200;
      const reply = denied
        ? json({error: 'denied'}, detailStatus === 200 ? 403 : detailStatus)
        : json(detail);
      const readJson = reply.json.bind(reply);
      reply.json = async () => { const value = await readJson(); consumed += 1; return value; };
      return reply;
    }
    if (path === '/api/pm' && options.method === 'POST') {
      posts.push({body: JSON.parse(options.body), revision: headers.get('x-kiana-pm-revision')});
      return json({ok: true});
    }
    throw new Error('Unexpected request: ' + path);
  };

  caseSeq += 1;
  await import('../web/ticket.js?case=' + caseSeq);
  t.after(() => {
    for (const fn of windowEvents.get('pagehide') ?? []) fn();
  });

  const host = doc.getElementById('ticket');
  const api = {
    doc, host, requests, posts,
    get navigated() { return navigated; },
    get accountId() { return accountId; },
    setAccount(value) { accountId = value; },
    setDetail(next, status = 200) { detail = structuredClone(next); detailStatus = status; },
    async ready() {
      return until(() => {
        const fields = host.querySelectorAll('textarea');
        return fields.length === 2 ? fields : null;
      }, 'rerun textareas rendered');
    },
    panel() {
      const details = host.querySelector('details');
      const fields = host.querySelectorAll('textarea');
      const buttons = host.querySelectorAll('button');
      return {
        details, fields, buttons,
        objective: fields[0],
        criteria: fields[1],
        submit: buttons.find(b => b.textContent === '创建待派工工单'),
        discard: buttons.find(b => /取消编辑|放弃修改/u.test(b.textContent))
      };
    },
    async refresh({viaRetry = false} = {}) {
      const beforeConsumed = consumed;
      if (viaRetry) {
        const button = await until(() => doc.getElementById('state').querySelectorAll('button')
          .find(b => b.textContent === '重试'), 'retry button rendered');
        button.click();
      } else {
        const socket = sockets.findLast(s => !s.closed);
        assert.ok(socket, 'watch socket exists');
        socket.push('refresh');
      }
      await until(() => consumed > beforeConsumed, 'ticket detail response consumed');
      // Drain promise continuations of load() in the next macrotask.
      await new Promise(resolve => setImmediate(resolve));
    }
  };
  return api;
}

function fixture(overrides = {}) {
  const {ticket: ticketPatch, ...rest} = overrides;
  return {
    revision: 12,
    ticket: {
      taskId: 't1', state: 'needs_review', objective: '初稿',
      acceptanceCriteria: ['有摘要', '有结论'], project: 'docs',
      access: 'read', network: false, device: 'dev-1',
      updatedAt: 1700000000000, approvals: [], ...ticketPatch
    },
    timeline: [{at: 1700000000000, kind: 'created', device: 'dev-1', detail: 'created'}],
    approvalHistory: [],
    redispatchedTo: [], ...rest
  };
}

for (const state of ['needs_review', 'failed', 'cancelled']) {
  test(`重派草稿保留（${state}）：相同版本刷新及仅工作台版本号变化都不丢输入、展开和光标`, async t => {
    const page = await openPage(t, fixture({ticket: {state}}));
    await page.ready();
    let ui = page.panel();
    ui.details.open = true;
    ui.objective.value = '只重做第二章';
    ui.criteria.value = '附原文页码\n附章节链接';
    ui.objective.dispatchEvent({type: 'input'});
    ui.criteria.dispatchEvent({type: 'input'});
    ui.criteria.focus();
    ui.criteria.setSelectionRange(2, 6);

    // Step 1: refresh with same ticket and same revision=12.
    await page.refresh();
    ui = page.panel();
    assert.equal(ui.details.open, true, `${state}: panel stays open on same-revision refresh`);
    assert.equal(ui.objective.value, '只重做第二章');
    assert.equal(ui.criteria.value, '附原文页码\n附章节链接');
    assert.equal(page.doc.activeElement.getAttribute('aria-label'), '重派验收条件', 'focus kept');

    // Step 2: only workbench snapshot revision becomes 13.
    const next = fixture({revision: 13, ticket: {state}});
    page.setDetail(next);
    await page.refresh();
    ui = page.panel();
    assert.equal(ui.details.open, true, `${state}: panel stays open after revision bump`);
    assert.equal(ui.objective.value, '只重做第二章', `${state}: objective draft preserved`);
    assert.equal(ui.criteria.value, '附原文页码\n附章节链接', `${state}: criteria draft preserved`);
    assert.equal(page.doc.activeElement.getAttribute('aria-label'), '重派验收条件', 'editing target still focused');
  });
}

test('重派草稿保留：时间线或审批历史更新触发重画时仍保留输入、展开和正在编辑的位置', async t => {
  const page = await openPage(t, fixture());
  await page.ready();
  let ui = page.panel();
  ui.details.open = true;
  ui.objective.value = '只重做第二章';
  ui.criteria.value = '附原文页码';
  ui.objective.dispatchEvent({type: 'input'});
  ui.criteria.dispatchEvent({type: 'input'});
  ui.criteria.focus();
  ui.criteria.setSelectionRange(1, 4);

  // Approval history and timeline change on the same ticket while revision advances.
  const next = fixture({revision: 14});
  next.approvalHistory = [{actorKind: 'browser', tool: 'exec', outcome: 'deny', decidedAt: 1700000100000}];
  next.timeline.push({at: 1700000100000, kind: 'approval_changed', device: 'dev-1', detail: 'deny'});
  page.setDetail(next);
  await page.refresh();

  ui = page.panel();
  assert.equal(ui.details.open, true, 'panel stays open after redraw');
  assert.equal(ui.objective.value, '只重做第二章', 'objective survives redraw');
  assert.equal(ui.criteria.value, '附原文页码', 'criteria survives redraw');
  assert.equal(page.doc.activeElement, ui.criteria, 'focus restored to criteria');
  assert.equal(page.doc.activeElement.selectionStart, 1);
  assert.equal(page.doc.activeElement.selectionEnd, 4);
});

test('原任务或权限真的变了：作废旧确认、展示差异并保留草稿，核对后按最新版本提交且不绕过版本校验', async t => {
  const page = await openPage(t, fixture());
  await page.ready();
  let ui = page.panel();
  ui.details.open = true;
  ui.objective.value = '只重做第二章';
  ui.criteria.value = '附原文页码';
  ui.objective.dispatchEvent({type: 'input'});
  ui.criteria.dispatchEvent({type: 'input'});

  // Open confirmation dialog first so it must be invalidated by the change.
  ui.submit.click();
  const oldDialog = await until(() => page.doc.querySelector('dialog[open]'), 'confirm dialog opened');

  page.setDetail(fixture({
    revision: 15,
    ticket: {objective: '整篇重写第三章', access: 'write', network: true, acceptanceCriteria: ['附原文页码', '附测试报告']}
  }));
  await page.refresh();

  assert.equal(oldDialog.open, false, 'stale confirm dialog closed');
  assert.equal(page.doc.querySelector('dialog[open]'), null, 'no stale open dialog left');
  assert.equal(page.posts.length, 0, 'nothing submitted automatically');

  ui = page.panel();
  assert.equal(ui.details.open, true, 'panel still open');
  assert.equal(ui.objective.value, '只重做第二章', 'objective draft retained');
  assert.equal(ui.criteria.value, '附原文页码', 'criteria draft retained');
  const text = page.host.textContent;
  assert.match(text, /变化|变更|差异/u, 'shows a change notice');
  assert.ok(text.includes('初稿') && text.includes('整篇重写第三章'), 'diff mentions old and new objective');
  assert.ok(text.includes('read') && text.includes('write'), 'diff mentions permission change');

  // User reviews and confirms again: must submit against latest revision and permissions.
  ui.submit.click();
  const freshDialog = await until(() => page.doc.querySelector('dialog[open]'), 'fresh confirm dialog');
  const confirmButton = freshDialog.querySelectorAll('button').find(b => b.value === 'confirm');
  assert.ok(confirmButton, 'confirm button exists');
  confirmButton.click();
  await until(() => page.posts.length === 1, 'redispatch posted');
  const post = page.posts[0];
  assert.equal(post.revision, '15', 'sends latest revision header');
  assert.equal(post.body.action.type, 'redispatch');
  assert.equal(post.body.action.objective, '只重做第二章');
  assert.deepEqual(post.body.action.acceptanceCriteria, ['附原文页码']);
  assert.equal(post.body.action.access, 'write');
  assert.equal(post.body.action.network, true);
  assert.equal(post.body.action.confirmed, true);
});

test('不绕过现有版本校验：服务端返回 409 版本冲突时提示且不跳转', async t => {
  const page = await openPage(t, fixture());
  await page.ready();
  globalThis.fetch = (original => async (url, options = {}) => {
    if (String(new URL(String(url)).pathname) === '/api/pm' && options.method === 'POST') {
      page.posts.push({body: JSON.parse(options.body), revision: new Headers(options.headers).get('x-kiana-pm-revision')});
      return new Response(JSON.stringify({error: 'pm_state_changed'}), {status: 409, headers: {'content-type': 'application/json'}});
    }
    return original(url, options);
  })(globalThis.fetch);

  const ui = page.panel();
  ui.details.open = true;
  ui.objective.value = '只重做第二章';
  ui.submit.click();
  const dialog = await until(() => page.doc.querySelector('dialog[open]'), 'confirm dialog');
  dialog.querySelectorAll('button').find(b => b.value === 'confirm').click();
  await until(() => page.posts.length === 1, 'post attempted');
  await until(() => docHasText(page.doc, '409') || docHasText(page.doc, '变化') || docHasText(page.doc, '刷新') || page.doc.getElementById('state').dataset.state === 'error',
    'conflict surfaced via state host');
  assert.equal(page.navigated, null, 'did not navigate to a new ticket');
});

test('网页人工验收：需复核工单可通过，提交后显示已验收（人工）与人工验收记录', async t => {
  const page = await openPage(t, fixture());
  await page.ready();
  const buttons = page.host.querySelectorAll('button').map(b => b.textContent);
  assert.ok(buttons.includes('确认通过'), 'accept button rendered');
  assert.ok(buttons.includes('退回返工'), 'rework button rendered');

  page.setDetail(fixture({
    revision: 13,
    ticket: {
      state: 'accepted_manual',
      manualReview: {
        decision: 'accept', actor: 'account-a', actorKind: 'browser', actorDevice: null,
        at: 1700000200000, executorChecked: true, executorNote: null, reworkTaskId: null
      }
    }
  }));
  page.host.querySelectorAll('button').find(b => b.textContent === '确认通过').click();
  await until(() => page.posts.length === 1, 'review accept posted');
  const post = page.posts[0];
  assert.equal(post.revision, '12');
  assert.deepEqual(post.body.action, {type: 'review', taskId: 't1', decision: 'accept', confirmed: true});
  await until(() => page.host.textContent.includes('已验收（人工）'), 'manual acceptance shown');
  assert.ok(page.host.textContent.includes('人工验收记录'));
  assert.ok(page.host.textContent.includes('没有本次运行及产物的设备复查证据'));
  assert.equal(page.host.querySelectorAll('button').some(b => b.textContent === '确认通过'), false,
    'review buttons hidden after decision');
});

test('网页人工验收：退回需附一句返工要求，提交后显示返工单和未复查说明', async t => {
  const page = await openPage(t, fixture());
  await page.ready();
  page.host.querySelectorAll('button').find(b => b.textContent === '退回返工').click();
  const dialog = await until(() => page.doc.querySelector('dialog[open]'), 'rework dialog opened');
  const area = dialog.querySelector('textarea');
  assert.ok(area, 'rework reason input exists');
  const confirm = dialog.querySelectorAll('button').find(b => b.textContent === '确认退回返工');
  confirm.click();
  assert.match(dialog.textContent, /请先写一句返工要求/u, 'empty reason rejected locally');
  assert.equal(page.posts.length, 0);

  page.setDetail(fixture({
    revision: 13,
    ticket: {
      state: 'reworked',
      manualReview: {
        decision: 'rework', actor: 'account-a', actorKind: 'browser', actorDevice: null,
        reason: '请补充测试', at: 1700000200000, executorChecked: false,
        executorNote: '执行结果未在设备上复查', reworkTaskId: 'pm-t1-0'
      },
      reworkOf: null
    }
  }));
  area.value = '  请补充测试  ';
  confirm.click();
  await until(() => page.posts.length === 1, 'review rework posted');
  assert.deepEqual(page.posts[0].body.action, {
    type: 'review', taskId: 't1', decision: 'rework', reason: '请补充测试', confirmed: true
  });
  await until(() => page.host.textContent.includes('已退回返工'), 'reworked state shown');
  const text = page.host.textContent;
  assert.ok(text.includes('没有本次运行及产物的设备复查证据'));
  assert.ok(text.includes('查看返工单'));
  assert.equal(page.host.querySelectorAll('button').some(b => b.textContent === '退回返工'), false);
});

test('网页人工验收：另一台设备先处理返回 409 时提示已处理，不重复提交', async t => {
  const page = await openPage(t, fixture());
  await page.ready();
  globalThis.fetch = (original => async (url, options = {}) => {
    if (String(new URL(String(url)).pathname) === '/api/pm' && options.method === 'POST') {
      page.posts.push({body: JSON.parse(options.body), revision: new Headers(options.headers).get('x-kiana-pm-revision')});
      return new Response(JSON.stringify({error: 'pm_state_changed'}), {status: 409, headers: {'content-type': 'application/json'}});
    }
    return original(url, options);
  })(globalThis.fetch);
  page.host.querySelectorAll('button').find(b => b.textContent === '确认通过').click();
  await until(() => page.doc.getElementById('state').textContent.includes('该工单已处理或状态已变化'),
    'conflict surfaced as already handled');
  assert.equal(page.posts.length, 1, 'only the first attempt is sent');
});

function docHasText(doc, needle) {
  return doc.body.textContent.includes(needle);
}

test('取消编辑后回到最新工单内容，不回到最初打开页面的旧原文', async t => {
  const page = await openPage(t, fixture());
  await page.ready();
  let ui = page.panel();
  ui.details.open = true;
  ui.objective.value = '用户改到一半的内容';
  ui.objective.dispatchEvent({type: 'input'});

  // Advance ticket content while panel is open; draft must survive first.
  page.setDetail(fixture({revision: 13, ticket: {objective: '服务端最新要求', acceptanceCriteria: ['最新验收 A', '最新验收 B']}}));
  await page.refresh();
  ui = page.panel();
  assert.equal(ui.objective.value, '用户改到一半的内容', 'draft kept while ticket content changed');

  assert.ok(ui.discard, 'cancel-edit button exists');
  ui.discard.click();
  assert.equal(ui.objective.value, '服务端最新要求', 'objective reset to latest content');
  assert.equal(ui.criteria.value, '最新验收 A\n最新验收 B', 'criteria reset to latest content');

  // Further unrelated refreshes keep the reset values, not the discarded draft.
  page.setDetail(fixture({revision: 14, ticket: {objective: '服务端最新要求', acceptanceCriteria: ['最新验收 A', '最新验收 B']}}));
  await page.refresh();
  ui = page.panel();
  assert.equal(ui.objective.value, '服务端最新要求');
});

test('切换账号、权限被撤销或工单不可见时清理界面与草稿，不把 A 的草稿带给 B', async t => {
  const page = await openPage(t, fixture());
  await page.ready();
  let ui = page.panel();
  ui.details.open = true;
  ui.objective.value = 'A 的未提交草稿';
  ui.objective.dispatchEvent({type: 'input'});

  // Switch signed-in account to B while keeping the page open.
  page.setAccount('account-b');
  await page.refresh();
  ui = page.panel();
  assert.equal(ui.objective.value, '初稿', 'account B sees fresh form without A draft');
  assert.equal(ui.details.open, false, 'draft open state from A not carried over');

  // Account B edits, then access is revoked (403).
  ui.details.open = true;
  ui.objective.value = 'B 的草稿';
  ui.objective.dispatchEvent({type: 'input'});
  page.setDetail(fixture(), 403);
  await page.refresh();
  await until(() => page.host.childNodes.length === 0, 'ticket view cleared on 403');
  assert.equal(page.doc.querySelector('dialog[open]'), null);

  // Switch back to A after revocation: A draft from before must not reappear either.
  page.setDetail(fixture(), 200);
  page.setAccount('account-a');
  await page.refresh({viaRetry: true});
  await page.ready();
  ui = page.panel();
  assert.equal(ui.objective.value, '初稿', 'revocation cleared memory draft');

  // Ticket becomes invisible (404): interface cleared.
  page.setDetail(fixture(), 404);
  await page.refresh();
  await until(() => page.host.childNodes.length === 0, 'ticket view cleared on 404');
});

test('确认弹窗打开期间仅工作台版本前进（工单内容不变）仍可在确认后提交最新版本', async t => {
  const page = await openPage(t, fixture());
  await page.ready();
  const ui = page.panel();
  ui.details.open = true;
  ui.objective.value = '只重做第二章';
  ui.objective.dispatchEvent({type: 'input'});
  ui.submit.click();
  const dialog = await until(() => page.doc.querySelector('dialog[open]'), 'confirm dialog open');

  // Unrelated workbench activity advances revision 12 -> 13 while dialog is open.
  page.setDetail(fixture({revision: 13}));
  await page.refresh();

  dialog.querySelectorAll('button').find(b => b.value === 'confirm').click();
  await until(() => page.posts.length === 1, 'redispatch posted');
  assert.equal(page.posts[0].revision, '13', 'uses latest workbench revision');
  assert.equal(page.posts[0].body.action.objective, '只重做第二章');
});

test('工单状态变为不可重派时关闭打开中的确认弹窗并收起旧入口', async t => {
  const page = await openPage(t, fixture());
  await page.ready();
  const ui = page.panel();
  ui.details.open = true;
  ui.objective.value = '草稿';
  ui.submit.click();
  await until(() => page.doc.querySelector('dialog[open]'), 'confirm dialog open');

  page.setDetail(fixture({revision: 13, ticket: {state: 'running'}}));
  await page.refresh();

  assert.equal(page.doc.querySelector('dialog[open]'), null, 'stale confirm dialog closed');
  assert.equal(page.host.querySelectorAll('textarea').length, 0, 'rerun form removed for running ticket');
  assert.equal(page.posts.length, 0);
});


test('返工字节边界及失败后保留输入', async t => {
  const page = await openPage(t, fixture());
  await page.ready();
  globalThis.fetch = (original => async (url, options = {}) => {
    if (String(new URL(String(url)).pathname) === '/api/pm' && options.method === 'POST') {
      page.posts.push({body: JSON.parse(options.body)});
      return new Response(JSON.stringify({error: 'pm_rework_objective_too_long'}), {status: 400, headers: {'content-type': 'application/json'}});
    }
    return original(url, options);
  })(globalThis.fetch);
  page.host.querySelectorAll('button').find(b => b.textContent === '退回返工').click();
  const dialog = await until(() => page.doc.querySelector('dialog[open]'), 'rework dialog');
  const area = dialog.querySelector('textarea');
  const confirm = dialog.querySelectorAll('button').find(b => b.textContent === '确认退回返工');
  area.value = '中' + 'a'.repeat(510);
  confirm.click();
  assert.match(dialog.textContent, /512 字节/u);
  assert.equal(page.posts.length, 0);
  area.value = '中\n"' + 'a'.repeat(507);
  assert.equal(new TextEncoder().encode(area.value).length, 512);
  confirm.click();
  await until(() => dialog.textContent.includes('返工交接材料超过目标 4096 字节上限'), 'failure retains input');
  assert.equal(page.posts.length, 1);
  assert.equal(page.posts[0].body.action.reason, area.value);
  assert.equal(dialog.open, true);
});


test('返工提交响应丢失且工单先刷新时保留输入', async t => {
  const page = await openPage(t, fixture());
  await page.ready();
  let rejectPost;
  globalThis.fetch = (original => async (url, options = {}) => {
    if (new URL(String(url)).pathname === '/api/pm' && options.method === 'POST') {
      page.posts.push({body: JSON.parse(options.body)});
      return await new Promise((_, reject) => { rejectPost = reject; });
    }
    return original(url, options);
  })(globalThis.fetch);
  page.host.querySelectorAll('button').find(b => b.textContent === '退回返工').click();
  const dialog = await until(() => page.doc.querySelector('dialog[open]'), 'rework dialog');
  const area = dialog.querySelector('textarea');
  const confirm = dialog.querySelectorAll('button').find(b => b.textContent === '确认退回返工');
  area.value = '请保留这份返工要求';
  confirm.click();
  await until(() => rejectPost, 'post pending');
  page.setDetail(fixture({revision: 13, ticket: {state: 'reworked'}}));
  await page.refresh();
  assert.equal(dialog.open, true);
  assert.equal(area.value, '请保留这份返工要求');
  rejectPost(new Error('response lost'));
  await until(() => dialog.textContent.includes('原单已显示退回'), 'server state shown');
  assert.equal(dialog.open, true);
  assert.equal(area.value, '请保留这份返工要求');
  assert.equal(confirm.disabled, true, 'ambiguous response cannot be resubmitted');
  assert.equal(page.posts.length, 1);
});

test('返工响应不明且原单仍待核对时禁止再次提交', async t => {
  const page = await openPage(t, fixture());
  await page.ready();
  globalThis.fetch = (original => async (url, options = {}) => {
    if (new URL(String(url)).pathname === '/api/pm' && options.method === 'POST') {
      page.posts.push({body: JSON.parse(options.body)});
      throw new Error('response lost');
    }
    return original(url, options);
  })(globalThis.fetch);
  page.host.querySelectorAll('button').find(b => b.textContent === '退回返工').click();
  const dialog = await until(() => page.doc.querySelector('dialog[open]'), 'rework dialog');
  const area = dialog.querySelector('textarea');
  const confirm = dialog.querySelectorAll('button').find(b => b.textContent === '确认退回返工');
  area.value = '待核对的要求';
  confirm.click();
  await until(() => dialog.textContent.includes('提交结果尚未确认'), 'unknown outcome shown');
  assert.equal(confirm.disabled, true);
  assert.equal(area.value, '待核对的要求');
  dialog.close('cancel');
  page.host.querySelectorAll('button').find(b => b.textContent === '退回返工').click();
  assert.equal(page.doc.querySelector('dialog[open]'), null);
  assert.equal(page.posts.length, 1);
});


for (const status of [401, 403, 404]) {
  test(`返工提交返回 ${status} 时清除原账号工单及输入`, async t => {
    const page = await openPage(t, fixture());
    await page.ready();
    globalThis.fetch = (original => async (url, options = {}) => {
      if (new URL(String(url)).pathname === '/api/pm' && options.method === 'POST')
        return new Response(JSON.stringify({error: 'denied'}), {status, headers: {'content-type': 'application/json'}});
      return original(url, options);
    })(globalThis.fetch);
    page.host.querySelectorAll('button').find(b => b.textContent === '退回返工').click();
    const dialog = await until(() => page.doc.querySelector('dialog[open]'), 'rework dialog');
    dialog.querySelector('textarea').value = '账号私有要求';
    dialog.querySelectorAll('button').find(b => b.textContent === '确认退回返工').click();
    await until(() => page.host.childNodes.length === 0, 'ticket view cleared');
    assert.equal(page.doc.querySelector('dialog[open]'), null);
  });
}
