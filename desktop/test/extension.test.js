'use strict';

const assert = require('node:assert/strict');
const { mkdir, mkdtemp, rm, writeFile } = require('node:fs/promises');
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

function withPlatform(t, platform) {
  const desc = Object.getOwnPropertyDescriptor(process, 'platform');
  Object.defineProperty(process, 'platform', { configurable: true, value: platform });
  t.after(() => Object.defineProperty(process, 'platform', desc));
}

function withEnvPath(t, value) {
  const saved = process.env.PATH;
  process.env.PATH = value;
  t.after(() => { process.env.PATH = saved; });
}

async function makeWinLayout(t) {
  const root = await mkdtemp(path.join(tmpdir(), 'kiana win layout '));
  t.after(() => rm(root, { recursive: true, force: true }));
  const binDir = path.join(root, 'bin');
  const exePath = path.join(root, 'releases', '0.2.0', 'bin', 'kiana.exe');
  await mkdir(path.dirname(exePath), { recursive: true });
  await mkdir(binDir, { recursive: true });
  await writeFile(exePath, 'MZ fake exe', { mode: 0o755 });
  await writeFile(path.join(root, 'current'), '0.2.0\r\n');
  const cmdPath = path.join(binDir, 'kiana.cmd');
  await writeFile(cmdPath, [
    '@echo off',
    'setlocal',
    'set "kiana_version="',
    'set /p "kiana_version=" < "%~dp0..\\current"',
    'if not defined kiana_version exit /b 1',
    '"%~dp0..\\releases\\%kiana_version%\\bin\\kiana.exe" %*',
    'exit /b %errorlevel%',
    '',
  ].join('\r\n'));
  return { root, binDir, cmdPath, exePath };
}

test('win32 下 PATH 只有安装器写的 kiana.cmd 时解析到真实 kiana.exe，并能打开终端', async t => {
  withPlatform(t, 'win32');
  const { binDir, cmdPath, exePath } = await makeWinLayout(t);
  assert.notEqual(cmdPath, exePath);
  assert.equal(await executablePath('', binDir), exePath);
  assert.ok(!exePath.endsWith('.cmd'));

  withEnvPath(t, ['', '.', binDir].join(path.delimiter));
  const { vscode, calls } = host({ settings: { executablePath: '' } });
  await openKiana(vscode, 'agent');
  assert.deepEqual(calls.errors, []);
  assert.equal(calls.terminals.length, 1);
  assert.equal(calls.terminals[0].shellPath, exePath);
  assert.deepEqual(calls.terminals[0].shellArgs, ['--app', 'agent']);
});

test('win32 下 PATH 优先 kiana.exe，坏 kiana.cmd 不影响后续目录', async t => {
  withPlatform(t, 'win32');
  const { binDir, exePath } = await makeWinLayout(t);
  const directExe = path.join(binDir, 'kiana.exe');
  await writeFile(directExe, 'MZ direct', { mode: 0o755 });
  assert.equal(await executablePath('', binDir), directExe);

  await rm(directExe);

  const emptyDir = await mkdtemp(path.join(tmpdir(), 'kiana empty bin '));
  t.after(() => rm(emptyDir, { recursive: true, force: true }));
  await writeFile(path.join(emptyDir, 'kiana.cmd'), '@echo off\r\nexit /b 1\r\n');
  assert.equal(await executablePath('', [emptyDir, binDir].join(path.delimiter)), exePath);
});

