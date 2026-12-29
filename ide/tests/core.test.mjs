import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import { Review, projectPath } from '../extension/out/review.js';
import { asMessage, displayArgs, reviewable } from '../extension/out/host.js';
import { productDefaults, patchSource } from '../scripts/fork.mjs';
import { diskImage, windowsTools } from '../scripts/platforms.mjs';

test('Windows packaging bypasses Git Bash tar for native drive paths', () => {
  assert.deepEqual(windowsTools('D:\\Win Dir'), {
    tar: 'D:\\Win Dir\\System32\\tar.exe',
    curl: 'D:\\Win Dir\\System32\\curl.exe',
  });
  assert.throws(() => windowsTools('D:relative'), /SystemRoot/);
  assert.throws(() => windowsTools(''), /SystemRoot/);
});

test('The macOS disk image waits out a busy scratch volume, and only that', () => {
  const attempt = (...results) => {
    const waits = [];
    const run = () =>
      diskImage('stage', 'out.dmg', {
        create: () => results.shift(),
        wait: (ms) => waits.push(ms),
        tries: 3,
      });
    return { run, waits, left: results };
  };
  const busy = { status: 1, output: 'hdiutil: create failed - Resource busy\n' };
  const done = { status: 0, output: 'created: out.dmg\n' };

  const recovers = attempt(busy, busy, done);
  recovers.run();
  assert.equal(recovers.waits.length, 2);

  const stuck = attempt(busy, busy, busy, done);
  assert.throws(stuck.run, /Resource busy/);
  assert.equal(stuck.left.length, 1);

  const full = attempt({ status: 1, output: 'hdiutil: create failed - No space left on device\n' }, done);
  assert.throws(full.run, /No space left/);
  assert.equal(full.waits.length, 0);
});

const entry = (message) => ({ entry_id: 'fixture', message });
const call = (id, path) => ({ type: 'toolCall', name: 'write', id, arguments: { path } });
const result = (id, isError = false) =>
  entry({ role: 'toolResult', toolName: 'write', toolCallId: id, isError });
const change = {
  hunk_id: 'h1',
  patch: '@@ -1 +1 @@\n-old\n+next\n',
  new_start: 1,
  old_start: 1,
  old_lines: 1,
  new_lines: 1,
};
const path = 'src/example.ts';
const mark = 'sha256:known';
const commandPath = 'nested/copied.txt';
function service() {
  const state = { posted: [], reject: false, sequence: 0 };
  return {
    state,
    root: '/app',
    writes: async () => ({ seq: 20, edits: new Map([[path, mark]]) }),
    project: async (url, body) => {
      state.posted.push({ url, body });
      if (url === 'review/start') return { turn: 'turn-' + ++state.sequence };
      if (url === 'review/finish')
        return {
          files: [
            { path, etag: mark, status: 'modified', kind: 'text', restorable: true, preexisting: true },
            {
              path: commandPath,
              etag: mark,
              status: 'added',
              kind: 'binary',
              restorable: true,
              preexisting: false,
            },
          ],
          preexisting: { [path]: 'modified' },
          incomplete: false,
          git: false,
        };
      if (url === 'review/file') return { before: 'old\n', after: 'next\n', hunks: [change] };
      if (url === 'review/restore' && !state.reject) return { undo: 'proof' };
      throw Error('stale');
    },
  };
}

test('file review paths stay in the active project', () => {
  assert.equal(projectPath('/app', '/app/src/ok'), 'src/ok');
  for (const unsafe of ['/other', '/app2', '../x', '.', 'a\nb'])
    assert.equal(projectPath('/app', unsafe), undefined);
});

test('baseline includes command writes without claiming their provenance', async () => {
  const host = service();
  const review = new Review(host, () => false);
  const baseline = await review.baseline('fg');
  assert.equal((await review.collect(baseline)).skipped, 0);
  assert.equal(review.changes.get(path).source, 'agent');
  assert.equal(review.changes.get(path).preexisting, true);
  assert.equal(review.changes.get(commandPath).source, 'unknown');
  assert.deepEqual(review.preexisting, { [path]: 'modified' });
  assert(!host.state.posted.some((row) => row.url === 'review/file'));
});

test('accept is an acknowledgement and does not stage by default', async () => {
  const host = service();
  const review = new Review(host, () => false);
  await review.collect(await review.baseline('fg'));
  await review.act(path, 'file', 'accept');
  assert.equal(review.changes.get(path).disposition, 'accept');
  assert(!host.state.posted.some((row) => row.url === 'review/restore'));
});

