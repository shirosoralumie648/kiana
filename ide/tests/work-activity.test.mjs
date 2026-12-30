import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { createRequire } from 'node:module';
import Module from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

const disposable = { dispose() {} };
class EventEmitter {
  event = () => disposable;
  fire() {}
  dispose() {}
}
class TreeItem {
  constructor(label) {
    this.label = label;
  }
}
class ThemeIcon {
  constructor(id) {
    this.id = id;
  }
}
const watcher = { onDidCreate: () => disposable, onDidDelete: () => disposable, dispose() {} };
const vscode = new Proxy(
  {
    EventEmitter,
    TreeItem,
    ThemeIcon,
    StatusBarAlignment: { Left: 1 },
    workspace: {
      isTrusted: true,
      textDocuments: [],
      onDidChangeWorkspaceFolders: () => disposable,
      createFileSystemWatcher: () => watcher,
    },
    window: {
      createStatusBarItem: () => ({ ...disposable, hide() {} }),
      onDidChangeActiveTextEditor: () => disposable,
    },
  },
  {
    get: (target, key) =>
      key in target ? target[key] : typeof key === 'symbol' ? undefined : () => disposable,
  },
);

const originalLoad = Module._load;
let portfolio;
const local = 'local:' + '1'.repeat(64);
let destination = local;
let afterRead;
let delayProbe;
const calls = [];
Module._load = function (id, ...rest) {
  if (id === 'vscode') return vscode;
  if (id === 'node:child_process') {
    const childProcess = originalLoad.call(this, id, ...rest);
    return {
      ...childProcess,
      execFile(_file, args, _options, callback) {
        const probe = args[2] === '--ide-target';
        const value = args[1] === 'home' ? { ready: true } : { tickets: portfolio, conversation: [] };
        const result = probe ? destination : JSON.stringify(value);
        if (!probe) {
          calls.push({ args, target: _options.env.KIANA_IDE_WORK_TARGET });
          afterRead?.(args);
        }
        const complete = () => callback(null, result);
        if (probe && delayProbe) delayProbe(complete);
        else queueMicrotask(complete);
        return { stdin: { end() {} } };
      },
    };
  }
  return originalLoad.call(this, id, ...rest);
};
const require = createRequire(import.meta.url);
const { Project } = require('../extension/out/project.js');
const { Work } = require('../extension/out/work.js');
const { Activity } = require('../extension/out/editor.js');
Module._load = originalLoad;

test('Work.refresh reaches Project.render and a failure action targets its Work card', async (t) => {
  const root = mkdtempSync(join(tmpdir(), 'kiana-work-activity-'));
  const activity = new Activity();
  const messages = [];
  let visible = false;
  const panel = {
    context: { workspaceState: { get: () => undefined, update: async () => {} } },
    activity,
    projects: [],
    selectionRevision: 1,
    updateProjects() {},
    view: {
      visible: true,
      show() {
        visible = true;
      },
      webview: {
        async postMessage(message) {
          messages.push(message);
          return true;
        },
      },
    },
  };
  const project = new Project(panel, root, 'Alpha');
  panel.current = project;
  project.mode = 'work';
  const host = { bin: '/test-bin', root, location: 'local' };
  const work = new Work(host, () => project.render());
  project.work = work;
  const failure = {
    id: 'failed-1',
    objective: 'same title',
    state: 'failed',
    updatedAtMs: 1,
    receipt: null,
    activity: { reports: [{ state: 'failed', atMs: 1, read: false }] },
  };
  const successes = Array.from({ length: 10 }, (_, index) => ({
    id: 'accepted-' + index,
    objective: 'same title',
    state: 'accepted',
    updatedAtMs: index + 100,
    acceptance: { status: 'accepted' },
  }));
  portfolio = [...successes, failure];
  t.after(async () => {
    await project.close();
    activity.dispose();
    rmSync(root, { recursive: true, force: true });
  });

  await work.refresh();
  let rows = activity.getChildren();
  assert.equal(rows[0].label, '失败 · same title');
  assert.equal(rows[0].command.command, 'kiana.workTicket');
  assert.equal(rows[0].command.arguments[0], 'failed-1');
  assert.equal(rows[1].command.command, 'kiana.workTicket');
  const [id, ...binding] = rows[1].command.arguments;
  assert.equal(id, 'accepted-9');
  assert.deepEqual(binding, [project.scope, 1, work.epoch]);
  assert.ok(!JSON.stringify(messages).includes(local));
  assert.equal(project.isCurrentWorkRow(...binding), true);
  assert.equal(project.isCurrentWorkRow('other', 1, work.epoch), false);
  panel.selectionRevision++;
  assert.equal(project.isCurrentWorkRow(...binding), false);
  host.location = 'cloud';
  assert.equal(project.isCurrentWorkRow(project.scope, 2, work.epoch), false);
  host.location = 'local';
  assert.match(rows[0].description, /验收：暂无结果/);
  const state = messages.findLast((message) => message.action === 'state');
  assert.equal(state.tickets.length, 11);
  assert.equal(state.tickets.at(-1).id, 'failed-1');

  portfolio = [];
  await work.refresh();
  rows = activity.getChildren();
  assert.equal(rows[0].label, '暂无 Work 任务或验收结果');
  portfolio = [...successes, failure];
  await work.refresh();
  rows = activity.getChildren();
  assert.equal(rows[0].label, '失败 · same title');

  await project.receive({ action: 'mode', value: 'agent' });
  project.focusWorkTicket(id);
  assert.equal(messages.findLast((m) => m.action === 'focusWorkTicket').id, id);
  assert.equal(messages.findLast((m) => m.action === 'state').mode, 'work');
  project.focusWorkTicket('failed-1');
  assert.equal(work.tickets.at(-1).activity.reports[0].read, false);
  assert.equal(visible, true);
  assert.deepEqual(messages.filter((message) => message.action === 'focusWorkTicket').at(-1), {
    action: 'focusWorkTicket',
    workEpoch: work.epoch,
    scope: project.scope,
    id: 'failed-1',
  });
});

