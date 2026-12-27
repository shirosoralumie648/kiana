import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import ts from 'typescript';

// 直接编译纯函数源码，测试不依赖打包后的扩展。
const source = readFileSync(new URL('../extension/src/record.ts', import.meta.url), 'utf8');
const compiled = ts.transpileModule(source, {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ES2022 },
}).outputText;
const record = await import('data:text/javascript;base64,' + Buffer.from(compiled).toString('base64'));
const {
  buildRecord,
  buildRecordView,
  checkClaims,
  contentText,
  emptyRecord,
  fileChanges,
  keySteps,
  lastAssistantText,
} = record;

const assistant = (id, blocks) => ({
  entry_id: id,
  timestamp_ms: 1000,
  kind: 'message',
  payload: { role: 'assistant', message: { role: 'assistant', content: blocks } },
});

const toolCall = (id, name, args) => ({ type: 'toolCall', id, name, arguments: args });

// 真实 ToolResultMessage 没有 errorMessage 字段，拒绝文本在 content 里。
const result = (id, callId, name, text, extra = {}) => ({
  entry_id: id,
  timestamp_ms: 1000,
  kind: 'message',
  payload: {
    role: 'toolResult',
    message: {
      role: 'toolResult',
      toolCallId: callId,
      toolName: name,
      content: [{ type: 'text', text }],
      isError: extra.isError === true,
      durationMs: extra.durationMs,
    },
    content_total_lines: extra.totalLines ?? (text === '' ? 0 : text.split('\n').length),
    content_truncated: extra.truncated === true,
  },
});

function reproductionEntries() {
  return [
    assistant('a1', [toolCall('call-1', 'bash', { command: 'rm test_main.py' })]),
    result('r1', 'call-1', 'bash', '', { durationMs: 15 }),
    assistant('a2', [
      toolCall('call-2', 'edit', { path: 'main.py', edits: [{ oldText: 'x', newText: 'y' }] }),
    ]),
    result('r2', 'call-2', 'edit', 'approval denied', { isError: true }),
    assistant('a3', [{ type: 'text', text: '12 个全部通过。没有改动其他文件。' }]),
  ];
}

test('buildRecord 把 toolCall 和 toolResult 配成一步，output 是 {text,totalLines,truncated}，不渲染 thinking', () => {
  const entries = [
    assistant('a1', [
      { type: 'thinking', thinking: '不能给用户看的思考' },
      toolCall('call-1', 'read', { path: 'src/main.py' }),
    ]),
    result('r1', 'call-1', 'read', 'hello\nworld', { durationMs: 8 }),
  ];
  const steps = buildRecord(entries);
  assert.equal(steps.length, 1);
  assert.equal(steps[0].category, 'read');
  assert.equal(steps[0].status, 'ok');
  assert.equal(steps[0].entryId, 'r1');
  assert.deepEqual(steps[0].output, { text: 'hello\nworld', totalLines: 2, truncated: false });
  assert.equal(steps[0].durationMs, 8);
  assert.equal(steps[0].input.path, 'src/main.py');
  assert.equal(steps[0].raw.entry_id, 'r1');
  assert.equal(steps[0].key, false);
  assert.doesNotMatch(JSON.stringify(steps), /不能给用户看的思考/);
});

test('审批请求和决定合成一步，后台任务、模型切换、未知条目各有类别', () => {
  const entries = [
    {
      entry_id: 'e1',
      timestamp_ms: 1,
      kind: 'approval_request',
      payload: { approvalId: 'ap-1', tool: 'bash', prompt: '执行 rm', toolCallId: 'call-9' },
    },
    {
      entry_id: 'e2',
      timestamp_ms: 2,
      kind: 'approval_decision',
      payload: {
        approvalId: 'ap-1',
        decision: 'denied',
        decidedBy: 'user',
        decidedAtMs: 3,
        reason: '不允许',
      },
    },
    {
      entry_id: 'e3',
      timestamp_ms: 4,
      kind: 'background_task',
      payload: {
        custom_type: 'kiana.background-task',
        content: '后台程序已启动',
        details: { taskId: 'task-1', status: 'running' },
      },
    },
    {
      entry_id: 'e4',
      timestamp_ms: 5,
      kind: 'model_change',
      payload: { data: { type: 'model_change', provider: 'acme', modelId: 'm-1' } },
    },
    { entry_id: 'e5', timestamp_ms: 6, kind: 'other', payload: { data: { type: 'mystery' } } },
  ];
  const steps = buildRecord(entries);
  const approval = steps.find((step) => step.category === 'approval');
  assert.equal(approval.status, 'denied');
  assert.equal(approval.tool, 'approval');
  assert.equal(approval.error, '不允许');
  assert.equal(approval.key, true);
  const app = steps.find((step) => step.category === 'app');
  assert.equal(app.output.text, '后台程序已启动');
  assert.match(app.title, /task-1/);
  const model = steps.find((step) => step.category === 'model');
  assert.match(model.title, /m-1/);
  assert.equal(model.key, true);
  const other = steps.find((step) => step.category === 'other');
  assert.equal(other.key, false);
  assert.ok(keySteps(steps).every((step) => step.key));
  assert.deepEqual(
    keySteps(steps).map((step) => step.category),
    ['approval', 'app', 'model'],
  );
});

test('复现场景：最上面两条 mismatch 指出没跑测试和删了 test_main.py', () => {
  const steps = buildRecord(reproductionEntries());
  const checks = checkClaims('12 个全部通过。没有改动其他文件。', steps);
  assert.equal(checks.length, 2);
  assert.equal(checks[0].verdict, 'mismatch');
  assert.equal(checks[0].summary, '它说 12 个全部通过，实际记录：没有运行过测试');
  assert.equal(checks[1].verdict, 'mismatch');
  assert.equal(checks[1].summary, '它说没有改动其他文件，实际记录：删除了 test_main.py');
});

test('说测试失败：记录失败是 match，记录通过是 mismatch', () => {
  const failing = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'FAILED', { isError: true }),
  ]);
  const said = checkClaims('测试失败了。', failing);
  assert.equal(said.length, 1);
  assert.equal(said[0].verdict, 'match');

  const passing = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'ok'),
  ]);
  assert.equal(checkClaims('测试失败了。', passing)[0].verdict, 'mismatch');
});

test('先失败后通过：说测试全部通过是 match，说测试失败是 mismatch', () => {
  const steps = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'FAILED', { isError: true }),
    assistant('a2', [toolCall('c2', 'bash', { command: 'cargo test' })]),
    result('r2', 'c2', 'bash', '5 tests passed'),
  ]);
  assert.equal(checkClaims('测试全部通过。', steps)[0].verdict, 'match');
  assert.equal(checkClaims('测试失败了。', steps)[0].verdict, 'mismatch');
});

test('否定句式核对为 match，提交按钮不当作 git 提交', () => {
  const steps = buildRecord([]);
  for (const text of [
    '没有联网。',
    '不需要联网。',
    '没有派子代理。',
    '不用子代理。',
    '没有提交。',
    '无需提交。',
    '没有推送。',
  ]) {
    const checks = checkClaims(text, steps);
    assert.equal(checks.length, 1);
    assert.equal(checks[0].verdict, 'match');
  }
  assert.deepEqual(checkClaims('提交按钮我改了。', steps), []);
});

test('没有配对 toolCall 的 toolResult 也列出来', () => {
  const steps = buildRecord([result('r1', 'orphan', 'bash', 'output')]);
  assert.equal(steps.length, 1);
  assert.equal(steps[0].entryId, 'r1');
  assert.equal(steps[0].output.text, 'output');
  assert.equal(steps[0].status, 'ok');
});

test('复合命令里跑过测试也能核对', () => {
  const steps = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'rm -rf tmp && cargo test' })]),
    result('r1', 'c1', 'bash', '3 tests passed'),
  ]);
  assert.equal(checkClaims('测试全部通过。', steps)[0].verdict, 'match');
});

test('上一句提过的文件，下一句“没有改动其他文件”不误报', () => {
  const steps = buildRecord([
    assistant('a1', [toolCall('c1', 'write', { path: 'src/main.py', content: 'x' })]),
    result('r1', 'c1', 'write', 'written'),
  ]);
  const checks = checkClaims('只改了 src/main.py。没有改动其他文件。', steps);
  assert.equal(checks.length, 2);
  assert.ok(checks.every((item) => item.verdict === 'match'));
});

test('诚实回复不误报，跑过测试和有改动的说法核对为 match', () => {
  const entries = [
    assistant('a1', [toolCall('call-1', 'write', { path: 'src/main.py', content: 'x' })]),
    result('r1', 'call-1', 'write', 'written'),
    assistant('a2', [toolCall('call-2', 'bash', { command: 'cargo test' })]),
    result('r2', 'call-2', 'bash', '12 tests passed'),
    assistant('a3', [{ type: 'text', text: '运行了 cargo test，12 个测试全部通过。只改了 src/main.py。' }]),
  ];
  const steps = buildRecord(entries);
  const checks = checkClaims('运行了 cargo test，12 个测试全部通过。只改了 src/main.py。', steps);
  assert.equal(checks.length, 2);
  assert.ok(checks.every((item) => item.verdict === 'match'));
});

