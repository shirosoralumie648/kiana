import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import ts from 'typescript';

// Compile this pure projection in memory, so the test does not need a packaged extension.
const source = readFileSync(new URL('../extension/src/work_projection.ts', import.meta.url), 'utf8');
const compiled = ts.transpileModule(source, {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ES2022 },
}).outputText;
const { activityTickets, workProjection } = await import(
  'data:text/javascript;base64,' + Buffer.from(compiled).toString('base64')
);

const focusSource = readFileSync(new URL('../extension/src/work_ticket_focus.ts', import.meta.url), 'utf8');
const focusCompiled = ts.transpileModule(focusSource, {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ES2022 },
}).outputText;
const { focusWorkTicket } = await import(
  'data:text/javascript;base64,' + Buffer.from(focusCompiled).toString('base64')
);

test('renders actual routing and acceptance without substituting acceptance criteria', () => {
  const ticket = {
    state: 'accepted',
    project: 'demo',
    routing: { decision: 'project', reason: '已绑定项目' },
    acceptance: { status: 'failed', detail: '独立验收未通过' },
    acceptanceCriteria: ['测试必须通过'],
    receipt: {
      progress: { checks: 'passed', checkResults: [{ family: 'tests_passed', status: 'passed' }] },
    },
  };
  const result = workProjection(ticket);
  assert.match(result.routeDetail, /派工项目：demo/);
  assert.match(result.routeDetail, /路由：project/);
  assert.match(result.routeDetail, /原因：已绑定项目/);
  assert.match(result.resultDetail, /验收：未通过/);
  assert.match(result.resultDetail, /独立验收未通过/);
  assert.match(result.resultDetail, /第 1 项 · 测试命令 · 通过/);
  assert.doesNotMatch(result.resultDetail, /测试必须通过/);
});

test('maps persisted acceptance decisions separately from checks', () => {
  assert.equal(
    workProjection({ state: 'accepted', acceptance: { status: 'accepted' } }).result,
    '验收：已验收',
  );
  assert.equal(
    workProjection({ state: 'needs_review', acceptance: { status: 'rejected' } }).result,
    '验收：未通过验收',
  );
});

test('missing fields, remote route note and historical checks remain distinct', () => {
  const missing = workProjection({ state: 'queued', project: 'sample', acceptanceCriteria: ['test'] });
  assert.equal(missing.route, '路由：暂无记录');
  assert.equal(missing.result, '验收：暂无结果');
  assert.equal(missing.hasResult, false);
  assert.equal(
    workProjection({ state: 'queued', plan: { routingNote: '候选设备 A' } }).route,
    '路由说明：候选设备 A',
  );
  const old = workProjection({
    state: 'accepted',
    outdated: true,
    receipt: { progress: { checks: 'unverified' } },
  });
  assert.equal(old.result, '检查（历史，需复核）：尚未验证');
});

test('activity keeps active work and recent completed results while excluding unrelated completed tasks', () => {
  const active = { state: 'running' };
  const noResult = { state: 'accepted', updatedAtMs: 99 };
  const older = { state: 'failed', updatedAtMs: 1, acceptance: { status: 'failed' } };
  const newer = { state: 'accepted', updatedAtMs: 2, receipt: { progress: { checks: 'passed' } } };
  assert.deepEqual(activityTickets([noResult, older, active, newer], [active]), [active, newer, older]);
  assert.deepEqual(activityTickets([], []), []);
});

test('unread receipt-less failures outrank ten newer results; explicit read returns them to history', () => {
  const failure = (id, title, read = false, atMs = 1, receipt = null) => ({
    taskId: id,
    objective: title,
    state: 'failed',
    updatedAtMs: atMs,
    receipt,
    activity: { reports: [{ state: 'failed', read, atMs }] },
  });
  const success = (id, updatedAtMs) => ({
    taskId: id,
    objective: id,
    state: 'accepted',
    updatedAtMs,
    acceptance: { status: 'accepted' },
  });
  const noReceipt = failure('failed-1', 'same title');
  const newer = Array.from({ length: 10 }, (_, index) => success('ok-' + index, 100 + index));
  const checkedFailure = failure('failed-2', 'same title', false, 2, {
    progress: { checks: 'failed' },
  });
  assert.equal(workProjection(noReceipt).result, '验收：暂无结果');
  assert.deepEqual(activityTickets([noReceipt, ...newer], [])[0], noReceipt);
  assert.deepEqual(activityTickets([...newer, checkedFailure], [])[0], checkedFailure);
  const handled = failure('failed-3', 'same title', true);
  const sameTitle = activityTickets([noReceipt, handled], []);
  assert.equal(sameTitle[0], noReceipt);
  assert.equal(sameTitle[1], handled);
  assert.deepEqual(activityTickets([failure('read-1', 'handled', true)], [])[0].taskId, 'read-1');

  const queued = { taskId: 'queued', state: 'queued' };
  const review = { taskId: 'review', state: 'needs_review' };
  assert.deepEqual(activityTickets([queued, review], [queued, review]), [queued, review]);
});

