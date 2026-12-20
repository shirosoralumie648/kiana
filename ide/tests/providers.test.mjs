import test from 'node:test';
import assert from 'node:assert/strict';
import { providerPatch, providerId, modelPatch, publicCatalog } from '../extension/out/providers.js';
import { lock } from '../scripts/fork.mjs';

const input = {
  name: 'Test',
  baseUrl: 'https://example.test/v1',
  api: 'openai-completions',
  discover: true,
  auth: 'key',
  secret: 'fixture-key',
};
test('only literal credentials or explicit env references, never command substitutions', () => {
  assert.equal(providerPatch(input).apiKey, input.secret);
  assert.deepEqual(providerPatch({ ...input, auth: 'env', secret: 'TEST_ENV' }).auth, {
    kind: 'env',
    var: 'TEST_ENV',
  });
  for (const secret of ['!echo hello', ' !anything', '$USER', 'a\nb', ''])
    assert.throws(() => providerPatch({ ...input, secret }));
  for (const id of ['..', './a', '../active', 'providers/discover', 'evil?token=x', '__proto__'])
    assert.throws(() => providerId(id));
  for (const baseUrl of [
    'https://user:pw@example.test',
    'https://example.test/?key=x',
    'file:///etc/passwd',
  ])
    assert.throws(() => providerPatch({ ...input, baseUrl }));
});
test('a new URL cannot implicitly forward the old key, a label edit leaves the stored endpoint and key alone', () => {
  const form = { ...input, auth: 'keep', secret: '' };
  assert.throws(() => providerPatch({ ...form, baseUrl: 'https://other.test/' }, input));
  assert.deepEqual(providerPatch(form, input), { api: input.api, name: input.name, discoverModels: true });
});
test('catalog projection drops unrelated models, secrets, extra bodies and authorization headers', () => {
  const data = {
    providers: [{ ...input, id: 'test', apiKey: input.secret, headers: { auth: input.secret } }],
    models: [
      { provider: 'test', id: 'one', modelType: 'chat', extraBody: { token: input.secret } },
      { provider: 'other', id: 'private', modelType: 'chat' },
    ],
  };
  const result = publicCatalog(data, 'test');
  assert.deepEqual(
    result.models.map((m) => m.id),
    ['one'],
  );
  assert(!JSON.stringify(result).includes(input.secret));
});
test('per-model changes retain discovery and update only touched fields', () => {
  const model = {
    id: 'a/b',
    api: 'openai-responses',
    contextWindow: 64000,
    maxOutputTokens: 1024,
    reasoning: true,
    displayName: 'Sample',
  };
  const form = { ...model, model: model.id, label: model.displayName, maxOutputTokens: 2048 };
  assert.deepEqual(modelPatch(form, model), { models: { 'a/b': { maxOutputTokens: 2048 } } });
  assert.equal(modelPatch(form).models['a/b'].mode, 'define');
  assert.throws(() => modelPatch({ ...form, contextWindow: -1 }));
  assert.throws(() => modelPatch({ ...form, maxOutputTokens: 1.5 }));
});
test('all four installations pin their platform and the original workbench bytes', () => {
  assert.deepEqual(Object.keys(lock.distribution.platforms).sort(), [
    'darwin-arm64',
    'darwin-x64',
    'linux-x64',
    'win32-x64',
  ]);
  for (const pin of Object.values(lock.distribution.platforms)) {
    assert.match(pin.sha256, /^[a-f0-9]{64}$/);
    assert.match(pin.workbenchSha256, /^[a-f0-9]{64}$/);
    assert(pin.asset.includes(lock.distribution.tag));
  }
});