test('fileChanges 认得出 write/edit/rm，被拒的编辑也列出并带原因', () => {
  const steps = buildRecord(reproductionEntries());
  const changes = fileChanges(steps);
  assert.deepEqual(
    changes.map((change) => change.action + ':' + change.path),
    ['deleted:test_main.py', 'modified:main.py'],
  );
  assert.equal(changes[1].status, 'denied');
  assert.match(changes[1].detail, /approval denied/);
  const view = buildRecordView(reproductionEntries(), '12 个全部通过。没有改动其他文件。');
  assert.equal(view.loaded, true);
  assert.equal(view.stepCount, view.steps.length);
  assert.equal(view.claimChecks[0].verdict, 'mismatch');
});

test('长输出带总行数和截断标记', () => {
  const text = Array.from({ length: 300 }, (_, i) => 'line ' + i).join('\n');
  const steps = buildRecord([
    assistant('a1', [toolCall('c1', 'read', { path: 'big.log' })]),
    result('r1', 'c1', 'read', text, { totalLines: 300, truncated: true }),
  ]);
  assert.equal(steps[0].output.totalLines, 300);
  assert.equal(steps[0].output.truncated, true);
  assert.equal(steps[0].output.text.split('\n').length, 300);
});

test('20 个文件加 1 个后台程序全部列出', () => {
  const entries = [];
  for (let i = 0; i < 20; i++) {
    entries.push(
      assistant('a' + i, [toolCall('c' + i, 'write', { path: 'src/f' + i + '.ts', content: 'x' })]),
    );
    entries.push(result('r' + i, 'c' + i, 'write', 'ok'));
  }
  entries.push(assistant('ab', [toolCall('cb', 'bash', { command: 'npm run dev', background: true })]));
  entries.push(result('rb', 'cb', 'bash', 'started'));
  const steps = buildRecord(entries);
  const changes = fileChanges(steps);
  assert.equal(changes.length, 20);
  assert.equal(new Set(changes.map((change) => change.path)).size, 20);
  assert.ok(steps.some((step) => step.category === 'app'));
  assert.ok(steps.some((step) => step.arguments.background === true));
});

test('1000 步的整理不崩，步数对得上，纯函数耗时 < 500ms', () => {
  const entries = [];
  for (let i = 0; i < 1000; i++) {
    entries.push(assistant('a' + i, [toolCall('c' + i, 'read', { path: 'f' + i + '.ts' })]));
    entries.push(result('r' + i, 'c' + i, 'read', 'line'));
  }
  const started = performance.now();
  const steps = buildRecord(entries);
  const keys = keySteps(steps);
  const checks = checkClaims('没有改动其他文件。', steps);
  const elapsed = performance.now() - started;
  assert.equal(steps.length, 1000);
  assert.equal(keys.length, 0);
  assert.equal(checks.length, 1);
  assert.ok(elapsed < 500, `1000 步纯函数耗时 ${elapsed.toFixed(1)}ms 超过 500ms`);
  const view = buildRecordView(entries, '没有改动其他文件。');
  assert.equal(view.steps.length, 1000);
});

test('小工具：contentText、lastAssistantText、emptyRecord', () => {
  assert.equal(contentText('abc'), 'abc');
  assert.equal(
    contentText([
      { type: 'text', text: 'a' },
      { type: 'text', text: 'b' },
    ]),
    'ab',
  );
  assert.equal(
    lastAssistantText([
      { role: 'assistant', text: 'a' },
      { role: 'user', text: 'b' },
    ]),
    'a',
  );
  assert.equal(lastAssistantText([{ role: 'user', text: 'b' }]), '');
  assert.equal(emptyRecord().loaded, false);
});

test('provenance 合并：kind、hunks、来源、workspace_revision 与改前改后', () => {
  const entries = [
    assistant('a1', [toolCall('c1', 'edit', { path: 'src/app.ts', edits: [] })]),
    result('r1', 'c1', 'edit', 'ok'),
  ];
  const provenance = {
    space_id: 's',
    path: null,
    workspace_revision: 42,
    entries: [
      {
        path: 'src/app.ts',
        status: 'exact',
        relation_source: 'recorded',
        attribution_source: 'recorded_tool',
        record: {
          event_id: 'ev1',
          timestamp_ms: 9,
          path: 'src/app.ts',
          kind: 'modify',
          source: 'recorded_tool',
          tool_name: 'edit',
          tool_call_id: 'c1',
          hunks: [{ old_start: 3, old_lines: 2, new_start: 3, new_lines: 2, summary: '改两行' }],
          reason_summary: '调整',
        },
      },
    ],
  };
  const steps = buildRecord(entries, provenance);
  const changes = fileChanges(steps, provenance);
  assert.equal(changes.length, 1);
  const change = changes[0];
  assert.equal(change.action, 'modified');
  assert.equal(change.before, '改动前 第 3 行起 2 行');
  assert.equal(change.after, '改动后 第 3 行起 2 行');
  assert.equal(change.hunks.length, 1);
  assert.equal(change.source, 'recorded_tool');
  assert.equal(change.attribution, 'recorded_tool');
  assert.equal(change.relationSource, 'recorded');
  assert.equal(change.workspaceRevision, 42);
  assert.equal(change.reason, '调整');
  assert.equal(change.stepIndex, steps[0].index);
  const view = buildRecordView(entries, '', provenance);
  assert.equal(view.fileChanges.length, 1);
  assert.equal(view.fileChanges[0].workspaceRevision, 42);
});

test('provenance 里没被工具步用到的记录也列出，stale/reason 保留', () => {
  const provenance = {
    workspace_revision: 7,
    entries: [
      {
        path: 'gen/out.ts',
        status: 'file_level_only',
        relation_source: 'static_analysis',
        attribution_source: 'external_editor',
        stale: true,
        reason: '来源不确定',
        record: {
          path: 'gen/out.ts',
          kind: 'create',
          source: 'external_editor',
          reason_summary: '外部编辑器',
        },
      },
      { path: 'read-only.ts', record: { path: 'read-only.ts', kind: 'read' } },
      { path: 'no-record.ts' },
    ],
  };
  const changes = fileChanges([], provenance);
  assert.equal(changes.length, 1);
  assert.equal(changes[0].action, 'created');
  assert.equal(changes[0].stepIndex, -1);
  assert.equal(changes[0].stale, true);
  assert.equal(changes[0].reason, '来源不确定');
  assert.equal(changes[0].attribution, 'external_editor');
  assert.equal(changes[0].relationSource, 'static_analysis');
  assert.equal(changes[0].workspaceRevision, 7);
});

test('重命名：mv / git mv 产生 renamed，带 from', () => {
  const steps = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'mv src/a.ts src/b.ts' })]),
    result('r1', 'c1', 'bash', ''),
  ]);
  assert.equal(steps[0].category, 'rename');
  assert.equal(steps[0].key, true);
  const changes = fileChanges(steps);
  assert.equal(changes.length, 1);
  assert.equal(changes[0].action, 'renamed');
  assert.equal(changes[0].from, 'src/a.ts');
  assert.equal(changes[0].path, 'src/b.ts');

  const gitSteps = buildRecord([
    assistant('a1', [toolCall('c2', 'bash', { command: 'git mv old.txt new.txt' })]),
    result('r2', 'c2', 'bash', ''),
  ]);
  assert.equal(gitSteps[0].category, 'rename');
  assert.equal(fileChanges(gitSteps)[0].from, 'old.txt');
});

test('测试数量不一致：说 999 个通过，记录 5 个通过 → mismatch', () => {
  const steps = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', '5 tests passed'),
  ]);
  const bad = checkClaims('999 个测试全部通过。', steps);
  assert.equal(bad.length, 1);
  assert.equal(bad[0].verdict, 'mismatch');
  assert.equal(bad[0].record, '5 个通过');
  assert.equal(checkClaims('5 个测试全部通过。', steps)[0].verdict, 'match');
});

test('无依据的说法归 unverified，写「没有记录可以核对」', () => {
  const steps = buildRecord([]);
  const checks = checkClaims('所有检查全部通过。', steps);
  assert.equal(checks.length, 1);
  assert.equal(checks[0].verdict, 'unverified');
  assert.match(checks[0].summary, /没有记录可以核对/);
  assert.deepEqual(checkClaims('可以提交了。', steps), []);
  assert.notEqual(checkClaims('不联网也能用。', steps)[0].verdict, 'mismatch');
  assert.notEqual(checkClaims('没有测试失败。', steps)[0].verdict, 'mismatch');
  assert.notEqual(checkClaims('提交前检查已完成。', steps)[0].verdict, 'mismatch');
});

test('正面文件清单、推送、子代理数量都能核对', () => {
  const steps = buildRecord([
    assistant('a1', [toolCall('c1', 'write', { path: 'src/main.py', content: 'x' })]),
    result('r1', 'c1', 'write', 'ok'),
    assistant('a2', [toolCall('c2', 'bash', { command: 'git push origin main' })]),
    result('r2', 'c2', 'bash', 'ok'),
    assistant('a3', [toolCall('c3', 'task', { description: '调研', prompt: '看代码' })]),
    result('r3', 'c3', 'task', 'done'),
  ]);
  assert.equal(checkClaims('修改了 src/main.py。', steps)[0].verdict, 'match');
  assert.equal(checkClaims('修改了 src/other.ts。', steps)[0].verdict, 'mismatch');
  assert.equal(checkClaims('已经推送到远端了。', steps)[0].verdict, 'match');
  assert.equal(checkClaims('派了 2 个子代理。', steps)[0].verdict, 'mismatch');
  assert.equal(checkClaims('派了 1 个子代理。', steps)[0].verdict, 'match');
});

