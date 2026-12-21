import assert from 'node:assert/strict';
import { generateKeyPairSync } from 'node:crypto';
import { test } from 'node:test';
import { startCloud } from './fixture.mjs';
import { catalogRoot, put, publishCatalog } from './catalog_feed.mjs';

test('R2 serves publication bytes, updates both client generations and rejects corrupted objects',
  {timeout: 300000}, async t => {
    const cloud = await startCloud(t);
    const {privateKey} = generateKeyPairSync('ed25519');
    const manifest = catalogRoot + 'manifest.json';
    assert.equal((await cloud.send(manifest)).status, 404);
    const version = Date.now() + 1000;
    const first = await publishCatalog(cloud, privateKey, version, 130000);
    const response = await cloud.send(manifest);
    assert.equal(response.status, 200);
    assert.equal(response.headers.get('cache-control'), 'no-cache');
    assert.equal(await response.text(), first.manifest);
    const headers = {'if-none-match': response.headers.get('etag')};
    assert.ok(headers['if-none-match']);
    assert.equal((await cloud.send(manifest, { headers })).status, 304);
    const object = await cloud.send(catalogRoot + first.name);
    assert.equal(object.headers.get('cache-control'), 'public, max-age=31536000, immutable');
    assert.equal(await object.text(), first.data);
    const second = await publishCatalog(cloud, privateKey, version + 1000, 140000);
    assert.equal(await (await cloud.send(manifest, { headers })).text(), second.manifest);
    assert.equal(await (await cloud.send(catalogRoot + first.name)).text(), first.data);
    const reference = await cloud.send('/api/models/providers/deepseek?types=chat');
    assert.equal((await reference.json()).models[0].contextWindow, 140000);
    assert.ok(Date.parse(reference.headers.get('last-modified')) >= version);
    assert.equal((await cloud.send(catalogRoot + 'backups/other.json')).status, 404);
    assert.equal((await cloud.send(catalogRoot + 'arbitrary.json')).status, 404);
    await put(cloud, second.name, '{}');
    const rejected = await cloud.send(catalogRoot + second.name);
    assert.equal(rejected.status, 503);
    assert.equal(rejected.headers.get('cache-control'), 'no-store');
  });
