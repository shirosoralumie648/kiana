import test from 'node:test';
import assert from 'node:assert/strict';
import {
  GEMINI,
  MESSAGES,
  MODEL_APIS,
  OPENAI,
  canPlan,
  catalogProblems,
  checkModel,
  readCatalog,
  safeLabel,
  secretNameFor,
  upsertModel,
  validGeminiId,
} from '../scripts/model-catalog.mjs';

const base = {
  id: 'sky-chat',
  name: 'Sky Chat',
  api: OPENAI,
  contextWindow: 98304,
  maxTokens: 4096,
  structuredOutput: true,
  cost: { input: 1.2, output: 3.5 },
  endpoint: 'https://api.example.com/v1/chat/completions',
  secret: 'MODEL_KEY_TEST',
};

const kinds = (model, options) => checkModel(model, options).map((issue) => issue.kind);

test('checkModel accepts a well-formed model and lists the four hosted protocols', () => {
  assert.deepEqual(checkModel(base), []);
  assert.deepEqual(
    MODEL_APIS.map((entry) => entry.value),
    [OPENAI, MESSAGES, 'openai-responses', GEMINI],
  );
});

test('checkModel rejects plain http endpoints except local loopback', () => {
  const http = { ...base, endpoint: 'http://api.example.com/v1/chat/completions' };
  assert.deepEqual(kinds(http), ['address']);
  assert.deepEqual(checkModel(http, { local: true }).length, 1);
  const loopback = { ...base, endpoint: 'http://127.0.0.1:8787/v1/chat/completions' };
  assert.deepEqual(checkModel(loopback, { local: true }), []);
  assert.deepEqual(kinds(loopback), ['address']);
});

test('checkModel rejects endpoints with query, fragment or credentials', () => {
  for (const endpoint of [
    'https://api.example.com/v1/chat/completions?key=1',
    'https://api.example.com/v1/chat/completions#frag',
    'https://user:pass@api.example.com/v1/chat/completions',
  ]) {
    assert.deepEqual(kinds({ ...base, endpoint }), ['address'], endpoint);
  }
});

test('checkModel rejects malformed secret names', () => {
  for (const secret of ['MODEL_KEY_', 'model_key_test', 'MODEL_KEY_TEST-1', 'OTHER_KEY']) {
    assert.ok(kinds({ ...base, secret }).includes('secret'), secret);
  }
  assert.deepEqual(checkModel({ ...base, secret: 'MODEL_KEY_' + 'A'.repeat(90) }), []);
});

test('checkModel validates Gemini endpoint path shape and id syntax', () => {
  const gemini = {
    ...base,
    api: GEMINI,
    id: 'actual-gemini',
    endpoint: 'https://generativelanguage.googleapis.com/v1beta/models/actual-gemini:generateContent',
  };
  assert.deepEqual(checkModel(gemini), []);
  assert.ok(kinds({ ...gemini, endpoint: 'https://generativelanguage.googleapis.com/v1beta/models/bad id:generateContent' }).includes('api'));
  assert.ok(kinds({ ...gemini, endpoint: 'https://generativelanguage.googleapis.com/v1beta/models/actual-gemini' }).includes('api'));
  assert.equal(validGeminiId('a:b'), false);
  assert.equal(validGeminiId('actual-gemini'), true);
  // Rust uses rsplit_once("/models/") on the URL path: the last segment wins.
  assert.deepEqual(
    checkModel({ ...gemini, endpoint: 'https://example.test/models/old/models/actual-gemini:generateContent' }),
    [],
  );
  assert.ok(
    kinds({ ...gemini, endpoint: 'https://example.test/models/old/models/bad id:generateContent' }).includes('api'),
  );
});

test('checkModel mirrors Rust Model::valid on shared edge cases', () => {
  const rejects = [
    ['cost unknown field', { ...base, cost: { input: 1, output: 2, extra: 3 } }],
    ['images not boolean', { ...base, images: 'yes' }],
    ['images null', { ...base, images: null }],
    ['webSearch not boolean', { ...base, webSearch: 1 }],
    ['structuredOutput not boolean', { ...base, structuredOutput: 'true' }],
    ['contextWindow above u32', { ...base, contextWindow: 0x100000000 }],
    ['maxTokens above u32', { ...base, maxTokens: 0x100000000 }],
    ['endpoint not a string', { ...base, endpoint: 123 }],
    ['pricing null', { ...base, pricing: null }],
    ['thinkingLevelMap null', { ...base, thinkingLevelMap: null }],
  ];
  for (const [label, model] of rejects) assert.ok(checkModel(model).length > 0, label);
  const accepts = [
    ['structuredOutput null', { ...base, structuredOutput: null }],
    ['images boolean', { ...base, images: true }],
    ['webSearch boolean', { ...base, webSearch: false }],
    ['cost cache fields', { ...base, cost: { input: 1, output: 2, cacheRead: 0.5, cacheWrite: 1.5 } }],
    ['max u32', { ...base, contextWindow: 0xffffffff, maxTokens: 0xfffffffe }],
  ];
  for (const [label, model] of accepts) assert.deepEqual(checkModel(model), [], label);
});