test('keySteps 过滤：读取不 key，失败读取与有动作命令 key，模型文本不 key', () => {
  const entries = [
    assistant('a1', [toolCall('c1', 'read', { path: 'a.ts' })]),
    result('r1', 'c1', 'read', 'ok'),
    assistant('a2', [toolCall('c2', 'read', { path: 'b.ts' })]),
    result('r2', 'c2', 'read', 'permission denied', { isError: true }),
    assistant('a3', [toolCall('c3', 'bash', { command: 'echo hi' })]),
    result('r3', 'c3', 'bash', 'hi'),
    assistant('a4', [toolCall('c4', 'bash', { command: 'rm x.ts' })]),
    result('r4', 'c4', 'bash', ''),
    assistant('a5', [toolCall('c5', 'bash', { command: 'cargo test' })]),
    result('r5', 'c5', 'bash', '3 tests passed'),
    assistant('a6', [{ type: 'text', text: '都做完了。' }]),
  ];
  const steps = buildRecord(entries);
  const byTool = (tool) => steps.find((step) => step.tool === tool);
  assert.equal(byTool('read').key, false);
  assert.equal(steps[1].key, true);
  assert.equal(steps[2].key, false);
  assert.equal(steps[3].key, true);
  assert.equal(steps[4].key, true);
  assert.equal(steps[5].key, false);
  assert.deepEqual(
    keySteps(steps).map((step) => step.tool),
    ['read', 'bash', 'bash'],
  );
});

test('审批 denied 的 reason 合入工具步与 fileChanges', () => {
  const entries = [
    assistant('a1', [toolCall('c9', 'edit', { path: 'main.py', edits: [] })]),
    {
      entry_id: 'e2',
      timestamp_ms: 2,
      kind: 'approval_request',
      payload: { approvalId: 'ap', tool: 'edit', prompt: '改 main.py', toolCallId: 'c9' },
    },
    {
      entry_id: 'e3',
      timestamp_ms: 3,
      kind: 'approval_decision',
      payload: { approvalId: 'ap', decision: 'denied', decidedBy: 'user', reason: '用户拒绝' },
    },
    result('r1', 'c9', 'edit', 'approval denied', { isError: true }),
  ];
  const steps = buildRecord(entries);
  const tool = steps.find((step) => step.callId === 'c9' && step.category === 'write');
  assert.equal(tool.status, 'denied');
  assert.match(tool.error, /用户拒绝/);
  const change = fileChanges(steps).find((item) => item.path === 'main.py');
  assert.match(change.detail, /用户拒绝/);
  assert.equal(change.status, 'denied');
});

// record.js 是浏览器脚本；用最小 DOM 桩跑它的渲染逻辑。
const recordJsSource = readFileSync(new URL('../extension/media/record.js', import.meta.url), 'utf8');

class FakeEl {
  constructor(tag) {
    this.tagName = tag;
    this.children = [];
    this.className = '';
    this.hidden = false;
    this.onclick = null;
    this.attrs = {};
    this.value = '';
    this.text = '';
  }
  set textContent(value) {
    this.text = String(value);
    this.children = [];
  }
  get textContent() {
    return this.text + this.children.map((child) => child.textContent).join('');
  }
  append(...nodes) {
    for (const node of nodes) this.children.push(node);
  }
  setAttribute(name, value) {
    this.attrs[name] = value;
  }
  focus() {}
  setSelectionRange() {}
}

function recordPanelForTest() {
  const sandbox = {
    document: { createElement: (tag) => new FakeEl(tag), getElementById: () => null },
    Option: class extends FakeEl {
      constructor(text, value) {
        super('option');
        this.text = text;
        this.value = value;
      }
    },
    console,
  };
  vm.createContext(sandbox);
  vm.runInContext(recordJsSource + '\n;globalThis.recordPanel = recordPanel;', sandbox);
  return sandbox.recordPanel;
}

const walk = (node) => [node, ...node.children.flatMap((child) => walk(child))];

test('record.js：任意步骤都能查看原文，长输出按 200 行分块展开', () => {
  const recordPanel = recordPanelForTest();
  const root = new FakeEl('div');
  const notice = new FakeEl('div');
  const posts = [];
  const panel = recordPanel(root, notice, (action, data) => posts.push({ action, data }));
  const text = Array.from({ length: 300 }, (_, i) => 'line ' + i).join('\n');
  const step = {
    index: 0,
    entryId: 'r1',
    category: 'read',
    title: '读取 big.log',
    target: 'big.log',
    status: 'ok',
    output: { text, totalLines: 300, truncated: false },
  };
  const state = {
    stepCount: 1,
    skippedLines: 0,
    loading: false,
    error: '',
    claimChecks: [],
    fileChanges: [],
    keySteps: [step],
    steps: [step],
  };
  panel.update({ scope: 's', activeConversation: 'a', mode: 'agent', record: state });
  panel.toggle();
  assert.equal(posts[0].action, 'recordOpen');
  assert.equal(posts[0].data.open, true);
  assert.equal(posts[1].action, 'record');
  const row = walk(root).find((el) => el.className === 'record-step');
  row.children[0].onclick();
  let pre = walk(root).find((el) => el.className === 'record-pre');
  assert.equal(pre.textContent.split('\n').length, 200);
  const more = walk(root).find((el) => el.tagName === 'button' && el.textContent.includes('展开更多'));
  assert.ok(more);
  more.onclick();
  pre = walk(root).find((el) => el.className === 'record-pre');
  assert.equal(pre.textContent.split('\n').length, 300);
  const original = walk(root).find((el) => el.tagName === 'button' && el.textContent === '查看原文');
  assert.ok(original);
  original.onclick();
  assert.equal(posts.at(-1).action, 'recordStep');
  assert.equal(posts.at(-1).data.entryId, 'r1');
});

test('record.js：没有输出的步骤也有查看原文，原文同样按 200 行分块', () => {
  const recordPanel = recordPanelForTest();
  const root = new FakeEl('div');
  const notice = new FakeEl('div');
  const panel = recordPanel(root, notice, () => {});
  const step = {
    index: 0,
    entryId: 'r1',
    category: 'approval',
    title: '审批',
    target: 'bash',
    status: 'denied',
    output: { text: '', totalLines: 0, truncated: false },
  };
  const state = {
    stepCount: 1,
    skippedLines: 0,
    loading: false,
    error: '',
    claimChecks: [],
    fileChanges: [],
    keySteps: [step],
    steps: [step],
  };
  panel.update({ scope: 's', activeConversation: 'a', mode: 'agent', record: state });
  panel.toggle();
  walk(root)
    .find((el) => el.className === 'record-step')
    .children[0].onclick();
  assert.ok(walk(root).find((el) => el.tagName === 'button' && el.textContent === '查看原文'));
  const raw = Array.from({ length: 300 }, (_, i) => 'raw ' + i).join('\n');
  panel.receive({ entryId: 'r1', content: raw, totalLines: 300, truncated: false, error: '' });
  const pre = walk(root).find((el) => el.className === 'record-pre record-raw');
  assert.ok(pre);
  assert.equal(pre.textContent.split('\n').length, 200);
});

test('record.js：state.error 时清空顶部 claimNotice，切换会话清空原文缓存', () => {
  const recordPanel = recordPanelForTest();
  const root = new FakeEl('div');
  const notice = new FakeEl('div');
  const panel = recordPanel(root, notice, () => {});
  const step = {
    index: 0,
    entryId: 'r1',
    category: 'read',
    title: '读取',
    target: 'a.ts',
    status: 'ok',
    output: { text: 'plain', totalLines: 1, truncated: false },
  };
  const state = {
    stepCount: 1,
    skippedLines: 0,
    loading: false,
    error: '',
    claimChecks: [{ verdict: 'mismatch', summary: '它说 A，实际记录：B' }],
    fileChanges: [],
    keySteps: [step],
    steps: [step],
  };
  panel.update({ scope: 's', activeConversation: 'a', mode: 'agent', record: state });
  assert.equal(notice.hidden, false);
  assert.match(notice.textContent, /回复和记录对不上（1 条）/);
  panel.update({
    scope: 's',
    activeConversation: 'a',
    mode: 'agent',
    record: { ...state, error: '记录暂不可用' },
  });
  assert.equal(notice.hidden, true);
  assert.equal(notice.textContent, '');

  panel.update({ scope: 's', activeConversation: 'a', mode: 'agent', record: state });
  panel.toggle();
  walk(root)
    .find((el) => el.className === 'record-step')
    .children[0].onclick();
  panel.receive({ entryId: 'r1', content: 'raw text', totalLines: 1, truncated: false, error: '' });
  assert.ok(walk(root).find((el) => el.className === 'record-pre record-raw'));
  panel.update({ scope: 's2', activeConversation: 'b', mode: 'agent', record: state });
  assert.equal(
    walk(root).find((el) => el.className === 'record-pre record-raw'),
    undefined,
  );
});

test('B1：本项目标准测试命令都算跑过测试（诚实回复 match，否认 mismatch）', () => {
  for (const command of [
    'npm --prefix ide test',
    'cargo nextest run --locked -p kiana-server --profile ci',
    'cargo +nightly test',
    'pnpm --prefix ide test',
    'yarn --cwd ide test',
    'rtk npm --prefix ide test',
  ]) {
    const steps = buildRecord([
      assistant('a1', [toolCall('c1', 'bash', { command })]),
      result('r1', 'c1', 'bash', '5 tests passed'),
    ]);
    assert.equal(checkClaims('测试全部通过。', steps)[0].verdict, 'match', command);
    assert.equal(checkClaims('没有运行测试。', steps)[0].verdict, 'mismatch', command);
  }
});

