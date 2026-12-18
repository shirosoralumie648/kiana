'use strict';

const { access, stat, constants } = require('node:fs/promises');
const { homedir } = require('node:os');
const path = require('node:path');

async function executablePath(configured, searchPath = process.env.PATH ?? '') {
  if (configured && !path.isAbsolute(configured)) {
    throw new Error('请在 kiana.executablePath 中填写可执行文件的绝对路径。');
  }

  // 不从当前项目、相对目录或空 PATH 项中查找程序。
  const name = process.platform === 'win32' ? 'kiana.exe' : 'kiana';
  const candidates = configured ? [configured] : searchPath.split(path.delimiter)
    .filter(path.isAbsolute)
    .map(dir => path.join(dir, name));
  for (const file of candidates) {
    try {
      await access(file, constants.X_OK);
      if ((await stat(file)).isFile()) return file;
    } catch {
      // 不可执行的候选文件不影响后续 PATH 项。
    }
  }
  throw new Error('找不到可执行的 Kiana。请检查 kiana.executablePath 或 PATH。');
}

async function openKiana(vscode, app) {
  const { window, workspace } = vscode;
  if (!workspace.isTrusted) {
    await window.showWarningMessage('Kiana 只能在受信任的工作区运行。');
    return;
  }
  // The desk follows the user's profile on the workspace host. A selected
  // project is necessary only for a direct Agent or a project Work session.
  const desk = app === 'desk';
  const folders = workspace.workspaceFolders ?? [];
  const accessible = item => ['file', 'vscode-remote'].includes(item.uri.scheme);
  let folder;
  if (desk) {
    if (folders.length && !folders.some(accessible)) {
      await window.showWarningMessage('Kiana 不支持虚拟工作区。');
      return;
    }
  } else {
    if (!folders.length) {
      await window.showWarningMessage('请先打开项目文件夹。');
      return;
    }
    folder = folders.length === 1 ? folders[0] :
      await window.showWorkspaceFolderPick({ placeHolder: '选择 Kiana 的工作目录' });
    if (!folder) return;
    if (!accessible(folder)) {
      await window.showWarningMessage('Kiana 需要可在终端访问的项目目录。');
      return;
    }
  }

  try {
    // 只接受用户或远程主机上的个人设置。命令参数不从工作区文件或命令调用者读取。
    const config = workspace.getConfiguration('kiana');
    const setting = key => config.inspect(key)?.globalValue?.trim() ?? '';
    const model = setting('model');
    if (model && !/^[^-\s/][^\s/]*\/[^\s]+$/u.test(model)) {
      throw new Error('请将 kiana.model 设为渠道/模型名，例如 opencode-go/glm-5.3，或留空。');
    }
    const shellPath = await executablePath(setting('executablePath'));
    if (!workspace.isTrusted) return;
    const shellArgs = desk ? ['work', 'desk'] : ['--app', app];
    if (model) shellArgs.push('--model', model);
    window.createTerminal({
      name: desk ? 'Kiana Work · Personal PM' :
        (app === 'agent' ? 'Kiana Agent' : 'Kiana Work · 项目') + ' — ' + folder.name,
      // This extension runs on the workspace host. The desk selects its own
      // persistent management directory, even in a window without a project.
      cwd: desk ? homedir() : folder.uri,
      shellPath,
      shellArgs,
      isTransient: true,
    }).show();
  } catch (error) {
    const action = '打开设置';
    if (await window.showErrorMessage(error.message, action) === action) {
      await vscode.commands.executeCommand('workbench.action.openSettings', '@ext:kiana.kiana-vscode');
    }
  }
}

function activate(context) {
  const vscode = require('vscode');
  context.subscriptions.push(
    vscode.commands.registerCommand('kiana.openAgent', () => openKiana(vscode, 'agent')),
    vscode.commands.registerCommand('kiana.openWork', () => openKiana(vscode, 'desk')),
    vscode.commands.registerCommand('kiana.openProjectWork', () => openKiana(vscode, 'work')),
  );
}

module.exports = { activate, openKiana, executablePath };