test('a visible Agent view refreshes activity without exposing Work chat or actions', async (t) => {
  const root = mkdtempSync(join(tmpdir(), 'kiana-agent-activity-'));
  const activity = new Activity();
  const messages = [];
  const panel = {
    context: { workspaceState: { get: () => undefined, update: async () => {} } },
    activity,
    projects: [],
    updateProjects() {},
    view: {
      visible: true,
      webview: {
        async postMessage(message) {
          messages.push(message);
          return true;
        },
      },
    },
  };
  const project = new Project(panel, root, 'Alpha');
  panel.current = project;
  const work = new Work({ bin: '/test-bin', root, location: 'local' }, () => project.render());
  project.work = work;
  t.after(async () => {
    await project.close();
    activity.dispose();
    rmSync(root, { recursive: true, force: true });
  });

  const ticket = { id: 'running-1', objective: 'in progress', state: 'running' };
  const handled = {
    id: 'handled-1',
    objective: 'already read',
    state: 'failed',
    activity: { reports: [{ state: 'failed', read: true }] },
  };
  portfolio = [ticket, handled];
  project.visible(true);
  await new Promise(setImmediate);
  assert.deepEqual(
    activity.getChildren().map((row) => row.label),
    ['in progress', 'already read'],
  );
  assert.equal(work.tickets[1].activity.reports[0].read, true);
  assert.equal(work.decisions(work.tickets[0]).length, 0);
  await project.receive({ action: 'mode', value: 'work' });
  await new Promise(setImmediate);
  work.messages = [{ role: 'user', text: 'private' }];
  portfolio = [handled];
  await project.receive({ action: 'mode', value: 'agent' });
  await new Promise(setImmediate);
  assert.equal(activity.getChildren()[0].label, 'already read');
  const state = messages.findLast((m) => m.action === 'state');
  assert.equal(state.mode, 'agent');
  assert.deepEqual(state.tickets, []);
  assert.ok(!JSON.stringify(state.messages).includes('private'));
  project.visible(false);
  assert.equal(work.timer, undefined);
});

test('late reads cannot replace a newer selection or survive a destination change', async (t) => {
  const host = { bin: '/test-bin', root: '/unused', location: 'local' };
  const work = new Work(host, () => {});
  t.after(() => work.dispose());
  portfolio = [{ id: 'old', state: 'running' }];
  const old = work.refresh();
  await Promise.resolve();
  work.show(false);
  portfolio = [{ id: 'current', state: 'running' }];
  const current = work.refresh();
  await old;
  assert.notEqual(work.tickets[0]?.taskId, 'old');
  await current;
  assert.equal(work.tickets[0].taskId, 'current');

  const pending = work.refresh();
  await Promise.resolve();
  host.location = 'cloud';
  await pending;
  assert.deepEqual(work.tickets, []);
  assert.match(work.warning, /无法核对管家/);
});