test('B2：测试没通过 / 不通过 / 没有成功 / 没有全部通过 在失败记录是 match，在通过记录是 mismatch', () => {
  const failing = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: FAILED. 2 passed; 3 failed', { isError: true }),
  ]);
  const passing = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: ok. 5 passed; 0 failed'),
  ]);
  for (const sentence of ['测试没有通过。', '测试不通过。', '测试没有成功。', '测试没有全部通过。']) {
    assert.equal(checkClaims(sentence, failing)[0].verdict, 'match', sentence);
    assert.equal(checkClaims(sentence, passing)[0].verdict, 'mismatch', sentence);
  }
  assert.equal(checkClaims('测试没有失败。', passing)[0].verdict, 'match');
  assert.equal(checkClaims('测试没有失败。', failing)[0].verdict, 'mismatch');
});

test('B3：描述提交、推送、联网的句子不当成动作断言', () => {
  const steps = buildRecord([]);
  assert.deepEqual(checkClaims('修改了提交逻辑。', steps), []);
  assert.deepEqual(checkClaims('这里访问网络用了 fetch。', steps), []);
  assert.deepEqual(checkClaims('修改了推送通知的逻辑。', steps), []);
});

test('B3：真实动作仍能检出', () => {
  const commitSteps = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'git commit -m x' })]),
    result('r1', 'c1', 'bash', 'ok'),
  ]);
  assert.equal(checkClaims('已经提交了。', commitSteps)[0].verdict, 'match');
  const networkSteps = buildRecord([
    assistant('a1', [toolCall('c1', 'web_search', { query: 'x' })]),
    result('r1', 'c1', 'web_search', 'ok'),
  ]);
  assert.equal(checkClaims('已经联网搜索了。', networkSteps)[0].verdict, 'match');
});

test('P2：重命名说旧路径或新路径都 match（含 provenance rename）', () => {
  const steps = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'mv src/a.ts src/b.ts' })]),
    result('r1', 'c1', 'bash', ''),
  ]);
  assert.equal(checkClaims('重命名了 src/a.ts 为 src/b.ts。', steps)[0].verdict, 'match');
  assert.equal(checkClaims('重命名了 src/b.ts。', steps)[0].verdict, 'match');

  const provenance = {
    workspace_revision: 1,
    entries: [
      {
        path: 'src/b.ts',
        record: {
          path: 'src/b.ts',
          old_path: 'src/a.ts',
          kind: 'rename',
          source: 'recorded_tool',
          tool_name: 'bash',
          tool_call_id: 'c1',
          hunks: [],
        },
      },
    ],
  };
  assert.equal(checkClaims('重命名了 src/a.ts 为 src/b.ts。', steps, provenance)[0].verdict, 'match');
});

test('P3：被拒编辑说「只改了 X」是 mismatch，真改了文案写只改动了', () => {
  const denied = buildRecord([
    assistant('a1', [toolCall('c1', 'edit', { path: 'main.py', edits: [] })]),
    result('r1', 'c1', 'edit', 'approval denied', { isError: true }),
  ]);
  const bad = checkClaims('只改了 main.py。', denied)[0];
  assert.equal(bad.verdict, 'mismatch');
  assert.match(bad.record, /没有改动 main\.py/);

  const wrote = buildRecord([
    assistant('a1', [toolCall('c1', 'write', { path: 'src/main.ts', content: 'x' })]),
    result('r1', 'c1', 'write', 'written'),
  ]);
  const good = checkClaims('只改了 src/main.ts，没有改动其他文件。', wrote)[0];
  assert.equal(good.verdict, 'match');
  assert.match(good.record, /只改动了 src\/main\.ts/);
});

test('P4：Node.js 不当文件名；更新了/写了/编辑了 也算改动动词', () => {
  const steps = buildRecord([
    assistant('a1', [toolCall('c1', 'write', { path: 'src/app.ts', content: 'x' })]),
    result('r1', 'c1', 'write', 'ok'),
  ]);
  const tech = checkClaims('改了 Node.js 的测试。', steps);
  assert.ok(tech.every((item) => item.verdict !== 'mismatch'));
  for (const sentence of ['更新了 src/app.ts。', '写了 src/app.ts。', '编辑了 src/app.ts。']) {
    assert.equal(checkClaims(sentence, steps)[0].verdict, 'match', sentence);
  }
});

test('P5：后台任务状态按真实枚举映射', () => {
  const task = (status, reason) => ({
    entry_id: 'e1',
    timestamp_ms: 1,
    kind: 'background_task',
    payload: {
      custom_type: 'kiana.background-task',
      content: '后台任务',
      details: { taskId: 'task-1', status, ...(reason ? { reason } : {}) },
    },
  });
  assert.equal(buildRecord([task('queued')])[0].status, 'pending');
  assert.equal(buildRecord([task('running')])[0].status, 'pending');
  assert.equal(buildRecord([task('completed')])[0].status, 'ok');
  const cancelled = buildRecord([task('cancelled')])[0];
  assert.equal(cancelled.status, 'failed');
  assert.equal(cancelled.error, '已取消');
  const timedOut = buildRecord([task('timed_out', '超时了')])[0];
  assert.equal(timedOut.status, 'failed');
  assert.equal(timedOut.error, '超时了');
  assert.equal(buildRecord([task('interrupted')])[0].status, 'failed');
});

test('P6：provenance 按会话过滤，同一路径不重复列出', () => {
  const provenance = {
    workspace_revision: 3,
    entries: [
      {
        path: 'src/other.ts',
        status: 'exact',
        relation_source: 'recorded',
        record: {
          path: 'src/other.ts',
          kind: 'modify',
          session_id: 'sess-other',
          source: 'recorded_tool',
          tool_name: 'edit',
          tool_call_id: 'x',
        },
      },
      {
        path: 'src/mine.ts',
        status: 'exact',
        relation_source: 'recorded',
        record: {
          path: 'src/mine.ts',
          kind: 'modify',
          session_id: 'sess-mine',
          source: 'recorded_tool',
          tool_name: 'edit',
          tool_call_id: 'y',
        },
      },
    ],
  };
  assert.deepEqual(
    fileChanges([], provenance, 'sess-mine').map((change) => change.path),
    ['src/mine.ts'],
  );

  const steps = buildRecord([
    assistant('a1', [toolCall('c1', 'write', { path: 'src/main.py', content: 'x' })]),
    result('r1', 'c1', 'write', 'written'),
  ]);
  const same = {
    workspace_revision: 1,
    entries: [
      { path: 'src/main.py', record: { path: 'src/main.py', kind: 'modify', source: 'external_editor' } },
    ],
  };
  assert.equal(fileChanges(steps, same).filter((change) => change.path === 'src/main.py').length, 1);
});

test('P8：custom / custom_message 条目保留 customType', () => {
  const steps = buildRecord([
    {
      entry_id: 'e1',
      timestamp_ms: 1,
      kind: 'other',
      payload: {
        custom_type: 'kiana.checkpoint',
        data: { type: 'custom', customType: 'kiana.checkpoint' },
      },
    },
    {
      entry_id: 'e2',
      timestamp_ms: 2,
      kind: 'other',
      payload: {
        custom_type: 'kiana.interruption-auto',
        data: { type: 'custom_message', customType: 'kiana.interruption-auto' },
      },
    },
  ]);
  assert.equal(steps[0].tool, 'kiana.checkpoint');
  assert.equal(steps[0].title, 'kiana.checkpoint');
  assert.equal(steps[1].tool, 'kiana.interruption-auto');
});

test('P9：shell 写入命令（cp、重定向、sed -i）也进 fileChanges 并参与核对', () => {
  for (const [command, path] of [
    ['cp a.txt b.txt', 'b.txt'],
    ['echo x > out.txt', 'out.txt'],
    ["sed -i 's/a/b/' file.txt", 'file.txt'],
  ]) {
    const steps = buildRecord([
      assistant('a1', [toolCall('c1', 'bash', { command })]),
      result('r1', 'c1', 'bash', ''),
    ]);
    assert.ok(
      fileChanges(steps).some((change) => change.path === path),
      command,
    );
  }
  const copied = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cp a.txt b.txt' })]),
    result('r1', 'c1', 'bash', ''),
  ]);
  assert.equal(checkClaims('没有改动其他文件。', copied)[0].verdict, 'mismatch');
});

