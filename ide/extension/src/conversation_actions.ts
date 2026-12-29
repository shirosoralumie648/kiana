import * as vscode from 'vscode';
import { relative, resolve, isAbsolute } from 'node:path';
import { realpath } from 'node:fs/promises';
import type { Message } from './host';

const bareFileExtensions = new Set([
  'c',
  'cfg',
  'conf',
  'cpp',
  'cs',
  'css',
  'csv',
  'go',
  'h',
  'hpp',
  'html',
  'java',
  'js',
  'json',
  'jsx',
  'kt',
  'lock',
  'md',
  'mdx',
  'mjs',
  'py',
  'rb',
  'rs',
  'scss',
  'sh',
  'sql',
  'swift',
  'toml',
  'ts',
  'tsx',
  'txt',
  'vue',
  'xml',
  'yaml',
  'yml',
]);

function within(root: string, file: string) {
  const path = relative(root, file);
  return path !== '..' && !path.startsWith('../') && !path.startsWith('..\\') && !isAbsolute(path);
}

async function workspacePath(root: string, raw: string) {
  if (!root || !vscode.workspace.isTrusted || /[\u0000-\u001f\\]/u.test(raw)) return;
  if (/^[A-Za-z]:/u.test(raw) || /^[A-Za-z][A-Za-z0-9+.-]*:\/\//u.test(raw)) return;
  const match = /^(.+?)(?::([1-9]\d{0,6}))?$/u.exec(raw);
  if (
    !match?.[1] ||
    isAbsolute(match[1]) ||
    match[1].split('/').some((part) => !part || part === '..')
  )
    return;
  const extension = /\.([A-Za-z0-9]+)$/u.exec(match[1])?.[1]?.toLowerCase();
  if (!match[2] && !match[1].includes('/') && !bareFileExtensions.has(extension ?? '')) return;
  if (!/(?:^|\/)[^/:]+\.[A-Za-z0-9]+$/u.test(match[1])) return;
  const base = await realpath(root).catch(() => '');
  if (!base) return;
  const file = await realpath(resolve(base, match[1])).catch(() => '');
  if (!file) return;
  return within(base, file) ? { uri: vscode.Uri.file(file), line: Number(match[2] ?? 1) - 1 } : undefined;
}

export async function conversationAction(
  message: Record<string, unknown>,
  root: string,
  store: vscode.Memento,
  messages: Message[],
  retry: (text: string) => Promise<void>,
) {
  const { kind, value, id } = message;
  const source = messages.find((row) => row.id === id);
  if (kind === 'like' || kind === 'dislike') {
    if (!source || source.role !== 'assistant' || typeof id !== 'string') return;
    const recorded = store.get<Record<string, string>>('conversation-feedback', {});
    const rows = Object.entries({ ...recorded, [id]: kind }).slice(-100);
    await store.update('conversation-feedback', Object.fromEntries(rows));
    return;
  }
  if (kind === 'retry') {
    const position = source ? messages.indexOf(source) : -1;
    if (position === -1) return;
    const prompt = messages
      .slice(0, position)
      .reverse()
      .find((row) => row.role === 'user');
    if (
      prompt &&
      (await vscode.window.showWarningMessage(
        '将使用当前设置再次发送上一条用户消息。',
        { modal: true },
        '重新发送',
      )) === '重新发送'
    )
      await retry(prompt.text);
    return;
  }
  if (typeof value !== 'string' || value.length > 64000) return;
  if (kind === 'copy') {
    await vscode.env.clipboard.writeText(value);
    return;
  }
  // Code actions are available only for bytes visible in the retained reply.
  if (!source || source.role !== 'assistant' || !source.text.includes(value)) return;
  if (kind === 'symbol') {
    if (!root || !vscode.workspace.isTrusted || !/^[A-Za-z_][A-Za-z0-9_]{0,79}$/u.test(value)) return;
    const base = await realpath(root);
    const matches =
      (await vscode.commands.executeCommand<vscode.SymbolInformation[]>(
        'vscode.executeWorkspaceSymbolProvider',
        value,
      )) ?? [];
    const safe = [];
    for (const symbol of matches.slice(0, 100)) {
      if (symbol.name !== value || symbol.location.uri.scheme !== 'file') continue;
      const path = await realpath(symbol.location.uri.fsPath).catch(() => '');
      if (path && within(base, path)) safe.push(symbol);
    }
    const choices = safe.map((symbol) => ({
      label: symbol.name,
      description: relative(base, symbol.location.uri.fsPath),
      symbol,
    }));
    const target =
      choices.length === 1
        ? choices[0]
        : choices.length > 1
          ? await vscode.window.showQuickPick(choices, { placeHolder: '选择函数定义' })
          : undefined;
    if (target) {
      const uri = target.symbol.location.uri;
      if (!within(base, await realpath(uri.fsPath))) return;
      const doc = await vscode.workspace.openTextDocument(uri);
      await vscode.window.showTextDocument(doc, { selection: target.symbol.location.range });
    }
    return;
  }
  if (kind === 'open') {
    const target = await workspacePath(root, value);
    if (!target) {
      await vscode.window.showInformationMessage(
        '无法打开文件引用：路径无效、文件不存在或不在当前可信工作区内。',
      );
      return;
    }
    let document: vscode.TextDocument;
    try {
      document = await vscode.workspace.openTextDocument(target.uri);
    } catch {
      await vscode.window.showInformationMessage('无法打开文件引用：无法读取目标文件。');
      return;
    }
    if (target.line >= document.lineCount) {
      await vscode.window.showInformationMessage('无法打开文件引用：行号超出文件范围。');
      return;
    }
    await vscode.window.showTextDocument(document, {
      selection: new vscode.Range(target.line, 0, target.line, 0),
    });
    return;
  }
  if (kind !== 'insert' && kind !== 'patch') return;
  const editor = vscode.window.activeTextEditor;
  if (!editor || editor.document.uri.scheme !== 'file' || !vscode.workspace.isTrusted || !root) return;
  const base = await realpath(root),
    file = await realpath(editor.document.uri.fsPath);
  if (!within(base, file)) return;
  if (kind === 'insert') {
    await editor.edit((edit) => edit.insert(editor.selection.active, value));
    return;
  }
  if (editor.selection.isEmpty) {
    await vscode.window.showInformationMessage('先选择文件中要替换的内容，再预览应用代码块。');
    return;
  }
  const doc = editor.document;
  if (doc.getText().length > 1_000_000) return;
  const selection = editor.selection;
  const version = doc.version;
  const initial = doc.getText();
  const proposed =
    initial.slice(0, doc.offsetAt(selection.start)) + value + initial.slice(doc.offsetAt(selection.end));
  const preview = await vscode.workspace.openTextDocument({ language: doc.languageId, content: proposed });
  await vscode.commands.executeCommand('vscode.diff', doc.uri, preview.uri, 'Kiana · 应用代码块预览');
  if (
    (await vscode.window.showWarningMessage('应用预览中的选区更改？', { modal: true }, '应用')) !==
      '应用' ||
    doc.version !== version ||
    !vscode.workspace.isTrusted ||
    (await realpath(doc.uri.fsPath)) !== file
  )
    return;
  const confirmed = await vscode.window.showTextDocument(doc);
  if (doc.version !== version) return;
  await confirmed.edit((edit) => edit.replace(selection, value));
}
