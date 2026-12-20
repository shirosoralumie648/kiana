import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { Review, digest, reverse, projectPath, successfulWrites } from '../extension/out/review.js';
import { asMessage, reviewable } from '../extension/out/host.js';
import { productDefaults, patchSource } from '../scripts/fork.mjs';
import { windowsTools } from '../scripts/platforms.mjs';

test('Windows packaging bypasses Git Bash tar for native drive paths', () => {
  assert.deepEqual(windowsTools('D:\\Win Dir'), {
    tar: 'D:\\Win Dir\\System32\\tar.exe',
    curl: 'D:\\Win Dir\\System32\\curl.exe',
  });
  assert.throws(() => windowsTools('D:relative'), /SystemRoot/);
  assert.throws(() => windowsTools(''), /SystemRoot/);
});

const entry = (message) => ({ message });
const call = (id, path) => ({ type: 'toolCall', name: 'write', id, arguments: { path } });
const result = (id, isError = false) =>
  entry({ role: 'toolResult', toolName: 'write', toolCallId: id, isError });
const history = [
  entry({ role: 'assistant', content: [call('old', 'personal.md')] }),
  result('old'),
  entry({ role: 'user', content: 'test' }),
  entry({
    role: 'assistant',
    content: [
      call('ok', 'src/example.ts'),
      call('failed', 'error.txt'),
      call('outside', '../other'),
      call('notrun', 'only-proposed'),
    ],
  }),
  result('failed', true),
  result('ok'),
  result('outside'),
];
const change = {
  hunk_id: 'h1',
  patch: '@@ -1 +1 @@\n-old\n+next\n',
  new_start: 1,
  old_start: 1,
  old_lines: 1,
  new_lines: 1,
};
const path = 'src/example.ts';
const clean = { exclusions: new Set(), seq: 10 };
const mark = digest('next\n');

function service() {
  const state = { etag: mark, posted: [], hunks: [change] };
  return {
    state,
    root: '/app',
    writes: async () => ({ seq: 20, edits: new Map([[path, mark]]) }),
    project: async (url, body) => {
      if (body) state.posted.push({ url, body });
      if (url.startsWith('git/diff'))
        return { groups: [{ files: [{ path, status: 'modified', hunks: state.hunks }] }] };
      if (url.startsWith('file?'))
        return { encoding: 'utf-8', truncated: false, etag: state.etag, content: 'next\n' };
      throw Error('Unexpected mutation');
    },
  };
}

test('recover index text, including CRLF, new files and a missing final newline', () => {
  assert.equal(reverse('next\n', [change]), 'old\n');
  assert.equal(
    reverse('next', [
      { ...change, patch: '@@\n-old\n\\ No newline at end of file\n+next\n\\ No newline at end of file\n' },
    ]),
    'old',
  );
  assert.equal(reverse('new\r\n', [{ ...change, patch: '@@\n-hello\r\n+new\r\n' }]), 'hello\r\n');
  assert.equal(reverse('new\n', [{ ...change, old_lines: 0, patch: '@@\n+new\n' }]), '');
  assert.equal(reverse('', [{ ...change, new_lines: 0, new_start: 0, patch: '@@\n-gone\n' }]), 'gone\n');
  assert.throws(() => reverse('local\n', [change]));
});

test('only successful writes since the latest user message can be attributed', () => {
  assert.deepEqual([...successfulWrites('/app', history)], [path]);
  assert.equal(projectPath('/app', '/app/src/ok'), 'src/ok');
  for (const unsafe of ['/other', '/app2', '../x', '.', 'a\nb'])
    assert.equal(projectPath('/app', unsafe), undefined);
});

test('no one-click review for an existing edit, a dirty buffer or a changed digest', async () => {
  const host = service();
  let dirty = false;
  const review = new Review(host, () => dirty);
  assert.equal((await review.collect({ exclusions: new Set([path]), seq: 10 }, history)).skipped, 1);
  dirty = true;
  assert.equal((await review.collect(clean, history)).skipped, 1);
  dirty = false;
  host.state.etag = digest('different');
  assert.equal((await review.collect(clean, history)).skipped, 1);
  assert.equal(review.changes.size, 0);
  assert.deepEqual(host.state.posted, []);
});

test('an edit between the diff and the click invalidates the action', async () => {
  for (const kind of ['disk', 'index', 'buffer']) {
    let dirty = false;
    const host = service(),
      review = new Review(host, () => dirty);
    assert.equal((await review.collect(clean, history)).open, path);
    if (kind === 'disk') host.state.etag = 'different';
    if (kind === 'index') host.state.hunks = [];
    if (kind === 'buffer') dirty = true;
    await assert.rejects(review.act(path, 'h1', 'revert'));
    await assert.rejects(review.act(path, 'unknown', 'accept'));
    assert.deepEqual(host.state.posted, []);
  }
});

test('no tool inputs, private reasoning, system instructions or hidden approvals in chat', () => {
  assert.deepEqual(asMessage(entry({ role: 'system', content: 'internal' })), []);
  assert.deepEqual(
    asMessage(
      entry({
        role: 'assistant',
        content: [{ type: 'thinking', text: 'internal' }, call('1', 'x'), { type: 'text', text: '<img>' }],
      }),
    ),
    [{ role: 'assistant', text: '<img>' }],
  );
  const card = {
    status: 'Pending',
    args: {},
    decision_scope: {},
    payload: { truncated: false },
    actions: ['allow_once', 'deny'],
  };
  assert(reviewable(card));
  for (const patch of [
    { status: 'Denied' },
    { args: null },
    { actions: ['deny'] },
    { decision_scope: null },
    { payload: { truncated: true } },
  ])
    assert.equal(reviewable({ ...card, ...patch }), false);
});

test('product keeps a private identity, Open VSX and disabled telemetry even after an upstream change', () => {
  const product = productDefaults({
    enableTelemetry: true,
    updateUrl: 'wrong',
    aiConfig: {},
    extensionsGallery: {},
  });
  assert.equal(product.nameLong, 'Kiana IDE');
  assert.equal(product.applicationName, 'kiana-ide');
  assert.equal(product.dataFolderName, '.kiana-ide');
  assert.equal(product.enableTelemetry, false);
  assert.equal(product.enableCrashReporter, false);
  assert.equal(product.updateUrl, undefined);
  assert.equal(product.aiConfig, undefined);
  assert.equal(product.extensionsGallery.serviceUrl, 'https://open-vsx.org/vscode/gallery');
  const manifest = JSON.parse(readFileSync(new URL('../extension/package.json', import.meta.url), 'utf8'));
  assert.equal(manifest.contributes.configurationDefaults['telemetry.telemetryLevel'], 'off');
  assert.equal(manifest.capabilities.untrustedWorkspaces.supported, 'limited');
  assert.throws(() => patchSource('different'));
});
