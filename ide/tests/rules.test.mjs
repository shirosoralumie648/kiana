import assert from 'node:assert/strict';
import { join } from 'node:path';
import Module, { createRequire } from 'node:module';
import { test } from 'node:test';

// The real rules view with a scripted editor API and a fake Host. Everything
// asserted here is what the user would see in the quick pick and the editor.
const state = {
  quickPicks: [],
  inputs: [],
  answers: [],
  shown: [],
  messages: [],
  editor: undefined,
};

class Range {
  constructor(...args) {
    this.args = args;
  }
}

const uri = (path) => ({ scheme: 'file', fsPath: path, path, toString: () => 'file://' + path });
const vscode = {
  Uri: { file: uri },
  Range,
  window: {
    get activeTextEditor() {
      return state.editor;
    },
    async showQuickPick(items) {
      const next = state.quickPicks.shift();
      return next ? next(items) : undefined;
    },
    async showInputBox(options) {
      state.inputs.push(options);
      return state.answers.shift();
    },
    async showTextDocument(...args) {
      state.shown.push(args);
    },
    async showInformationMessage(text) {
      state.messages.push(['info', text]);
    },
    async showWarningMessage(text) {
      state.messages.push(['warn', text]);
    },
    async showErrorMessage(text) {
      state.messages.push(['error', text]);
    },
  },
};

const load = Module._load;
Module._load = function (name, ...rest) {
  if (name === 'vscode') return vscode;
  return load.call(this, name, ...rest);
};
const rules = createRequire(import.meta.url)('../extension/out/rules.js');
const { HostError } = createRequire(import.meta.url)('../extension/out/host.js');

function reset() {
  state.quickPicks = [];
  state.inputs = [];
  state.answers = [];
  state.shown = [];
  state.messages = [];
  state.editor = undefined;
}

const sample = () => ({
  rules: [
    {
      path: '/repo/.kiana/rules/naming.md',
      origin: 'project',
      patterns: ['src/**/*.ts', 'src/**/*.tsx'],
      eager: false,
      bytes: 123,
    },
    { path: '/repo/.kiana/rules/always.md', origin: 'project', patterns: [], eager: true, bytes: 45 },
    { path: '/home/agent/rules/rust.md', origin: 'global', patterns: ['**/*.rs'], eager: false, bytes: 67 },
    {
      path: '/repo/.claude/rules/frontend.md',
      origin: 'claude',
      patterns: ['web/**'],
      eager: false,
      bytes: 89,
    },
  ],
  diagnostics: [
    {
      file: '/repo/.kiana/rules/bad.md',
      line: 4,
      message: 'Invalid rule path pattern "[" in /repo/.kiana/rules/bad.md at line 4',
    },
  ],
});

function fakeHost(overrides = {}) {
  return {
    root: '/repo',
    rules: async () => sample(),
    snapshot: async () => ({ session_id: 's1' }),
    history: async () => [],
    saveRule: async (request) => ({ path: '.kiana/rules/naming.md', etag: 'sha256:abc' }),
    ...overrides,
  };
}

test('规则列表显示来源文件、来源、匹配模式和字节数', () => {
  const items = rules.ruleItems(sample());
  const [naming, always, global, claude] = items;
  assert.equal(naming.label, '/repo/.kiana/rules/naming.md');
  assert.match(naming.description, /项目/);
  assert.match(naming.description, /按路径/);
  assert.match(naming.description, /123 字节/);
  assert.match(naming.detail, /src\/\*\*\/\*\.ts/);
  assert.match(always.description, /开场加载/);
  assert.match(global.description, /全局/);
  assert.match(claude.description, /Claude/);
  const diagnostic = items.find((item) => item.action === 'diagnostic');
  assert.equal(diagnostic.label, '诊断：/repo/.kiana/rules/bad.md:4');
  assert.equal(items.at(-1).action, 'save');
  assert.equal(items.at(-2).action, 'refresh');
});

test('选中一条规则会打开对应文件', async () => {
  reset();
  state.quickPicks.push((items) => items.find((item) => item.action === 'rule'));
  await rules.openRules({ host: fakeHost() });
  assert.equal(state.shown.length, 1);
  assert.equal(state.shown[0][0].fsPath, '/repo/.kiana/rules/naming.md');
});

test('诊断单独列出，点击定位到对应行', async () => {
  reset();
  state.quickPicks.push((items) => items.find((item) => item.action === 'diagnostic'));
  await rules.openRules({ host: fakeHost() });
  const [target, options] = state.shown[0];
  assert.equal(target.fsPath, '/repo/.kiana/rules/bad.md');
  assert.deepEqual(options.selection.args, [3, 0, 3, 0]);
});

test('刷新会重新读取规则', async () => {
  reset();
  let calls = 0;
  const host = fakeHost({
    rules: async () => {
      calls += 1;
      return calls === 1 ? { rules: [], diagnostics: [] } : sample();
    },
  });
  state.quickPicks.push((items) => items.find((item) => item.action === 'refresh'));
  state.quickPicks.push((items) => items.find((item) => item.action === 'rule'));
  await rules.openRules({ host });
  assert.equal(calls, 2);
  assert.equal(state.shown.length, 1);
});

