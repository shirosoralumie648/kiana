import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import Module, { createRequire } from 'node:module';
import { test } from 'node:test';

const require = createRequire(import.meta.url);
const projectPath = require.resolve('../extension/src/project.ts');
const ts = require('typescript');
const load = Module._load;
const extension = Module._extensions['.ts'];
const deferred = () => {
  let resolve;
  const promise = new Promise((done) => {
    resolve = done;
  });
  return { promise, resolve };
};
class FakeHost {
  static last;
  constructor() {
    FakeHost.last = this;
  }
  ready = true;
  readable = true;
  syncVersion = 1;
  settingsResult = deferred();
  activeResult = deferred();
  async start() {}
  watch(_cursor, connected, _frame, _lost, health) {
    this.health = health;
    this.connected = connected;
  }
  settings() {
    return this.settingsResult.promise;
  }
  active() {
    return this.activeResult.promise;
  }
}
class Empty {
  dispose() {}
}
Module._load = function (name, parent, ...args) {
  if (name === 'vscode') return { commands: { executeCommand() {} }, workspace: { isTrusted: true } };
  if (parent?.filename === projectPath && name === './host')
    return { Host: FakeHost, HostError: Error, withTurnUsage: (items) => items, asMessage: () => [] };
  if (parent?.filename === projectPath && name === './editor')
    return { EditorReview: Empty, ApprovalTerminal: Empty };
  if (parent?.filename === projectPath && name === './work') return { Work: Empty };
  return load.call(this, name, parent, ...args);
};
Module._extensions['.ts'] = (module, filename) => {
  module._compile(
    ts.transpileModule(readFileSync(filename, 'utf8'), {
      compilerOptions: { module: ts.ModuleKind.CommonJS },
    }).outputText,
    filename,
  );
};
const { Project } = require(projectPath);
Module._load = load;
Module._extensions['.ts'] = extension;

test('a recovered stream restarts model reads once without restoring tabs or advancing the queue', async () => {
  const project = Object.create(Project.prototype);
  const calls = [];
  Object.assign(project, {
    root: '/project',
    panel: { context: { asAbsolutePath: () => '/fake' } },
    render() {},
    syncSessionModel: () => calls.push('session'),
    loadModelChoices: () => calls.push('choices'),
    restoreActive: async () => calls.push('restore'),
    advanceQueue: async () => calls.push('queue'),
  });
  await project.connect();
  const host = FakeHost.last;
  host.ready = false;
  host.syncVersion++;
  host.health(true, 1);
  assert.deepEqual(calls, []);
  host.ready = true;
  host.health(false, 2);
  host.health(false, 3);
  assert.deepEqual(calls, ['session', 'choices']);
});

test('old connection and planning requests cannot publish after the stream generation changes', async () => {
  const project = Object.create(Project.prototype);
  Object.assign(project, {
    root: '/project',
    panel: { context: { asAbsolutePath: () => '/fake' } },
    disposed: false,
    sessionGeneration: 1,
    scope: 'test',
    render() {},
    refresh: async () => {
      throw Error('stale refresh');
    },
    restoreActive: async () => {
      throw Error('stale restore');
    },
    refreshEnvironment() {},
  });
  await project.connect();
  const host = FakeHost.last;
  const first = host.connected({ session_id: 's' });
  host.syncVersion++;
  host.settingsResult.resolve({ old: true });
  await first;
  assert.equal(project.settings, undefined);

  const planning = deferred();
  host.planningDialogs = () => planning.promise;
  project.snapshot = { session_id: 's', planning: {}, active_turn: false };
  project.planningDialogs = [];
  const poll = project.pollPlanning();
  host.syncVersion++;
  planning.resolve([{ request_id: 'stale' }]);
  await poll;
  assert.deepEqual(project.planningDialogs, []);
});

