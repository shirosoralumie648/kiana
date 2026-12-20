// Built after the ordinary cloud suite. No origin is passed to either child
// process; both login paths must use the compiled-in loopback origin.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { startCloud } from './fixture.mjs';
import { terminal } from './terminal.mjs';

test(
  'an installer with a packaged account origin can log in without shell configuration',
  { timeout: 130000 },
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
      const device = await cli.login(cloud, user, plain);
      const listing = JSON.parse(await cli.call(['devices', 'list', '--json']));
      assert.ok(listing.devices.some((row) => row.id === device.id));
    }
  },
);
