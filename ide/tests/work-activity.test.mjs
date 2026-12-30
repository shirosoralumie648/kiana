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
Module._load = function (id, ...rest) {
  if (id === 'vscode') return vscode;
  if (id === 'node:child_process') {
    const childProcess = originalLoad.call(this, id, ...rest);
    return {
      ...childProcess,
      execFile(_file, args, _options, callback) {
        const value = args[1] === 'home' ? { ready: true } : { tickets: portfolio };
        queueMicrotask(() => callback(null, JSON.stringify(value)));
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
    updateProjects() {},
    view: {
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
  const work = new Work({ bin: '/test-bin', root, location: 'local' }, () => project.render());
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

  project.focusWorkTicket('failed-1');
  assert.equal(visible, true);
  assert.deepEqual(messages.filter((message) => message.action === 'focusWorkTicket').at(-1), {
    action: 'focusWorkTicket',
    scope: project.scope,
    id: 'failed-1',
  });
});