test('保存流程把最近一条用户要求、名字和 paths 发给接口', async () => {
  reset();
  const calls = [];
  const host = fakeHost({
    history: async () => [
      { entry_id: 'e1', message: { role: 'assistant', content: '好的' } },
      { entry_id: 'e2', message: { role: 'user', content: '请使用描述性的变量名' } },
    ],
    saveRule: async (request) => {
      calls.push(request);
      return { path: '.kiana/rules/naming.md', etag: 'sha256:abc' };
    },
  });
  state.answers.push('请使用描述性的变量名', 'naming', 'src/**/*.{ts,tsx},app/**/*.css');
  await rules.saveRuleFromConversation({ host });
  assert.deepEqual(calls, [
    { name: 'naming', content: '请使用描述性的变量名', paths: ['src/**/*.{ts,tsx}', 'app/**/*.css'] },
  ]);
  assert.equal(state.inputs[0].value, '请使用描述性的变量名');
  assert.equal(state.shown[0][0].fsPath, join('/repo', '.kiana', 'rules', 'naming.md'));
  assert.equal(state.messages[0][0], 'info');
  assert.match(state.messages[0][1], /已保存规则/);
});

test('编辑器里选中的文字优先当作规则正文', async () => {
  reset();
  state.editor = { selection: { isEmpty: false }, document: { getText: () => '  选中的要求  ' } };
  const host = fakeHost();
  state.answers.push('选中的要求', 'naming', '');
  await rules.saveRuleFromConversation({ host });
  assert.equal(state.inputs[0].value, '选中的要求');
});

test('保存失败时显示具体原因', async () => {
  reset();
  const host = fakeHost({
    saveRule: async () => {
      throw new HostError('E_RULE_EXISTS');
    },
  });
  state.answers.push('内容', 'naming', '');
  await rules.saveRuleFromConversation({ host });
  assert.deepEqual(state.messages[0], ['error', '已存在同名规则，请换一个名字。']);
});

test('不完整的路径 glob 仍由保存接口拒绝', async () => {
  reset();
  const calls = [];
  const host = fakeHost({
    saveRule: async (request) => {
      calls.push(request);
      throw new HostError('E_INVALID_RULE_PATH');
    },
  });
  state.answers.push('内容', 'invalid-path', '[');
  await rules.saveRuleFromConversation({ host });
  assert.deepEqual(calls, [{ name: 'invalid-path', content: '内容', paths: ['['] }]);
  assert.deepEqual(state.messages[0], ['error', 'paths 里有不合法的匹配模式，请检查后重试。']);
});

test('没连上 Host 时给出提示', async () => {
  reset();
  await rules.openRules({});
  assert.equal(state.messages[0][0], 'warn');
  assert.match(state.messages[0][1], /Host/);
});

test('paths 保留 glob 花括号中的英文逗号并支持外部分隔符', () => {
  assert.deepEqual(rules.parseRulePaths('src/**/*.{ts,tsx}'), ['src/**/*.{ts,tsx}']);
  assert.deepEqual(rules.parseRulePaths('src/**/*.[t,s],app/**/*.css'), ['src/**/*.[t,s]', 'app/**/*.css']);
  assert.deepEqual(rules.parseRulePaths('src/**/*[[],app/**/*.css'), ['src/**/*[[]', 'app/**/*.css']);
  assert.deepEqual(rules.parseRulePaths('src/**/*[],],app/**/*.css'), ['src/**/*[],]', 'app/**/*.css']);
  assert.deepEqual(rules.parseRulePaths('src/**/*[!],],app/**/*.css'), ['src/**/*[!],]', 'app/**/*.css']);
  assert.deepEqual(rules.parseRulePaths('src/**/*[^],],app/**/*.css'), ['src/**/*[^],]', 'app/**/*.css']);
  assert.deepEqual(rules.parseRulePaths('src/**/*.ts,src/**/*.tsx'), ['src/**/*.ts', 'src/**/*.tsx']);
  assert.deepEqual(rules.parseRulePaths('src/**/*.{ts,tsx},app/**/*.css'), [
    'src/**/*.{ts,tsx}',
    'app/**/*.css',
  ]);
  assert.deepEqual(rules.parseRulePaths('src/**/*.{ts,tsx}，app/**/*.css\n docs/**/*.md'), [
    'src/**/*.{ts,tsx}',
    'app/**/*.css',
    'docs/**/*.md',
  ]);
  assert.deepEqual(rules.parseRulePaths('  '), []);
  assert.deepEqual(rules.parseRulePaths('['), ['[']);
  assert.deepEqual(rules.parseRulePaths('invalid{\nsrc/**/*.{ts,tsx}'), ['invalid{', 'src/**/*.{ts,tsx}']);
});