test('checkModel mirrors Rust Cost: cacheWrite5m/1h optional, cacheRead/cacheWrite reject null', () => {
  const accepts = [
    ['cacheWrite5m', { ...base, cost: { input: 1, output: 2, cacheWrite5m: 0.5 } }],
    ['cacheWrite1h', { ...base, cost: { input: 1, output: 2, cacheWrite1h: 1.5 } }],
    ['all six cost fields', { ...base, cost: { input: 1, output: 2, cacheRead: 0.1, cacheWrite: 0.2, cacheWrite5m: 0.3, cacheWrite1h: 0.4 } }],
    ['cacheWrite5m null', { ...base, cost: { input: 1, output: 2, cacheWrite5m: null } }],
    ['free with zero 5m/1h', { ...base, pricing: 'free', cost: { input: 0, output: 0, cacheWrite5m: 0, cacheWrite1h: 0 } }],
  ];
  for (const [label, model] of accepts) assert.deepEqual(checkModel(model), [], label);
  const rejects = [
    ['cacheRead null', { ...base, cost: { input: 1, output: 2, cacheRead: null } }],
    ['cacheWrite null', { ...base, cost: { input: 1, output: 2, cacheWrite: null } }],
    ['cacheWrite5m negative', { ...base, cost: { input: 1, output: 2, cacheWrite5m: -1 } }],
    ['cacheWrite1h string', { ...base, cost: { input: 1, output: 2, cacheWrite1h: '1' } }],
    ['free non-zero cacheWrite5m', { ...base, pricing: 'free', cost: { input: 0, output: 0, cacheWrite5m: 1 } }],
    ['free non-zero cacheWrite1h', { ...base, pricing: 'free', cost: { input: 0, output: 0, cacheWrite1h: 1 } }],
  ];
  for (const [label, model] of rejects) assert.ok(checkModel(model).length > 0, label);
});

test('checkModel enforces context window, pricing and thinking level shapes', () => {
  assert.ok(kinds({ ...base, maxTokens: 98304 }).includes('address'));
  assert.ok(kinds({ ...base, contextWindow: 0 }).includes('address'));
  assert.ok(kinds({ ...base, pricing: 'free' }).includes('address'));
  assert.deepEqual(checkModel({ ...base, pricing: 'free', cost: { input: 0, output: 0 } }), []);
  assert.ok(kinds({ ...base, thinkingLevelMap: { huge: 'x' } }).includes('address'));
  assert.deepEqual(checkModel({ ...base, thinkingLevelMap: { high: 'max', off: null } }), []);
  assert.ok(kinds({ ...base, nope: true }).includes('address'));
});

test('canPlan follows structuredOutput, defaulting to the OpenAI chat protocol', () => {
  assert.equal(canPlan({ api: OPENAI }), true);
  assert.equal(canPlan({ api: MESSAGES }), false);
  assert.equal(canPlan({ api: MESSAGES, structuredOutput: true }), true);
  assert.equal(canPlan({ api: OPENAI, structuredOutput: false }), false);
});

test('catalogProblems and readCatalog report malformed catalogs', () => {
  assert.deepEqual(catalogProblems(JSON.stringify([base])), []);
  assert.deepEqual(catalogProblems('not json'), ['MODEL_CATALOG 不是有效的 JSON']);
  assert.deepEqual(catalogProblems('{}'), ['MODEL_CATALOG 必须是 JSON 数组']);
  const duplicate = catalogProblems(JSON.stringify([base, base]));
  assert.ok(duplicate.some((line) => line.includes('模型 id 重复：sky-chat')));
  assert.equal(readCatalog(JSON.stringify([base])).length, 1);
  assert.deepEqual(readCatalog(''), []);
  assert.equal(readCatalog('not json'), null);
});

test('upsertModel replaces an existing id and appends a new one', () => {
  const replaced = JSON.parse(upsertModel(JSON.stringify([base]), { ...base, name: 'Sky Chat 2' }));
  assert.equal(replaced.length, 1);
  assert.equal(replaced[0].name, 'Sky Chat 2');
  const added = JSON.parse(upsertModel(JSON.stringify([base]), { ...base, id: 'second' }));
  assert.deepEqual(added.map((model) => model.id), ['sky-chat', 'second']);
  assert.throws(() => upsertModel('[]', { ...base, endpoint: 'http://api.example.com/v1' }), /https/);
  assert.throws(() => upsertModel('not json', base), /MODEL_CATALOG 不是有效的 JSON/);
});

test('secretNameFor derives a MODEL_KEY_ name without collisions', () => {
  assert.equal(secretNameFor('planner-1'), 'MODEL_KEY_PLANNER_1');
  assert.equal(secretNameFor(''), 'MODEL_KEY_MODEL');
  assert.equal(secretNameFor('planner-1', new Set(['MODEL_KEY_PLANNER_1'])), 'MODEL_KEY_PLANNER_1_2');
  assert.ok(secretNameFor('x'.repeat(200)).length <= 100);
  assert.ok(safeLabel('ok', 2));
  assert.equal(safeLabel(' x', 2), false);
});