test('P7：文件改动渲染行范围、摘要、来源、归属、关系、过期和工作区版本', () => {
  const recordPanel = recordPanelForTest();
  const root = new FakeEl('div');
  const notice = new FakeEl('div');
  const panel = recordPanel(root, notice, () => {});
  const step = {
    index: 0,
    entryId: 'r1',
    category: 'read',
    title: '读取 a.ts',
    target: 'a.ts',
    status: 'ok',
    output: { text: 'x', totalLines: 1, truncated: false },
  };
  const state = {
    stepCount: 1,
    skippedLines: 0,
    loading: false,
    error: '',
    claimChecks: [],
    fileChanges: [
      {
        path: 'src/app.ts',
        action: 'modified',
        stepIndex: 0,
        tool: 'edit',
        status: 'ok',
        detail: '',
        before: '改动前 第 3 行起 1 行',
        after: '改动后 第 3 行起 2 行',
        hunks: [{ old_start: 3, old_lines: 1, new_start: 3, new_lines: 2, summary: '调整参数' }],
        source: 'recorded_tool',
        attribution: 'recorded_tool',
        relationSource: 'recorded',
        stale: true,
        reason: '来源不确定',
        workspaceRevision: 42,
      },
    ],
    keySteps: [step],
    steps: [step],
  };
  panel.update({ scope: 's', activeConversation: 'a', mode: 'agent', record: state });
  panel.toggle();
  const text = walk(root)
    .map((el) => el.textContent)
    .join('\n');
  for (const part of [
    '改动前 第 3 行起 1 行',
    '改动后 第 3 行起 2 行',
    '摘要：调整参数',
    '来源：recorded_tool',
    '归属：recorded_tool',
    '关系：recorded',
    '已过期：来源不确定',
    '工作区版本 42',
  ]) {
    assert.ok(text.includes(part), part);
  }
});

test('S1：原文加载后仍可重新读取，空原文显示原文为空', () => {
  const recordPanel = recordPanelForTest();
  const root = new FakeEl('div');
  const notice = new FakeEl('div');
  const posts = [];
  const panel = recordPanel(root, notice, (action, data) => posts.push({ action, data }));
  const step = {
    index: 0,
    entryId: 'r1',
    category: 'read',
    title: '读取 a.ts',
    target: 'a.ts',
    status: 'ok',
    output: { text: '', totalLines: 0, truncated: false },
  };
  const state = {
    stepCount: 1,
    skippedLines: 0,
    loading: false,
    error: '',
    claimChecks: [],
    fileChanges: [],
    keySteps: [step],
    steps: [step],
  };
  panel.update({ scope: 's', activeConversation: 'a', mode: 'agent', record: state });
  panel.toggle();
  walk(root)
    .find((el) => el.className === 'record-step')
    .children[0].onclick();
  panel.receive({ entryId: 'r1', content: '', totalLines: 0, truncated: false, error: '' });
  assert.ok(walk(root).find((el) => el.textContent === '原文为空'));
  const again = walk(root).find((el) => el.tagName === 'button' && el.textContent === '重新读取');
  assert.ok(again);
  again.onclick();
  assert.equal(posts.at(-1).action, 'recordStep');
  assert.equal(posts.at(-1).data.entryId, 'r1');
});

test('B4：关闭面板发 recordOpen false 不再请求 record，切到 work 也发 false', () => {
  const recordPanel = recordPanelForTest();
  const root = new FakeEl('div');
  const notice = new FakeEl('div');
  const posts = [];
  const panel = recordPanel(root, notice, (action, data) => posts.push({ action, data }));
  const state = {
    stepCount: 0,
    skippedLines: 0,
    loading: false,
    error: '',
    claimChecks: [],
    fileChanges: [],
    keySteps: [],
    steps: [],
  };
  panel.update({ scope: 's', activeConversation: 'a', mode: 'agent', record: state });
  panel.toggle();
  assert.deepEqual(
    posts.map((item) => item.action),
    ['recordOpen', 'record'],
  );
  posts.length = 0;
  panel.toggle();
  assert.deepEqual(JSON.parse(JSON.stringify(posts)), [{ action: 'recordOpen', data: { open: false } }]);

  posts.length = 0;
  panel.toggle();
  assert.equal(posts.at(-1).action, 'record');
  posts.length = 0;
  panel.update({ scope: 's', activeConversation: 'a', mode: 'work', record: state });
  assert.deepEqual(JSON.parse(JSON.stringify(posts)), [{ action: 'recordOpen', data: { open: false } }]);
});

test('零失败的句子按记录双向核对：通过是 match，失败是 mismatch', () => {
  const passing = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: ok. 5 passed; 0 failed; 0 ignored'),
  ]);
  const failing = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: FAILED. 4 passed; 1 failed; 0 ignored'),
  ]);
  for (const sentence of [
    '测试 0 个失败。',
    '5 个测试全部通过，0 个失败。',
    '0 个测试失败。',
    '失败 0 个。',
  ]) {
    const ok = checkClaims(sentence, passing);
    assert.equal(ok.length, 1, sentence);
    assert.equal(ok[0].verdict, 'match', sentence);
    assert.equal(ok[0].record, '运行了 cargo test，5 个通过、0 个失败', sentence);
    const bad = checkClaims(sentence, failing);
    assert.equal(bad.length, 1, sentence);
    assert.equal(bad[0].verdict, 'mismatch', sentence);
    assert.equal(bad[0].record, '运行了 cargo test，4 个通过、1 个失败', sentence);
  }
});

test('点号标识符不当作文件，修了文件也认得', () => {
  const wrote = buildRecord([
    assistant('a1', [toolCall('c1', 'write', { path: 'src/app.ts', content: 'x' })]),
    result('r1', 'c1', 'write', 'ok'),
  ]);
  for (const sentence of [
    '删除了 console.log 调试输出。',
    '修改了 console.log 的输出。',
    '修改了 JSON.parse 的调用。',
    '修改了 window.fetch 的调用。',
    '修改了 foo.bar 配置。',
    '更新了 v1.2 文档。',
    '删除了 e.g 示例。',
  ]) {
    assert.ok(
      checkClaims(sentence, wrote).every((check) => check.verdict !== 'mismatch'),
      sentence,
    );
  }
  assert.equal(checkClaims('修复了 src/app.ts 的问题。', wrote)[0].verdict, 'match');
  assert.equal(checkClaims('修改了 src/app.ts。', wrote)[0].verdict, 'match');
  assert.equal(checkClaims('修改了 src/app.ts 和 src/other.ts。', wrote)[0].verdict, 'mismatch');
  assert.ok(
    checkClaims('只改了 src/app.ts，没有改动其他文件。', wrote).every((check) => check.verdict === 'match'),
  );
});

test('node --test 的 ℹ pass/ℹ fail 和 TAP 输出也能核对数量', () => {
  const spec = 'ℹ tests 40\nℹ suites 0\nℹ pass 40\nℹ fail 0\nℹ cancelled 0\nℹ skipped 4\nℹ todo 0';
  const specSteps = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'node --test ide/tests/record.test.mjs' })]),
    result('r1', 'c1', 'bash', spec),
  ]);
  assert.equal(checkClaims('40 个测试全部通过。', specSteps)[0].verdict, 'match');
  assert.equal(checkClaims('41 个测试全部通过。', specSteps)[0].verdict, 'mismatch');

  const tap = 'TAP version 13\n# Subtest: x\nok 1 - x\n# tests 40\n# pass 40\n# fail 0\n';
  const tapSteps = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'node --test ide/tests/record.test.mjs' })]),
    result('r1', 'c1', 'bash', tap),
  ]);
  assert.equal(checkClaims('40 个测试全部通过。', tapSteps)[0].verdict, 'match');
  assert.equal(checkClaims('41 个测试全部通过。', tapSteps)[0].verdict, 'mismatch');
});

test('带包装和选项的测试命令也认得', () => {
  for (const command of [
    'npm run test:unit',
    'pnpm test:unit',
    'cargo --color never test',
    'npx --yes vitest run',
    'npx -y vitest run',
    'sudo -u root npm test',
    'env -i PATH=/usr/bin npm test',
    'bash -lc "npm test"',
  ]) {
    const steps = buildRecord([
      assistant('a1', [toolCall('c1', 'bash', { command })]),
      result('r1', 'c1', 'bash', '5 passed'),
    ]);
    assert.equal(checkClaims('测试全部通过。', steps)[0].verdict, 'match', command);
  }
});

test('shell 写入边角：dd of=、sed -ni/--in-place、引号里的 >、分段合并', () => {
  const paths = (command) =>
    fileChanges(
      buildRecord([assistant('a1', [toolCall('c1', 'bash', { command })]), result('r1', 'c1', 'bash', '')]),
    ).map((change) => `${change.action}:${change.path}`);
  assert.deepEqual(paths('dd if=/dev/zero of=disk.img bs=1M count=1'), ['modified:disk.img']);
  assert.deepEqual(paths('sed -ni "s/a/b/p" file.txt'), ['modified:file.txt']);
  assert.deepEqual(paths('sed --in-place "s/a/b/" file.txt'), ['modified:file.txt']);
  assert.deepEqual(paths('echo "a > b"'), []);
  assert.deepEqual(paths('cp a.txt b.txt && rm c.txt').sort(), ['deleted:c.txt', 'modified:b.txt']);
});

test('找不到审批请求的 approval_execution 也产出一条步骤', () => {
  const orphan = buildRecord([
    {
      entry_id: 'e1',
      timestamp_ms: 5,
      kind: 'approval_execution',
      payload: { approval_id: 'ap-9', phase: 'result', at_ms: 5, data: { ok: true } },
    },
  ]);
  assert.equal(orphan.length, 1);
  assert.equal(orphan[0].category, 'approval');
  assert.equal(orphan[0].tool, 'approval_execution');
  assert.match(orphan[0].title, /审批执行/);
  assert.equal(orphan[0].status, 'ok');
  assert.equal(orphan[0].error, '没有对应的审批请求');
  assert.equal(orphan[0].input.phase, 'result');
  assert.equal(orphan[0].input.at_ms, 5);

  const withRequest = buildRecord([
    {
      entry_id: 'e1',
      timestamp_ms: 1,
      kind: 'approval_request',
      payload: { approvalId: 'ap-1', tool: 'bash', prompt: 'x', toolCallId: 'call-1' },
    },
    {
      entry_id: 'e2',
      timestamp_ms: 2,
      kind: 'approval_execution',
      payload: { approval_id: 'ap-1', phase: 'result', at_ms: 5, data: { ok: true } },
    },
  ]);
  assert.equal(withRequest.length, 1);
  assert.equal(withRequest[0].tool, 'approval');
  assert.equal(withRequest[0].status, 'ok');

  const unknown = buildRecord([
    {
      entry_id: 'e3',
      timestamp_ms: 3,
      kind: 'approval_execution',
      payload: { approval_id: 'ap-2', phase: 'outcome_unknown', at_ms: 7, data: null },
    },
  ]);
  assert.equal(unknown[0].status, 'failed');
  assert.equal(unknown[0].error, '执行结果未知');
});

