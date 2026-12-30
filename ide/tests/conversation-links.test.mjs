import assert from 'node:assert/strict';
import { mkdtemp, mkdir, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { runInNewContext } from 'node:vm';
import { test } from 'node:test';
import ts from 'typescript';

test('reply file buttons open real files from their trusted workspace at the requested line', async (t) => {
  const temp = await mkdtemp(join(tmpdir(), 'kiana-conversation-links-'));
  t.after(() => rm(temp, { recursive: true, force: true }));
  const root = join(temp, '项目 with spaces');
  const other = join(temp, 'other project');
  const outside = join(temp, 'outside.rs');
  const paths = ['src/main.rs', '源码/main.rs', 'my project/main.rs', 'src/a#b.rs', 'src/a-b.rs'];
  for (const folder of [root, other]) await mkdir(folder, { recursive: true });
  for (const [index, path] of paths.entries()) {
    const file = join(root, path);
    await mkdir(join(file, '..'), { recursive: true });
    const content = Array.from({ length: 12 }, (_, line) => `marker${index + 1}-${line + 1}`).join('\n');
    await writeFile(file, content);
  }
  await writeFile(
    join(root, 'console.log'),
    Array.from({ length: 12 }, (_, line) => `marker6-${line + 1}`).join('\n'),
  );
  await writeFile(
    join(root, 'main.rs'),
    Array.from({ length: 12 }, (_, line) => `marker7-${line + 1}`).join('\n'),
  );
  await writeFile(join(root, 'README.md'), 'marker8-1');
  await writeFile(
    join(root, 'file.bar'),
    Array.from({ length: 12 }, (_, line) => `marker9-${line + 1}`).join('\n'),
  );
  await writeFile(join(other, 'same.rs'), 'other workspace marker');
  await writeFile(outside, 'outside workspace marker');

  const buttons = [];
  const node = () => ({
    children: [],
    classList: { add() {} },
    append(...items) {
      this.children.push(...items);
    },
    setAttribute() {},
  });
  const context = {
    document: { createElement: node, createElementNS: node },
  };
  const renderer = await readFile(new URL('../extension/media/conversation.js', import.meta.url), 'utf8');
  runInNewContext(renderer, context);
  const rootNode = node();
  const actions = [];
  const citations = [
    ...paths.map((path) => `${path}:12`),
    './console.log:12',
    'main.rs:12',
    './README.md',
    'README.md',
    './file.bar',
    'file.bar:12',
  ];
  const reply = citations.map((path) => `\`${path}\``).join(' ');
  context.conversationMarkdown(
    rootNode,
    reply,
    (path) => actions.push(path),
    () => {},
  );
  const collect = (current) => {
    if (current?.type === 'button') buttons.push(current);
    for (const child of current?.children ?? []) collect(child);
  };
  collect(rootNode);
  assert.equal(buttons.length, citations.length);
  for (const button of buttons) button.onclick();
  assert.deepEqual(actions, citations);

  const shown = [];
  const notices = [];
  const vscode = {
    Uri: { file: (fsPath) => ({ fsPath, scheme: 'file' }) },
    Range: class Range {
      constructor(startLine, startColumn, endLine, endColumn) {
        Object.assign(this, { startLine, startColumn, endLine, endColumn });
      }
    },
    workspace: {
      isTrusted: true,
      async openTextDocument(uri) {
        const text = await readFile(uri.fsPath, 'utf8');
        return { uri, lineCount: text.split('\n').length, lineAt: (line) => text.split('\n')[line] };
      },
    },
    window: {
      async showTextDocument(document, options) {
        shown.push({ document, options });
      },
      async showInformationMessage(text) {
        notices.push(text);
      },
    },
  };
  globalThis.__kianaVscode = vscode;
  t.after(() => delete globalThis.__kianaVscode);
  const source = await readFile(
    new URL('../extension/src/conversation_actions.ts', import.meta.url),
    'utf8',
  );
  const executable = source.replace(
    "import * as vscode from 'vscode';",
    'const vscode = globalThis.__kianaVscode;',
  );
  assert.notEqual(executable, source, 'test bridge must replace the VS Code import');
  const compiled = ts.transpileModule(executable, {
    compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  const moduleUrl = `data:text/javascript;base64,${Buffer.from(compiled).toString('base64')}`;
  const { conversationAction } = await import(moduleUrl);
  const messages = [{ id: 'answer', role: 'assistant', text: reply }];
  for (const value of actions) {
    await conversationAction({ kind: 'open', value, id: 'answer' }, root, {}, messages, async () => {});
  }
  assert.deepEqual(
    shown.map(({ document, options }) => [
      document.lineAt(options.selection.startLine),
      options.selection.startLine,
    ]),
    [
      ...Array.from({ length: 7 }, (_, index) => [`marker${index + 1}-12`, 11]),
      ['marker8-1', 0],
      ['marker8-1', 0],
      ['marker9-1', 0],
      ['marker9-12', 11],
    ],
  );

  const priorShown = shown.length;
  const invalidReply = [
    '`console.log("x")`',
    '`console.log`',
    '`user.name`',
    '`object.field`',
    '`foo.bar`',
    '`file.bar`',
    '`https://example.com/a.rs:12`',
    '`../outside.rs:1`',
    '`C:/src/main.rs:12`',
    '`C:relative/foo.rs:12`',
    '`C:\\src\\main.rs:12`',
    '`missing.rs:12`',
    '`src/main.rs:0`',
    '`src/main.rs:13`',
  ].join(' ');
  const invalidRoot = node();
  const invalidActions = [];
  context.conversationMarkdown(
    invalidRoot,
    invalidReply,
    (path) => invalidActions.push(path),
    () => {},
  );
  const invalidButtons = [];
  const collectInvalid = (current) => {
    if (current?.type === 'button') invalidButtons.push(current);
    for (const child of current?.children ?? []) collectInvalid(child);
  };
  collectInvalid(invalidRoot);
  assert.equal(
    invalidButtons.length,
    2,
    'only filesystem shaped missing or out of range references get buttons',
  );
  for (const button of invalidButtons) button.onclick();
  assert.deepEqual(invalidActions, ['missing.rs:12', 'src/main.rs:13']);
  const invalidMessages = [{ id: 'answer', role: 'assistant', text: invalidReply }];
  for (const value of [
    ...invalidActions,
    'console.log("x")',
    'console.log',
    'user.name',
    'object.field',
    'foo.bar',
    'file.bar',
    'src/main.rs:0',
    '../outside.rs:1',
    'C:/src/main.rs:12',
    'C:relative/foo.rs:12',
    'C:\\src\\main.rs:12',
    'https://example.com/a.rs:12',
  ]) {
    await conversationAction(
      { kind: 'open', value, id: 'answer' },
      root,
      {},
      invalidMessages,
      async () => {},
    );
  }
  assert.equal(shown.length, priorShown, 'missing files and out of range or invalid lines do not open');
  assert.equal(notices.length, invalidActions.length + 12);
  assert.match(notices[0], /无法打开文件引用/u);
  assert.match(notices[1], /行号超出文件范围/u);

  const link = join(root, 'outside-link.rs');
  try {
    await symlink(outside, link);
  } catch (error) {
    if (!['EPERM', 'EACCES', 'ENOTSUP'].includes(error.code)) throw error;
  }
  if (
    await readFile(link, 'utf8').then(
      () => true,
      () => false,
    )
  ) {
    const linkedMessages = [{ id: 'answer', role: 'assistant', text: '`outside-link.rs:1`' }];
    await conversationAction(
      { kind: 'open', value: 'outside-link.rs:1', id: 'answer' },
      root,
      {},
      linkedMessages,
      async () => {},
    );
    assert.equal(shown.length, priorShown, 'a symlink resolving outside the project cannot open');
  }

  const sameMessages = [{ id: 'answer', role: 'assistant', text: '`same.rs:1`' }];
  await writeFile(join(root, 'same.rs'), 'root workspace marker');
  await conversationAction(
    { kind: 'open', value: 'same.rs:1', id: 'answer' },
    root,
    {},
    sameMessages,
    async () => {},
  );
  await conversationAction(
    { kind: 'open', value: 'same.rs:1', id: 'answer' },
    other,
    {},
    sameMessages,
    async () => {},
  );
  assert.deepEqual(
    shown.slice(-2).map(({ document }) => document.lineAt(0)),
    ['root workspace marker', 'other workspace marker'],
  );
  vscode.workspace.isTrusted = false;
  const countBeforeUntrusted = shown.length;
  await conversationAction(
    { kind: 'open', value: 'same.rs:1', id: 'answer' },
    root,
    {},
    sameMessages,
    async () => {},
  );
  assert.equal(shown.length, countBeforeUntrusted, 'untrusted workspace does not open local files');
});
