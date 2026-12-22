// Opt-in localhost workload using the same isolated Worker as integration tests.
import { test } from 'node:test';
import { performance } from 'node:perf_hooks';
import { startCloud } from './fixture.mjs';

test('1000 synthetic users log in and read the console identity', {timeout:360000}, async t => {
  const fixture = await startCloud(t);
  const users = 1000;
  const concurrency = 20;
  const durations = [];
  let errors = 0;
  let issued = 0;
  const started = performance.now();
  await Promise.all(Array.from({length:concurrency}, async () => {
    for (;;) {
      const index = issued++;
      if (index >= users) return;
      const at = performance.now();
      try {
        const user = await fixture.browser(10000 + index, '/overview');
        const response = await fixture.send('/api/auth/status', user);
        if (response.status !== 200 || !(await response.json()).accountId) errors++;
      } catch {
        errors++;
      }
      durations.push(performance.now() - at);
    }
  }));
  durations.sort((a,b) => a-b);
  console.log(JSON.stringify({
    users, concurrency, errors, elapsedMs:Math.round(performance.now()-started),
    p50:Math.round(durations[499]),p95:Math.round(durations[949]),p99:Math.round(durations[989]),
  }));
  if (errors) throw Error('synthetic login or identity request failed');
});