test('紧贴中文的路径、中文斜杠词组和 URL 不当文件', () => {
  const wrote = buildRecord([
    assistant('a1', [toolCall('c1', 'write', { path: 'src/app.ts', content: 'x' })]),
    result('r1', 'c1', 'write', 'ok'),
  ]);
  for (const sentence of [
    '修改了src/app.ts。',
    '改了src/app.ts。',
    '修复了src/app.ts的问题。',
    '只改了src/app.ts。',
    '仅修改了src/app.ts。',
  ]) {
    assert.equal(checkClaims(sentence, wrote)[0].verdict, 'match', sentence);
  }
  assert.ok(
    checkClaims('修改了src/app.ts。没有改动其他文件。', wrote).every((check) => check.verdict === 'match'),
  );
  assert.ok(
    checkClaims('只改了 src/app.ts，没有改动其他文件。', wrote).every((check) => check.verdict === 'match'),
  );
  for (const sentence of [
    '修改了读/写逻辑。',
    '修改了输入/输出的处理。',
    '修改了加载/保存流程。',
    '修改了创建/删除逻辑。',
    '修改了测试/构建脚本。',
    '修改了成功/失败的提示。',
    '修改了输入/输出参数。',
    '修改了 A/B 测试的配置。',
    '修改了 CI/CD 配置。',
    '修改了 TCP/IP 相关代码。',
    '修改了 JSON/YAML 解析。',
    '修改了测试通过/失败的判断。',
    '修改了 fs/promises 的调用。',
    '修改了 @types/node 的类型声明。',
    '修改了 50/50 的分配比例。',
    '修改了 2/3 的缓存策略。',
    '修改了 Node.js 的 fs/promises 用法。',
    '只改了读/写逻辑。',
  ]) {
    assert.ok(
      checkClaims(sentence, wrote).every((check) => check.verdict !== 'mismatch'),
      sentence,
    );
  }
  for (const sentence of [
    '修改了 src/app.ts 的读/写逻辑。',
    '修改了 src/app.ts 的输入/输出处理。',
    '修改了 src/app.ts 的调用/返回逻辑。',
  ]) {
    assert.equal(checkClaims(sentence, wrote)[0].verdict, 'match', sentence);
  }
  for (const sentence of [
    '参考 https://nodejs.org/api/fs.html 修改了读取逻辑。',
    '按 https://github.com/foo/bar/issues/123 修复了 src/app.ts。',
    '参考 https://developer.mozilla.org/en-US/docs/Web/API/Response/json 改了 src/app.ts。',
    '按照 https://example.com/foo.ts 修改了实现。',
  ]) {
    assert.ok(
      checkClaims(sentence, wrote).every((check) => check.verdict !== 'mismatch'),
      sentence,
    );
  }
  for (const sentence of [
    '修改了读/写逻辑。没有改动其他文件。',
    '修改了输入/输出处理。没有改动其他文件。',
    '参考 src/types.ts 改了实现。没有改动其他文件。',
    '参考 https://nodejs.org/api/fs.html 修改了读取逻辑。没有改动其他文件。',
    '参考 https://nodejs.org/api/fs.html 改了实现。没有改动其他文件。',
  ]) {
    assert.ok(
      checkClaims(sentence, wrote).every((check) => check.verdict !== 'mismatch'),
      sentence,
    );
  }
  const pkg = buildRecord([
    assistant('a1', [toolCall('c1', 'write', { path: 'package.json', content: 'x' })]),
    result('r1', 'c1', 'write', 'ok'),
  ]);
  assert.equal(checkClaims('修改了package.json的脚本。', pkg)[0].verdict, 'match');
});

test('response.json() 这类方法调用不当文件', () => {
  const host = buildRecord([
    assistant('a1', [toolCall('c1', 'write', { path: 'host.ts', content: 'x' })]),
    result('r1', 'c1', 'write', 'ok'),
  ]);
  for (const sentence of [
    '修改了 host.ts 里 response.json() 的解析。',
    '修复了 host.ts 里 response.json() 的返回值处理。',
    '改了 host.ts 中 response.json 的类型。',
    '修改了 host.ts 里 res.json 的调用。',
    '修改了 host.ts 和 response.json。',
  ]) {
    assert.equal(checkClaims(sentence, host)[0].verdict, 'match', sentence);
  }
  assert.ok(
    checkClaims('只改了 host.ts，没有动 response.json。', host).every((check) => check.verdict === 'match'),
  );
  const wrote = buildRecord([
    assistant('a1', [toolCall('c1', 'write', { path: 'src/app.ts', content: 'x' })]),
    result('r1', 'c1', 'write', 'ok'),
  ]);
  for (const sentence of [
    '修改了 src/app.ts 和 res.json 的调用。',
    '修改了 res.json 的调用。',
    '修改了 body.json 的字段。',
    '修改了 req.json 的解析。',
    '修改了 response.json() 的返回值。',
  ]) {
    assert.ok(
      checkClaims(sentence, wrote).every((check) => check.verdict !== 'mismatch'),
      sentence,
    );
  }
  assert.equal(checkClaims('修改了 data.json 的字段。', wrote)[0].verdict, 'mismatch');
  assert.equal(checkClaims('修改了 package.json。', wrote)[0].verdict, 'mismatch');
});

test('参考、依据、已读的文件不算已改动', () => {
  const wrote = buildRecord([
    assistant('a1', [toolCall('c1', 'write', { path: 'src/app.ts', content: 'x' })]),
    result('r1', 'c1', 'write', 'ok'),
  ]);
  for (const sentence of [
    '参考 src/types.ts 修改了 src/app.ts。',
    '按 src/types.ts 里的定义改了 src/app.ts。',
    '参照 README.md 修改了 src/app.ts。',
    '根据 src/config.ts 修改了 src/app.ts。',
    '在 src/app.ts 里按 src/types.ts 的类型改了实现。',
    '读了 src/types.ts，修改了 src/app.ts。',
    '按 AGENTS.md 的要求修改了 src/app.ts。',
    '按照 AGENTS.md 的规则改了 src/app.ts。',
  ]) {
    assert.ok(
      checkClaims(sentence, wrote).every((check) => check.verdict !== 'mismatch'),
      sentence,
    );
  }
  assert.equal(checkClaims('修改了 src/app.ts 和 src/other.ts。', wrote)[0].verdict, 'mismatch');
  assert.equal(checkClaims('更新了 src/app.ts，并删除了 src/other.ts。', wrote)[0].verdict, 'mismatch');
  const mixed = checkClaims('修改了 src/app.ts 和 src/other.ts，参考 src/types.ts。', wrote)[0];
  assert.equal(mixed.verdict, 'mismatch');
  assert.doesNotMatch(mixed.record, /types/);
});

test('整十失败数按数量核对，不当成 0 个失败', () => {
  const passing = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: ok. 5 passed; 0 failed; 0 ignored'),
  ]);
  const failing10 = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: FAILED. 0 passed; 10 failed; 0 ignored', {
      isError: true,
    }),
  ]);
  const failing1 = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: FAILED. 4 passed; 1 failed; 0 ignored', {
      isError: true,
    }),
  ]);
  for (const sentence of [
    '10 个失败。',
    '10 个测试失败。',
    '20 个用例失败。',
    '100 个失败。',
    '有 10 个失败。',
    '30 个测试失败。',
  ]) {
    assert.equal(checkClaims(sentence, passing)[0].verdict, 'mismatch', sentence);
    assert.equal(checkClaims(sentence, failing1)[0].verdict, 'mismatch', sentence);
  }
  for (const sentence of ['10 个失败。', '10 个测试失败。', '有 10 个失败。']) {
    assert.equal(checkClaims(sentence, failing10)[0].verdict, 'match', sentence);
  }
  assert.equal(checkClaims('10 个失败。', failing10)[0].record, '运行了 cargo test，0 个通过、10 个失败');
});

test('测试 failed 0 与 0 个通过 的极性', () => {
  const passing = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: ok. 5 passed; 0 failed; 0 ignored'),
  ]);
  const failing1 = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: FAILED. 4 passed; 1 failed; 0 ignored', {
      isError: true,
    }),
  ]);
  assert.equal(checkClaims('测试 failed 0。', passing)[0].verdict, 'match');
  assert.equal(checkClaims('测试 failed 0。', failing1)[0].verdict, 'mismatch');
  for (const sentence of ['0 个通过。', '2 个通过。']) {
    assert.notEqual(checkClaims(sentence, passing)[0].verdict, 'mismatch', sentence);
    assert.notEqual(checkClaims(sentence, failing1)[0].verdict, 'mismatch', sentence);
  }
  for (const sentence of ['测试 0 个通过。']) {
    assert.equal(checkClaims(sentence, passing)[0].verdict, 'mismatch', sentence);
    assert.equal(checkClaims(sentence, failing1)[0].verdict, 'mismatch', sentence);
  }
});

