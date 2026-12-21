// Run the JS side of the cross-language fixtures against the reviewed source.
// Keep both the provider order and the list of samples independent of the Rust
// generator. Deletions require a deliberate fixture edit by the reviewer.
import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';

const root = new URL('../../crates/kiana-ai/', import.meta.url);
const fixtures = 'tests/fixtures/core-foundation/';
const parse = path => JSON.parse(readFileSync(new URL(path, root), 'utf8'));
const manifest = parse('data/.manifest.json');
const order = parse(fixtures + 'catalog_order.json');
const samples = parse(fixtures + 'model_samples.json');
const generatedAt = Date.parse(manifest.generatedAt);
assert.ok(Number.isSafeInteger(generatedAt) && generatedAt > 0);
assert.deepEqual(order.providers.map(({ id }) => id + '.json').sort(), Object.keys(manifest.files).sort());
const tables = { chat: 'models', image: 'imageModels', classifier: 'classifierModels' };
const expected = new Map();
const providers = order.providers.map(({ id, apis, ...previous }) => {
  const rows = Object.values(parse('data/' + id + '.json')).flatMap(group => Object.values(group));
  const provider = { id, apis };
  for (const [type, table] of Object.entries(tables)) {
    const entries = Object.fromEntries(rows.filter(row => row.type === type).map(row => [row.id, row]));
    provider[type] = Object.keys(entries);
    for (const old of previous[type]) {
      assert.ok(Object.hasOwn(entries, old), 'Missing ' + id + '/' + old);
    }
    for (const [key, row] of Object.entries(entries)) {
      expected.set(table + ':' + id + '/' + key, JSON.stringify(row));
    }
  }
  return provider;
});
const serialized = Object.fromEntries(Object.keys(samples).map(label => {
  assert.ok(expected.has(label), 'Missing sample ' + label);
  return [label, expected.get(label)];
}));
for (const [name, next] of Object.entries({
  catalog_order: { generatedAt, providers }, model_samples: serialized,
})) {
  const path = fixtures + name + '.json';
  if (process.argv[2] === '--write') {
    writeFileSync(new URL(path, root), JSON.stringify(next, null, 1) + '\n');
  } else {
    assert.deepEqual(parse(path), next, 'Stale catalog fixture ' + path);
  }
}
console.log('Catalog references verified for', providers.length, 'providers and', expected.size, 'models');