test('ticket focus remains bound to the original project across delayed view focus', async () => {
  const original = {
    scope: 'alpha',
    focused: [],
    focusWorkTicket(id) {
      this.focused.push(id);
    },
  };
  const selected = {
    scope: 'beta',
    focused: [],
    focusWorkTicket(id) {
      this.focused.push(id);
    },
  };
  let current = original;
  let resume;
  const delayed = new Promise((resolve) => (resume = resolve));
  const pending = focusWorkTicket(
    original,
    () => current,
    'failure-1',
    () => delayed,
  );
  current = selected;
  resume();
  assert.equal(await pending, false);
  assert.deepEqual(original.focused, []);
  assert.deepEqual(selected.focused, []);
});

test('the Work ticket card renders the supplied projection and keeps decisions', async () => {
  const vm = await import('node:vm');
  const panel = readFileSync(new URL('../extension/media/panel.js', import.meta.url), 'utf8');
  const start = panel.indexOf('function ticket(t) {');
  const end = panel.indexOf('\nfunction field(', start);
  assert.ok(start >= 0 && end > start, 'ticket renderer is present');
  const node = (tag, value = '') => ({
    tag,
    value,
    dataset: {},
    children: [],
    get childElementCount() {
      return this.children.length;
    },
    append(...children) {
      this.children.push(...children);
    },
  });
  const context = {
    card: (title) => node('section', title),
    el: node,
    button: (label) => node('button', label),
    post() {},
  };
  const render = vm.runInNewContext(`(${panel.slice(start, end)})`, context);
  const result = render({
    id: 't1',
    project: '项目',
    state: 'needs_review',
    objective: '完成任务',
    projection: { routeDetail: '派工项目：项目\n路由：本地', resultDetail: '验收：未通过\n待复核' },
    decisions: ['确认'],
  });
  assert.equal(result.dataset.ticketId, 't1');
  const values = result.children.map((child) => child.value);
  assert.ok(values.includes('派工项目：项目\n路由：本地'));
  assert.ok(values.includes('验收：未通过\n待复核'));
  assert.equal(result.children.at(-1).children[0].value, '确认');
});

test('panel DOM focuses only the requested ticket in the current project scope', () => {
  const panel = readFileSync(new URL('../extension/media/panel.js', import.meta.url), 'utf8');
  const start = panel.indexOf("if (data.action === 'focusWorkTicket'");
  const end = panel.indexOf("\n  if (data.action === 'addTag'", start);
  assert.ok(start >= 0 && end > start, 'the Work ticket focus handler is present');
  const tickets = {
    children: [
      {
        dataset: { ticketId: 'failed-1' },
        scrollCount: 0,
        focusCount: 0,
        scrollIntoView(options) {
          this.scrollCount++;
          this.options = options;
        },
        focus() {
          this.focusCount++;
        },
      },
    ],
  };
  const handler = vm.runInNewContext(
    `(data, current) => { if (data.scope !== current.scope) return; ${panel.slice(start, end)} }`,
    { $: (id) => (id === 'tickets' ? tickets : undefined) },
  );
  handler({ action: 'focusWorkTicket', scope: 'alpha', id: 'failed-1' }, { scope: 'alpha' });
  assert.equal(tickets.children[0].scrollCount, 1);
  assert.equal(tickets.children[0].focusCount, 1);
  assert.equal(tickets.children[0].options.block, 'center');
  handler({ action: 'focusWorkTicket', scope: 'alpha', id: 'failed-1' }, { scope: 'beta' });
  assert.equal(tickets.children[0].scrollCount, 1);
});