test('win32 下 configured 为 kiana.cmd 时从 current 或脚本正文解析 kiana.exe，旧文档错误路径报错', async t => {
  withPlatform(t, 'win32');
  const { root, binDir, cmdPath, exePath } = await makeWinLayout(t);
  assert.equal(await executablePath(cmdPath), exePath);

  await rm(path.join(root, 'current'));
  await assert.rejects(executablePath(cmdPath), /kiana\.cmd/, '模板变量 %kiana_version% 不能当版本号目录');
  const resolvedViaScript = path.join(binDir, 'from-script.cmd');
  await writeFile(resolvedViaScript, '@echo off\r\n"%~dp0..\\releases\\0.2.0\\bin\\kiana.exe" %*\r\n');
  assert.equal(await executablePath(resolvedViaScript), exePath, 'current 缺失时按 .cmd 内写死的 releases\\版本\\bin\\kiana.exe 解析');

  const otherVersion = path.join(root, 'releases', '0.3.0', 'bin', 'kiana.exe');
  await mkdir(path.dirname(otherVersion), { recursive: true });
  await writeFile(otherVersion, 'MZ 0.3.0', { mode: 0o755 });
  const literalCmd = path.join(binDir, 'literal-kiana.cmd');
  await writeFile(literalCmd, '@echo off\r\n"%~dp0..\\releases\\0.3.0\\bin\\kiana.exe" %*\r\n');
  assert.equal(await executablePath(literalCmd), otherVersion);

  await writeFile(path.join(root, 'current'), '0.3.0\r\n');
  assert.equal(await executablePath(cmdPath), otherVersion, 'current 文件优先于脚本内旧版本号');

  await writeFile(path.join(root, 'current'), '0.2.0\r\n');
  const opened = host({ settings: { executablePath: cmdPath } });
  await openKiana(opened.vscode, 'work');
  assert.deepEqual(opened.calls.errors, []);
  assert.equal(opened.calls.terminals[0].shellPath, exePath);

  const wrongDocPath = host({ settings: { executablePath: path.join(binDir, 'kiana.exe') } });
  await openKiana(wrongDocPath.vscode, 'agent');
  assert.equal(wrongDocPath.calls.errors.length, 1);
  assert.match(wrongDocPath.calls.errors[0], /找不到/);
  assert.deepEqual(wrongDocPath.calls.commands, [['workbench.action.openSettings', '@ext:kiana.kiana-vscode']]);
  assert.deepEqual(wrongDocPath.calls.terminals, []);
});

test('win32 下无法解析的 kiana.cmd 报错并给出设置入口，不打开终端', async t => {
  withPlatform(t, 'win32');
  const { root, binDir } = await makeWinLayout(t);
  await rm(path.join(root, 'current'));
  const brokenCmd = path.join(binDir, 'broken.cmd');
  await writeFile(brokenCmd, '@echo off\r\necho hello\r\n');
  await assert.rejects(executablePath(brokenCmd), /kiana\.cmd/);
  await assert.rejects(executablePath(path.join(binDir, 'missing.cmd')), /kiana\.cmd/);

  const { vscode, calls } = host({ settings: { executablePath: brokenCmd } });
  await openKiana(vscode, 'agent');
  assert.equal(calls.errors.length, 1);
  assert.match(calls.errors[0], /kiana\.cmd/);
  assert.deepEqual(calls.commands, [['workbench.action.openSettings', '@ext:kiana.kiana-vscode']]);
  assert.deepEqual(calls.terminals, []);

  const onlyBrokenPath = host({ settings: { executablePath: '' } });
  withEnvPath(t, binDir);
  await openKiana(onlyBrokenPath.vscode, 'agent');
  assert.equal(onlyBrokenPath.calls.errors.length, 1);
  assert.match(onlyBrokenPath.calls.errors[0], /找不到/);
  assert.deepEqual(onlyBrokenPath.calls.terminals, []);
});

test('非 win32 平台只查找 kiana 而不是 kiana.cmd', async t => {
  withPlatform(t, 'linux');
  const dir = await mkdtemp(path.join(tmpdir(), 'kiana posix bin '));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await writeFile(path.join(dir, 'kiana.cmd'), 'echo cmd', { mode: 0o755 });
  await assert.rejects(executablePath('', dir), /找不到/);
  const posixExe = path.join(dir, 'kiana');
  await writeFile(posixExe, 'echo posix', { mode: 0o755 });
  assert.equal(await executablePath('', dir), posixExe);
});