for (const location of ['cloud', 'selfhost']) {
  test(
    location + ' rejects late status, send and decision results when the same category changes',
    async (t) => {
      const work = new Work({ bin: '/test-bin', root: '/unused', location }, () => {});
      t.after(() => {
        destination = local;
        afterRead = undefined;
        work.dispose();
      });
      const first = 'a'.repeat(64);
      const second = 'b'.repeat(64);
      const approval = {
        requestId: 'req',
        instanceId: 'original',
        expiresAt: Date.now() + 60000,
        allowOnce: true,
        tool: 'check',
      };
      portfolio = [{ taskId: 'same', objective: 'same', state: 'running', approvals: [approval] }];
      destination = first;
      await work.refresh();
      const epoch = work.epoch;
      const choice = work.decisions(work.tickets[0])[0];
      assert.deepEqual(choice.args, ['approve', 'same', 'req', 'original', '--confirm']);
      assert.equal(calls.at(-1).target, first);
      destination = second;
      assert.equal(await work.verify(epoch), false);
      assert.deepEqual(work.tickets, []);
      await work.refresh();
      assert.notEqual(epoch, work.epoch);
      const count = calls.length;
      await work.decide(choice, epoch);
      assert.equal(calls.length, count);
      work.tickets[0].approvals[0].instanceId = 'replacement';
      await assert.rejects(work.decide(choice, work.epoch), /stale/);

      for (const action of ['status', 'send', 'approve']) {
        destination = first;
        await work.refresh();
        afterRead = (args) => {
          if (args[2] === action) destination = second;
        };
        if (action === 'status') await work.refresh();
        if (action === 'send') await work.send('test');
        if (action === 'approve') await work.decide(choice, work.epoch);
        afterRead = undefined;
        assert.equal(calls.at(-1).args[2], action);
        assert.equal(calls.at(-1).target, first);
        assert.equal(work.epoch, undefined);
        assert.deepEqual(work.tickets, []);
        assert.deepEqual(work.messages, []);
      }
      destination = '';
      const before = calls.length;
      await work.refresh();
      assert.equal(await work.send('unbound'), false);
      assert.equal(calls.length, before);
    },
  );
}

test('returning to a project hides the old Work desk until verification succeeds', async (t) => {
  const root = mkdtempSync(join(tmpdir(), 'kiana-work-return-'));
  const activity = new Activity();
  const states = [];
  const panel = {
    context: { workspaceState: { get: () => undefined, update: async () => {} } },
    activity,
    projects: [],
    selectionRevision: 1,
    updateProjects() {},
    view: {
      visible: true,
      webview: {
        async postMessage(message) {
          if (message.action === 'state') states.push(message);
          return true;
        },
      },
    },
  };
  const project = new Project(panel, root, 'Alpha');
  panel.current = project;
  project.mode = 'work';
  const work = new Work({ bin: '/test-bin', root, location: 'cloud' }, () => project.render());
  project.work = work;
  t.after(async () => {
    delayProbe = undefined;
    destination = local;
    await project.close();
    activity.dispose();
    rmSync(root, { recursive: true, force: true });
  });
  destination = 'a'.repeat(64);
  portfolio = [{ taskId: 'id', objective: 'old desk', state: 'running' }];
  await work.refresh();
  const epoch = work.epoch;
  const draft = work.draftSlot;
  assert.ok(draft);
  work.messages = [{ role: 'user', text: 'private message' }];
  project.giveBack('private draft', 'work');
  assert.equal(states.at(-1).unsent.text, 'private draft');
  panel.current = {};
  project.visible(false);
  panel.current = project;
  panel.selectionRevision += 2;
  states.length = 0;
  project.render();
  let release;
  delayProbe = (complete) => {
    release = complete;
  };
  project.visible(true);
  assert.equal(typeof release, 'function');
  for (const row of states) {
    assert.deepEqual(row.tickets, []);
    assert.deepEqual(row.messages, []);
    assert.equal(row.workEpoch, undefined);
    assert.equal(row.workDraft, undefined);
    assert.equal(row.unsent, undefined);
  }
  assert.ok(!activity.getChildren().some((row) => row.label === 'old desk'));
  delayProbe = undefined;
  release();
  await new Promise(setImmediate);
  assert.notEqual(work.epoch, epoch);
  assert.equal(states.at(-1).workDraft, draft);
  assert.equal(states.at(-1).unsent.text, 'private draft');
  destination = '';
  await work.refresh();
  assert.equal(states.at(-1).workDraft, undefined);
  assert.equal(states.at(-1).unsent, undefined);
  destination = 'a'.repeat(64);
  await work.refresh();
  assert.equal(states.at(-1).workDraft, draft);
  assert.equal(states.at(-1).unsent.text, 'private draft');
  project.visible(false);
  destination = 'b'.repeat(64);
  portfolio = [];
  project.visible(true);
  await new Promise(setImmediate);
  assert.notEqual(work.draftSlot, draft);
  assert.equal(states.at(-1).unsent, undefined);
  assert.deepEqual(states.at(-1).tickets, []);
});

test('hiding during a send or decision cannot republish the old desk', async (t) => {
  const work = new Work({ bin: '/test-bin', root: '/unused', location: 'cloud' }, () => {});
  t.after(() => {
    destination = local;
    work.dispose();
  });
  destination = 'a'.repeat(64);
  portfolio = [{ taskId: 'id', state: 'running', objective: 'old desk' }];
  for (const action of ['send', 'cancel']) {
    await work.refresh();
    const old = work.epoch;
    const pending =
      action === 'send' ? work.send('private') : work.decide(work.decisions(work.tickets[0])[0], old);
    work.show(false);
    await pending;
    assert.equal(work.epoch, undefined);
    assert.deepEqual(work.messages, []);
    assert.deepEqual(work.tickets, []);
    await work.refresh();
    assert.notEqual(work.epoch, old);
  }
});