test('refresh stopped during persistence cannot publish a stale cursor or clear uncertainty', async () => {
  const project = Object.create(Project.prototype);
  const gate = deferred();
  let cursorWrites = 0;
  let rendered = false;
  const view = { session_id: 's', watermark_seq: 2, active_turn: {} };
  const host = {
    readable: true,
    ready: false,
    syncVersion: 1,
    approvals: async () => [],
    history: async () => [],
    sessions: async () => [],
    sessionStats: async () => ({}),
  };
  Object.assign(project, {
    host,
    snapshot: view,
    disposed: false,
    sessionUncertain: true,
    sessionGeneration: 1,
    panel: {
      context: {
        workspaceState: {
          update: () => {
            cursorWrites++;
          },
        },
      },
    },
    store: { version: 1, items: [], tabs: [], active: '' },
    adoptSession: () => false,
    syncSessionModel() {},
    updateActiveFile() {},
    pollPlanning: async () => {},
    checkQueueDestination() {},
    scheduleThumbnails() {},
    checkStarted() {},
    updateActiveRecord() {},
    persistStore: () => gate.promise,
    render() {
      rendered = true;
    },
  });
  const refresh = project.refreshOnce(view);
  for (let i = 0; i < 10; i++) await Promise.resolve();
  host.syncVersion++;
  gate.resolve();
  await refresh;
  assert.equal(cursorWrites, 0);
  assert.equal(project.sessionUncertain, true);
  assert.equal(rendered, false);
});

test('cursor writes remain ordered when a new connection arrives during an old write', async () => {
  const project = Object.create(Project.prototype);
  const gate = deferred();
  const writes = [];
  const first = { session_id: 's', watermark_seq: 1, active_turn: {} };
  const next = { session_id: 's', watermark_seq: 2, active_turn: {} };
  const host = {
    readable: true,
    ready: true,
    syncVersion: 1,
    approvals: async () => [],
    history: async () => [],
    sessions: async () => [],
    sessionStats: async () => ({}),
  };
  Object.assign(project, {
    host,
    snapshot: first,
    disposed: false,
    sessionUncertain: true,
    sessionGeneration: 1,
    panel: {
      context: {
        workspaceState: {
          update: (_key, value) => {
            writes.push(value.seq);
            return writes.length === 1 ? gate.promise : Promise.resolve();
          },
        },
      },
    },
    store: { version: 1, items: [], tabs: [], active: '' },
    adoptSession: (view) => {
      project.snapshot = view;
      return false;
    },
    syncSessionModel() {},
    updateActiveFile() {},
    pollPlanning: async () => {},
    checkQueueDestination() {},
    scheduleThumbnails() {},
    checkStarted() {},
    updateActiveRecord() {},
    persistStore: async () => {},
    render() {},
    notifyInterruption() {},
    loadModelChoices() {},
  });
  const oldRefresh = project.refresh(first);
  for (let i = 0; i < 20; i++) await Promise.resolve();
  assert.deepEqual(writes, [1]);
  host.syncVersion++;
  const newRefresh = project.refresh(next);
  for (let i = 0; i < 5; i++) await Promise.resolve();
  assert.deepEqual(writes, [1]);
  gate.resolve();
  await Promise.all([oldRefresh, newRefresh]);
  assert.deepEqual(writes, [1, 2]);
  assert.equal(project.sessionUncertain, false);
});

test('cursor writes from replacement Project instances stay ordered', async () => {
  const gate = deferred();
  const writes = [];
  const context = {
    workspaceState: {
      update: (_key, value) => {
        writes.push(value.seq);
        return writes.length === 1 ? gate.promise : Promise.resolve();
      },
    },
  };
  const oldProject = Object.create(Project.prototype);
  const newProject = Object.create(Project.prototype);
  Object.assign(oldProject, { storageKey: 'same-project', panel: { context } });
  Object.assign(newProject, { storageKey: 'same-project', panel: { context } });
  let oldCurrent = true;
  const first = oldProject.persistCursor({ session_id: 's', watermark_seq: 1 }, () => oldCurrent);
  await Promise.resolve();
  await Promise.resolve();
  oldCurrent = false;
  const second = newProject.persistCursor({ session_id: 's', watermark_seq: 2 }, () => true);
  await Promise.resolve();
  assert.deepEqual(writes, [1]);
  gate.resolve();
  await Promise.all([first, second]);
  assert.deepEqual(writes, [1, 2]);
});
