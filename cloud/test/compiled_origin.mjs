// Built after the ordinary cloud suite. No origin is passed to either child
// process; both login paths must use the compiled-in loopback origin.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { execFile } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { join } from 'node:path';
import { publishCatalog, put } from './catalog_feed.mjs';
import { startCloud } from './fixture.mjs';
import { terminal } from './terminal.mjs';

test(
  'an installer with a packaged account origin can log in without shell configuration',
  { timeout: 300000 },
  async (t) => {
    const expected = process.env.KIANA_DEFAULT_CLOUD_ORIGIN;
    assert.match(expected, /^http:\/\/127\.0\.0\.1:\d+$/);
    const cloud = await startCloud(t, {}, Number(new URL(expected).port));
    assert.equal(cloud.origin, expected);
    const user = await cloud.browser();
    for (const plain of [true, false]) {
      const cli = terminal(t, cloud.origin, plain ? 'Kiana · ' + process.platform : 'Device code');
      delete cli.env.KIANA_API_BASE_URL;
      assert.ok(!Object.hasOwn(cli.env, 'KIANA_DEFAULT_CLOUD_ORIGIN'));
      const capabilities = JSON.parse(await cli.call(['doctor', '--cloud-capabilities']));
      assert.equal(capabilities.legacyInstall, false);
      assert.equal(capabilities.managedUpdates, false);
      assert.equal(capabilities.accountSecurity, true);
      const device = await cli.login(cloud, user, plain);
      const listing = JSON.parse(await cli.call(['devices', 'list', '--json']));
      assert.ok(listing.devices.some((row) => row.id === device.id));
    }
  },
);

test('packaged catalog origin and public key enrich an ID-only upstream in the CLI and TUI',
  { timeout: 1200000 }, async (t) => {
    const expected = process.env.KIANA_DEFAULT_CLOUD_ORIGIN;
    assert.match(expected, /^http:\/\/127\.0\.0\.1:\d+$/);
    const cloud = await startCloud(t, {}, Number(new URL(expected).port));
    assert.equal(cloud.origin, expected);
    const key = readFileSync(process.env.KIANA_CATALOG_TEST_PEM);
    // Each invocation gets a fresh account and provider profile. Only the
    // verified public cache survives, with its local refresh interval elapsed.
    const cache = join(cloud.state, 'verified-models');
    const check = (stage) => promisify(execFile)(
      'python3', ['-B', 'cloud/test/compiled_catalog.py', stage, cache],
      {
        cwd: fileURLToPath(new URL('../../', import.meta.url)), timeout: 90000,
        env: { PATH: process.env.PATH, PYTHONPATH: 'scripts', KIANA_TEST_BIN: process.env.KIANA_TEST_BIN },
      },
    );
    const version = Date.now() + 1000;
    await publishCatalog(cloud, key, version, 200000);
    await check('fresh');
    const update = await publishCatalog(cloud, key, version + 1000, 240000);
    await check('updated');
    const tampered = JSON.parse(update.manifest);
    tampered.signature = '00'.repeat(64);
    await put(cloud, 'manifest.json', JSON.stringify(tampered));
    await check('invalid-signature');
  });
