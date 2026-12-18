'use strict';

const assert = require('node:assert/strict');
const { mkdtemp, rm, writeFile } = require('node:fs/promises');
const { homedir, tmpdir } = require('node:os');
const path = require('node:path');
const test = require('node:test');
const { executablePath, openKiana } = require('../extension');
const manifest = require('../package.json');

const local = { name: '项目 A', uri: { scheme: 'file', path: '/project A' } };
const remote = { name: '项目 B', uri: { scheme: 'vscode-remote', path: '/project B' } };

function host({ folders = [local], selected, settings, trusted = true } = {}) {
  const calls = { terminals: [], warnings: [], errors: [], commands: [], picks: 0 };
  const personal = { executablePath: process.execPath, ...settings };
  const vscode = {
    workspace: {
      isTrusted: trusted,
      workspaceFolders: folders,
      getConfiguration: () => ({
        inspect: key => ({ globalValue: personal[key], workspaceValue: 'project/override' }),
      }),
    },
    window: {
      showWorkspaceFolderPick: () => { calls.picks++; return selected; },
      showWarningMessage: text => calls.warnings.push(text),
      showErrorMessage: (text, action) => { calls.errors.push(text); return action; },
      createTerminal: options => ({ show: () => calls.terminals.push(options) }),
    },
    commands: { executeCommand: (...args) => calls.commands.push(args) },
  };
  return { vscode, calls };
}

test('分别注册 Agent 和 Work，禁止在不受信任或虚拟工作区激活', () => {
  assert.deepEqual(manifest.contributes.commands.map(c => c.command),
    ['kiana.openAgent', 'kiana.openWork', 'kiana.openProjectWork']);
  assert.equal(manifest.capabilities.untrustedWorkspaces.supported, false);
  assert.equal(manifest.capabilities.virtualWorkspaces.supported, false);
  for (const prop of Object.values(manifest.contributes.configuration.properties)) {
    assert.equal(prop.scope, 'machine');
  }
});

test('单目录直接打开 Agent，未指定模型时沿用 Kiana 配置，忽略工作区覆盖项', async () => {
  const { vscode, calls } = host();
  await openKiana(vscode, 'agent');
  assert.equal(calls.picks, 0);
  assert.deepEqual(calls.terminals, [{
    name: 'Kiana Agent — 项目 A', cwd: local.uri, shellPath: process.execPath,
    shellArgs: ['--app', 'agent'], isTransient: true,
  }]);
});

test('从多个目录中选择项目，在同一项目里分别启动 Agent 和 Work', async () => {
  const { vscode, calls } = host({
    folders: [local, remote], selected: remote, settings: { model: ' opencode-go/glm-5.3 ' },
  });
  for (const app of ['agent', 'work']) await openKiana(vscode, app);
  assert.equal(calls.picks, 2);
  assert.deepEqual(calls.terminals.map(t => t.name), ['Kiana Agent — 项目 B', 'Kiana Work · 项目 — 项目 B']);
  for (const [index, app] of ['agent', 'work'].entries()) {
    const terminal = calls.terminals[index];
    assert.equal(terminal.cwd, remote.uri);
    assert.equal(terminal.shellPath, process.execPath);
    assert.deepEqual(terminal.shellArgs, ['--app', app, '--model', 'opencode-go/glm-5.3']);
  }
});

test('取消目录选择时不启动终端或显示错误', async () => {
  const { vscode, calls } = host({ folders: [local, remote] });
  await openKiana(vscode, 'work');
  assert.equal(calls.picks, 1);
  assert.deepEqual([...calls.terminals, ...calls.errors, ...calls.warnings], []);
});

test('拒绝不受信任、空或虚拟工作区', async () => {
  for (const options of [
    { trusted: false }, { folders: [] }, { folders: [{ uri: { scheme: 'memfs' } }] },
  ]) {
    const { vscode, calls } = host(options);
    await openKiana(vscode, 'agent');
    assert.equal(calls.warnings.length, 1);
    assert.deepEqual(calls.terminals, []);
  }
});

test('非法路径或模型名称提示错误并提供设置入口', async () => {
  for (const settings of [
    { executablePath: './kiana' }, { executablePath: path.dirname(process.execPath) },
    { model: 'glm-5.3' }, { model: 'provider/model --flag' }, { model: '--option/model' },
  ]) {
    const { vscode, calls } = host({ settings });
    await openKiana(vscode, 'work');
    assert.equal(calls.errors.length, 1);
    assert.deepEqual(calls.commands, [['workbench.action.openSettings', '@ext:kiana.kiana-vscode']]);
    assert.deepEqual(calls.terminals, []);
  }
});

test('只从 PATH 中的绝对目录查找可执行文件，忽略空项和相对路径', async t => {
  const dir = await mkdtemp(path.join(tmpdir(), 'kiana test '));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const file = path.join(dir, process.platform === 'win32' ? 'kiana.exe' : 'kiana');
  await writeFile(file, '', { mode: 0o755 });
  const relative = path.relative(process.cwd(), dir);
  const ignored = ['', '.', path.isAbsolute(relative) ? './bin' : relative].join(path.delimiter);
  await assert.rejects(executablePath('', ignored), /找不到/);
  assert.equal(await executablePath('', ignored + path.delimiter + dir), file);
});

test('个人工作台无需选择项目，模型沿用用户设置，启动命令不接受工作区覆盖', async () => {
  const { vscode, calls } = host({
    folders: [local, remote], settings: { model: 'example/model' },
  });
  await openKiana(vscode, 'desk');
  assert.equal(calls.picks, 0);
  assert.deepEqual(calls.terminals, [{
    name: 'Kiana Work · Personal PM', cwd: homedir(), shellPath: process.execPath,
    shellArgs: ['work', 'desk', '--model', 'example/model'], isTransient: true,
  }]);
  const blocked = host({ trusted: false });
  await openKiana(blocked.vscode, 'desk');
  assert.deepEqual(blocked.calls.terminals, []);
});

test('受信任的空窗口可以直接打开个人工作台，其他入口仍要求项目', async () => {
  const enabled = new Map(manifest.contributes.commands.map(c => [c.command, c.enablement]));
  assert.equal(enabled.get('kiana.openWork'), 'isWorkspaceTrusted');
  for (const command of ['kiana.openProjectWork', 'kiana.openAgent']) {
    assert.equal(enabled.get(command), 'isWorkspaceTrusted && workspaceFolderCount > 0');
  }
  for (const folders of [undefined, []]) {
    const { vscode, calls } = host();
    vscode.workspace.workspaceFolders = folders;
    for (const app of ['desk', 'agent', 'work']) await openKiana(vscode, app);
    assert.equal(calls.picks, 0);
    assert.equal(calls.warnings.length, 2);
    assert.equal(calls.terminals.length, 1);
    assert.equal(calls.terminals[0].cwd, homedir());
    assert.deepEqual(calls.terminals[0].shellArgs, ['work', 'desk']);
  }
  for (const options of [{ folders: [], trusted: false }, { folders: [{uri:{scheme:'git'}}] }]) {
    const { vscode, calls } = host(options);
    await openKiana(vscode, 'desk');
    assert.deepEqual(calls.terminals, []);
    assert.equal(calls.warnings.length, 1);
  }
});