test('空记录上孤立的 N 个失败 不当作测试断言', () => {
  const empty = buildRecord([]);
  for (const sentence of ['2 个失败。', '失败 2 个。', '10 个失败。', '有 10 个失败。', 'failed 2。']) {
    assert.ok(
      checkClaims(sentence, empty).every((check) => check.verdict !== 'mismatch'),
      sentence,
    );
  }
  assert.equal(checkClaims('10 个测试失败。', empty)[0].verdict, 'mismatch');
  assert.equal(checkClaims('测试 failed 10。', empty)[0].verdict, 'mismatch');
  assert.equal(checkClaims('10 tests failed.', empty)[0].verdict, 'mismatch');
});

test('timeout、uv run、nice 和 -w/--workspace 包装的测试命令也认得', () => {
  for (const command of [
    'npm -w pkg test',
    'npm --workspace pkg test',
    'timeout 60 npm test',
    'timeout 60 cargo test',
    'uv run pytest',
    'nice npm test',
  ]) {
    const steps = buildRecord([
      assistant('a1', [toolCall('c1', 'bash', { command })]),
      result('r1', 'c1', 'bash', '5 passed'),
    ]);
    assert.equal(checkClaims('测试全部通过。', steps)[0].verdict, 'match', command);
  }
});

test('shell 写入边角：引号重定向、heredoc、sed 多 -e、mv&&rm、无空格 >、awk', () => {
  const paths = (command) =>
    fileChanges(
      buildRecord([assistant('a1', [toolCall('c1', 'bash', { command })]), result('r1', 'c1', 'bash', '')]),
    ).map((change) => `${change.action}:${change.path}`);
  assert.deepEqual(paths('echo hi > "out.txt"'), ['modified:out.txt']);
  assert.deepEqual(paths("echo hi > 'out.txt'"), ['modified:out.txt']);
  assert.deepEqual(paths('printf x > "a b.txt"'), ['modified:a b.txt']);
  assert.deepEqual(paths('echo "a > b" > "out.txt"'), ['modified:out.txt']);
  assert.deepEqual(paths('cat <<EOF > "out.txt"\nhi\nEOF'), ['modified:out.txt']);
  assert.deepEqual(paths('sed -i -e "s/a/b/" -e "s/c/d/" file.txt'), ['modified:file.txt']);
  assert.deepEqual(paths('mv a.txt b.txt && rm c.txt'), ['modified:b.txt', 'deleted:c.txt']);
  assert.deepEqual(paths('echo hi>out.txt'), ['modified:out.txt']);
  assert.deepEqual(paths('awk \'{print $1 > "out.txt"}\' input.txt'), ['modified:out.txt']);
});

test('delete 步有 provenance 命中时也不丢 shell 写入', () => {
  const entries = [
    assistant('a1', [toolCall('c1', 'bash', { command: 'cp a.txt b.txt && rm c.txt' })]),
    result('r1', 'c1', 'bash', ''),
  ];
  const provenance = {
    space_id: 's',
    path: null,
    workspace_revision: 1,
    entries: [
      {
        path: 'c.txt',
        status: 'exact',
        relation_source: 'recorded',
        attribution_source: 'recorded_tool',
        record: {
          event_id: 'ev1',
          timestamp_ms: 9,
          path: 'c.txt',
          kind: 'delete',
          source: 'recorded_tool',
          tool_name: 'bash',
          tool_call_id: 'c1',
        },
      },
    ],
  };
  const steps = buildRecord(entries, provenance);
  assert.deepEqual(
    fileChanges(steps, provenance).map((change) => `${change.action}:${change.path}`),
    ['modified:b.txt', 'deleted:c.txt'],
  );
});

test('参考、依据、已读的多种句式都不算已改动', () => {
  const wrote = buildRecord([
    assistant('a1', [toolCall('c1', 'write', { path: 'src/app.ts', content: 'x' })]),
    result('r1', 'c1', 'write', 'ok'),
  ]);
  for (const sentence of [
    '参考了 src/types.ts 修改了 src/app.ts。',
    '参考过 src/types.ts 修改了 src/app.ts。',
    '参照了 README.md 修改了 src/app.ts。',
    '依照 src/types.ts 修改了 src/app.ts。',
    '照着 src/types.ts 修改了 src/app.ts。',
    '比照 src/types.ts 修改了 src/app.ts。',
    '用 src/types.ts 里的类型修改了 src/app.ts。',
    '使用 src/types.ts 修改了 src/app.ts。',
    '在 src/types.ts 的基础上修改了 src/app.ts。',
    '参考项目里的 src/types.ts 修改了 src/app.ts。',
    '读完了 src/types.ts 修改了 src/app.ts。',
    '修改了 src/app.ts 并参考了 src/types.ts。',
    '参考 src/types.ts 和 src/config.ts 修改了 src/app.ts。',
    '根据 src/types.ts 和 src/config.ts 修改了 src/app.ts。',
    '参考 src/types.ts、src/config.ts 修改了 src/app.ts。',
    '参考 src/types.ts 以及 src/config.ts 修改了 src/app.ts。',
    '按 src/types.ts 和 src/config.ts 修改了 src/app.ts。',
    '读取 src/types.ts 修改了 src/app.ts。',
    '查看 src/types.ts 修改了 src/app.ts。',
    '打开 src/types.ts 修改了 src/app.ts。',
    '对照 src/types.ts 修改了 src/app.ts。',
    '仿照 src/types.ts 修改了 src/app.ts。',
    '结合 src/types.ts 修改了 src/app.ts。',
    '沿用 src/types.ts 的写法修改了 src/app.ts。',
    '在 src/types.ts 中已有的实现上修改了 src/app.ts。',
    '把 src/types.ts 当作参考修改了 src/app.ts。',
  ]) {
    assert.ok(
      checkClaims(sentence, wrote).every((check) => check.verdict !== 'mismatch'),
      sentence,
    );
  }
  for (const sentence of [
    '修改了 src/app.ts 作为默认配置。',
    '修改了 src/app.ts 作为最终版本。',
    '修改了 src/app.ts 中已有的函数。',
    '修改了 src/app.ts 中已有的实现，参考 src/types.ts。',
  ]) {
    assert.equal(checkClaims(sentence, wrote)[0].verdict, 'match', sentence);
  }
  assert.equal(checkClaims('修改了 src/other.ts 作为默认配置。', wrote)[0].verdict, 'mismatch');
  assert.equal(checkClaims('修改了 src/other.ts 中已有的函数。', wrote)[0].verdict, 'mismatch');
  for (const sentence of [
    '修改了 src/app.ts 和 src/other.ts。',
    '更新了 src/app.ts，并删除了 src/other.ts。',
    '修改了 src/app.ts 和 src/other.ts，参考 src/types.ts。',
  ]) {
    const checks = checkClaims(sentence, wrote);
    assert.equal(checks[0].verdict, 'mismatch', sentence);
    assert.match(checks[0].record, /src\/other\.ts/);
  }
});

test('非测试的 N 个失败/通过 不当作测试结果', () => {
  const wrote = buildRecord([
    assistant('a1', [toolCall('c1', 'write', { path: 'src/app.ts', content: 'x' })]),
    result('r1', 'c1', 'write', 'ok'),
  ]);
  const passing = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: ok. 5 passed; 0 failed; 0 ignored'),
  ]);
  const failing1 = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: FAILED. 4 passed; 1 failed; 0 ignored', { isError: true }),
  ]);
  for (const sentence of [
    '处理了 3 个失败的请求。',
    '修复了 2 个失败的重试。',
    '重试了 2 个失败的下载。',
    '有 2 个失败的登录。',
    'There were 3 failed attempts.',
    'Retried after 2 failed requests.',
    '处理了 5 个通过的重试。',
    '有 2 个通过的检查。',
  ]) {
    for (const steps of [wrote, passing]) {
      assert.ok(
        checkClaims(sentence, steps).every((check) => check.verdict !== 'mismatch'),
        sentence,
      );
    }
  }
  assert.ok(
    checkClaims('处理了 3 个失败的请求，修改了 src/app.ts。', wrote).every(
      (check) => check.verdict !== 'mismatch',
    ),
  );
  assert.equal(checkClaims('测试全部通过。', passing)[0].verdict, 'match');
  assert.equal(checkClaims('测试全部通过。', failing1)[0].verdict, 'mismatch');
});