test('opening another turn, unsaved edits and the host CAS protect active changes', async () => {
  const host = service();
  let dirty = false;
  const review = new Review(host, () => dirty);
  const first = await review.baseline('fg');
  first.exclusions.add(commandPath);
  await review.collect(first);
  const second = await review.baseline('fg');
  await review.collect(second);
  review.select(first.turn);
  assert.equal(review.changes.get(path).turn, first.turn);
  await assert.rejects(review.act(commandPath, 'file', 'revert'), /stale/);
  dirty = true;
  await assert.rejects(review.act(path, 'file', 'revert'), /stale/);
  assert(!host.state.posted.some((row) => row.url === 'review/restore'));
  dirty = false;
  host.state.reject = true;
  await assert.rejects(review.act(path, 'file', 'revert'), /stale/);
  assert.equal(review.changes.get(path).disposition, undefined);
  host.state.reject = false;
  await review.act(path, 'file', 'revert');
  await review.undo();
  assert.equal(review.changes.get(path).disposition, undefined);
  assert.equal(review.changes.get(path).turn, first.turn);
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
    [
      {
        id: 'fixture',
        role: 'assistant',
        text: '<img>',
        usage: {
          input: undefined,
          output: undefined,
          cost: undefined,
          elapsed: undefined,
          context: undefined,
        },
        timestamp: undefined,
      },
      { id: 'fixture:tool:1', role: 'tool', purpose: 'write', text: 'x' },
    ],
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

test('multiline edit approvals show quoted lines and retain the exact raw request', () => {
  const raw = JSON.stringify({ path: 'src/a', edits: [{ oldText: 'old\nline', newText: 'new\nline' }] });
  const item = {
    affected_resources: ['{"edit_preview_json":true}'],
    args: { arguments_json: raw },
    payload: { truncated: false },
  };
  const detail = displayArgs(item);
  assert.match(detail, /- "old"\n- "line"\n\+ "new"\n\+ "line"/);
  assert.ok(detail.endsWith(raw));
  const write = JSON.stringify({ path: 'x', content: 'one\ntwo\t' });
  assert.match(displayArgs({ ...item, args: { arguments_json: write } }), /\+ "one"\n\+ "two\\t"/);
  const hidden = JSON.stringify({ path: 'x', content: 'a\u202eb\u200bc' });
  assert.ok(displayArgs({ ...item, args: { arguments_json: hidden } }).includes('a\\u202eb\\u200bc'));
  assert.equal(displayArgs({ ...item, args: { arguments_json: '{bad' } }), '{bad');
  assert.equal(displayArgs({ ...item, payload: { truncated: true } }), '参数已隐藏或过长，无法放行。');
  assert.equal(displayArgs({ ...item, affected_resources: [] }), JSON.stringify(item.args, null, 2));
});

test('Space high-risk command approvals show notice, full command and cwd without standing grants', () => {
  const command = 'python3 -c "' + 'x'.repeat(400) + '"';
  const item = {
    approval_id: 'a-1',
    decision_seq: 3,
    status: 'Pending',
    risk: 'high',
    actions: ['allow_once', 'deny'],
    affected_resources: [JSON.stringify({ cwd: '/proj/space' })],
    args: { command },
    reason: 'space-unverified-command: 无法确认会影响哪些文件',
    decision_scope: { resource_scope: [] },
    payload: { truncated: false },
  };
  const detail = displayArgs(item);
  assert.match(detail, /无法确认会影响哪些文件/);
  assert.ok(detail.includes(command));
  assert.ok(detail.includes('/proj/space'));
  assert.equal(reviewable(item), true);
  assert.equal(reviewable({ ...item, actions: ['deny'] }), false);
  assert.equal(reviewable({ ...item, payload: { truncated: true } }), false);
});

test('refused tool steps are titled as denied and stay open in the conversation', () => {
  const code = readFileSync(new URL('../extension/media/conversation.js', import.meta.url), 'utf8');
  const context = { document: {}, navigator: {} };
  vm.runInNewContext(code + '\nthis.toolSummaryTitle = toolSummaryTitle;', context);
  assert.equal(
    context.toolSummaryTitle({
      failed: true,
      purpose: 'bash',
      text: 'Permission denied: permissions.denyInsteadOfPrompting converts prompts into denials',
    }),
    '已拒绝（策略或权限未放行） · bash',
  );
  assert.equal(
    context.toolSummaryTitle({ failed: true, purpose: 'bash', text: 'exit code 1' }),
    '执行失败 · bash',
  );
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
