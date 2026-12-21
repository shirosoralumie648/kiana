// The fixture writes only to the same disposable local R2 used by startCloud.
import assert from 'node:assert/strict';
import { createHash, sign } from 'node:crypto';
import { root } from '../scripts/wrangler.mjs';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { join } from 'node:path';

export const catalogRoot = '/api/models/catalog/';
const hash = (raw) => createHash('sha256').update(raw).digest('hex');

export async function put(cloud, file, raw) {
  // Leave the event loop free to drain keep-alive sockets between uploads.
  const wrangler = join(root, 'node_modules', 'wrangler', 'bin', 'wrangler.js');
  const child = spawn(process.execPath, [wrangler, 'r2', 'object', 'put',
    'kiana-model-catalog/catalog/v1/' + file, '--local', '--persist-to', cloud.state,
    '--config', cloud.config, '--pipe'], {
    cwd: root, timeout: 90000, stdio: ['pipe', 'ignore', 'ignore'],
    env: {PATH: process.env.PATH, HOME: cloud.state, WRANGLER_SEND_METRICS: 'false',
      CLOUDFLARE_LOAD_DEV_VARS_FROM_DOT_ENV: 'false'},
  });
  const stopped = once(child, 'close');
  child.stdin.end(raw);
  const [code] = await stopped;
  assert.equal(code, 0, 'Could not write the local R2 fixture');
}

export async function publishCatalog(cloud, key, version, window) {
  const reference = await cloud.send('/api/models/providers/deepseek?types=chat');
  assert.equal(reference.status, 200);
  const rows = (await reference.json()).models;
  const legacy = JSON.stringify([{ ...rows[0], contextWindow: window }]);
  const model = {contextWindow: window, maxTokens: 4096, reasoning: true, input: ['text'],
    cost: {input: 1.1, output: 3, cacheRead: 0.1, cacheWrite: 0}};
  const fields = ['contextWindow', 'maxTokens', 'reasoning', 'input',
    'cost.input', 'cost.output', 'cost.cacheRead', 'cost.cacheWrite'];
  model.sources = Object.fromEntries(fields.map(field => [field, {source: 'official', updatedAt: version}]));
  const data = JSON.stringify({schema: 1, version, providers: {deepseek: {'catalog-fixture': model}}});
  const name = hash(data) + '.json';
  const payload = JSON.stringify({kind: 'kiana.model-catalog.v1', schema: 1, version,
    sha256: hash(data), bytes: Buffer.byteLength(data), legacy: {deepseek: hash(legacy)}});
  const manifest = JSON.stringify({payload, signature: sign(null, Buffer.from(payload), key).toString('hex')});
  await put(cloud, name, data);
  await put(cloud, hash(legacy) + '.json', legacy);
  await put(cloud, 'manifest.json', manifest);
  return {manifest, name, data};
}