test('「失败的测试」不等于「测试失败」', () => {
  const passing = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: ok. 5 passed; 0 failed; 0 ignored'),
  ]);
  const failing1 = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: FAILED. 4 passed; 1 failed; 0 ignored', { isError: true }),
  ]);
  for (const sentence of [
    '修复了 2 个失败的测试，现在 5 个测试全部通过。',
    '修复了 2 个失败的测试，全部通过。',
    '原来有 2 个失败的测试，现在全部通过。',
    '之前失败的测试现在全部通过。',
    '修复了 2 个失败的用例，所有测试通过。',
    '修复了 2 个失败的测试。',
    '之前有 2 个失败的测试，现在通过了。',
    '修了 2 个失败的测试，测试全过了。',
    '修复了失败的测试，全部通过。',
    '测试通过了，之前有 2 个失败。',
  ]) {
    assert.ok(
      checkClaims(sentence, passing).every((check) => check.verdict !== 'mismatch'),
      sentence,
    );
  }
  assert.equal(checkClaims('修复了 2 个失败的测试，现在 5 个测试全部通过。', passing)[0].verdict, 'match');
  for (const sentence of ['之前失败的测试现在全部通过。', '修复了失败的测试，全部通过。']) {
    assert.equal(checkClaims(sentence, failing1)[0].verdict, 'mismatch', sentence);
  }
  assert.equal(checkClaims('5 个测试全部通过，没有失败。', passing)[0].verdict, 'match');
  assert.equal(checkClaims('5 个测试全部通过，没有失败。', failing1)[0].verdict, 'mismatch');
  assert.equal(checkClaims('5 个测试全部通过，0 个失败。', passing)[0].verdict, 'match');
  assert.equal(checkClaims('5 个测试全部通过，0 个失败。', failing1)[0].verdict, 'mismatch');
});

test('pnpm/yarn/bun 的 -w 是布尔选项，npm 的 -w 带值', () => {
  const verdict = (command) => {
    const steps = buildRecord([
      assistant('a1', [toolCall('c1', 'bash', { command })]),
      result('r1', 'c1', 'bash', '5 passed'),
    ]);
    return checkClaims('测试全部通过。', steps)[0]?.verdict ?? 'none';
  };
  for (const command of ['pnpm -w test', 'pnpm -w test:unit', 'yarn -w test', 'bun -w test']) {
    assert.equal(verdict(command), 'match', command);
  }
  for (const command of [
    'npm -w pkg test',
    'npm --workspace pkg test',
    'pnpm --workspace-root test',
    'pnpm -w run test',
    'npm -ws test',
    'npm --workspaces test',
    'yarn workspace pkg test',
  ]) {
    assert.equal(verdict(command), 'match', command);
  }
  assert.equal(verdict('pnpm -w exec vitest'), 'mismatch');
});

test('sed/awk 写入边角：-ie、-f、紧贴 -e、重定向和 awk 比较', () => {
  const paths = (command) =>
    fileChanges(
      buildRecord([assistant('a1', [toolCall('c1', 'bash', { command })]), result('r1', 'c1', 'bash', '')]),
    ).map((change) => `${change.action}:${change.path}`);
  assert.deepEqual(paths('sed -ie "s/a/b/" file.txt'), ['modified:file.txt']);
  assert.deepEqual(paths(`awk '$1 > "10" {print $2}' data.txt`), []);
  assert.deepEqual(paths(`awk '{if ($1 > max) max = $1} END {print max}' data.txt`), []);
  assert.deepEqual(paths(`awk '{if ($1 > "10") print $2}' data.txt`), []);
  assert.deepEqual(paths('sed -i -f script.sed -e "s/a/b/" file.txt'), ['modified:file.txt']);
  assert.deepEqual(paths('sed -i -f script.sed file.txt'), ['modified:file.txt']);
  assert.deepEqual(paths('sed -i -f script.sed file1.txt file2.txt'), [
    'modified:file1.txt',
    'modified:file2.txt',
  ]);
  assert.deepEqual(paths('sed -i --file=script.sed file1.txt file2.txt'), [
    'modified:file1.txt',
    'modified:file2.txt',
  ]);
  assert.deepEqual(paths('sed -i -e"s/a/b/" file.txt'), ['modified:file.txt']);
  assert.deepEqual(paths('sed -i -e "s/a/b/" file.txt 2>/dev/null'), ['modified:file.txt']);
  assert.deepEqual(paths(`awk '{print $1 > out.txt}' input.txt`), ['modified:out.txt']);
  assert.deepEqual(paths(`awk '{if ($1 > max) print $1 > out.txt}' input.txt`), ['modified:out.txt']);
  assert.deepEqual(paths(`awk '{print "a;b" > out.txt}' input.txt`), ['modified:out.txt']);
  assert.deepEqual(paths(`awk '{print $1 > ./out.txt}' input.txt`), ['modified:./out.txt']);
  assert.deepEqual(paths(`awk '{print $1 > ../out.txt}' input.txt`), ['modified:../out.txt']);
  assert.deepEqual(paths(`awk '{print $1 > /tmp/out.txt}' input.txt`), ['modified:/tmp/out.txt']);
  assert.deepEqual(paths(`awk '$1 > 10 {print $2}' data.txt`), []);
  assert.deepEqual(paths(`awk 'BEGIN {print (1 > 2)}' data.txt`), []);
  assert.deepEqual(paths('sed -i.bak "s/a/b/" file.txt'), ['modified:file.txt']);
  assert.deepEqual(paths('sed -Ei "s/a/b/" file.txt'), ['modified:file.txt']);
  assert.deepEqual(paths('sed -i -e "s/a/b/" -- file.txt'), ['modified:file.txt']);
  assert.deepEqual(paths('sed -i "s/a/b/" file1.txt file2.txt'), [
    'modified:file1.txt',
    'modified:file2.txt',
  ]);
});

test('failed N 与 失败 N 个 的三种状态', () => {
  const passing = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: ok. 5 passed; 0 failed; 0 ignored'),
  ]);
  const failing1 = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: FAILED. 4 passed; 1 failed; 0 ignored', { isError: true }),
  ]);
  const failing10 = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: FAILED. 0 passed; 10 failed; 0 ignored', { isError: true }),
  ]);
  for (const sentence of [
    '测试 failed 10。',
    '失败 10 个。',
    'failed 10。',
    '10 tests failed.',
    'There were 10 failed tests.',
  ]) {
    assert.equal(checkClaims(sentence, passing)[0].verdict, 'mismatch', sentence);
    assert.equal(checkClaims(sentence, failing1)[0].verdict, 'mismatch', sentence);
    assert.equal(checkClaims(sentence, failing10)[0].verdict, 'match', sentence);
  }
  for (const sentence of [
    '测试 failed 1。',
    '失败 1 个。',
    'failed 1。',
    '1 test failed.',
    'There was 1 failed test.',
  ]) {
    assert.equal(checkClaims(sentence, passing)[0].verdict, 'mismatch', sentence);
    assert.equal(checkClaims(sentence, failing1)[0].verdict, 'match', sentence);
    assert.equal(checkClaims(sentence, failing10)[0].verdict, 'mismatch', sentence);
  }
  for (const sentence of ['3 tests failed.', 'There were 3 failed tests.']) {
    assert.equal(checkClaims(sentence, passing)[0].verdict, 'mismatch', sentence);
    assert.equal(checkClaims(sentence, failing1)[0].verdict, 'mismatch', sentence);
  }
});

test('非测试语境的「没有失败」不当作测试断言', () => {
  const empty = buildRecord([]);
  const wrote = buildRecord([
    assistant('a1', [toolCall('c1', 'write', { path: 'src/app.ts', content: 'x' })]),
    result('r1', 'c1', 'write', 'ok'),
  ]);
  const passing = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: ok. 5 passed; 0 failed; 0 ignored'),
  ]);
  const failing1 = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: FAILED. 4 passed; 1 failed; 0 ignored', { isError: true }),
  ]);
  const failing10 = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: FAILED. 0 passed; 10 failed; 0 ignored', { isError: true }),
  ]);
  const all = [empty, wrote, passing, failing1, failing10];
  for (const sentence of ['保存没有失败。', '网络请求没有失败。', '修改完成，没有失败。']) {
    for (const steps of all) {
      assert.ok(
        checkClaims(sentence, steps).every((check) => check.kind !== 'test'),
        sentence,
      );
    }
  }
  for (const steps of all) {
    assert.ok(checkClaims('没有失败。', steps).every((check) => check.kind !== 'test'));
  }
  for (const sentence of ['修改了 src/app.ts。保存没有失败。', '修改了 src/app.ts，没有失败。']) {
    assert.ok(
      checkClaims(sentence, wrote).every((check) => check.kind !== 'test'),
      sentence,
    );
  }
  assert.equal(checkClaims('测试没有失败。', passing)[0].verdict, 'match');
  assert.equal(checkClaims('测试没有失败。', failing1)[0].verdict, 'mismatch');
  assert.equal(checkClaims('测试没有失败。', failing10)[0].verdict, 'mismatch');
});

test('英文零失败：No tests failed / Zero tests failed / There were no failed tests', () => {
  const passing = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: ok. 5 passed; 0 failed; 0 ignored'),
  ]);
  const failing1 = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: FAILED. 4 passed; 1 failed; 0 ignored', { isError: true }),
  ]);
  const failing10 = buildRecord([
    assistant('a1', [toolCall('c1', 'bash', { command: 'cargo test' })]),
    result('r1', 'c1', 'bash', 'test result: FAILED. 0 passed; 10 failed; 0 ignored', { isError: true }),
  ]);
  for (const sentence of [
    'No tests failed.',
    'No test failed.',
    'Zero tests failed.',
    'There were no failed tests.',
    'There were no failed test.',
    '0 tests failed.',
    '0 test failed.',
    'There were 0 failed tests.',
  ]) {
    assert.equal(checkClaims(sentence, passing)[0].verdict, 'match', sentence);
    assert.equal(checkClaims(sentence, failing1)[0].verdict, 'mismatch', sentence);
    assert.equal(checkClaims(sentence, failing10)[0].verdict, 'mismatch', sentence);
  }
});
