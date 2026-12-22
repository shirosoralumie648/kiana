import assert from 'node:assert/strict';
import { test } from 'node:test';
import { classify, sample, update } from '../status/worker.mjs';
import { probe, rollout } from '../scripts/rollout.mjs';

const ready = changes => ({dependencies:{d1:true, catalog:true, backups:true, relay:true, upstream:true, ...changes}});
test('status marks the affected component and retains a recovery when the origin went down', async () => {
  assert.deepEqual(classify(ready({backups:false})), {
    gateway:'operational', assistant:'operational', relay:'operational', backups:'unavailable',
  });
  assert.equal(classify(ready({upstream:false})).gateway, 'unavailable');
  assert.equal(classify(ready({d1:false})).assistant, 'unavailable');
  assert.equal(classify(ready({relay:false})).relay, 'unavailable');
  let saved;
  const env = {SERVICE_ORIGIN:'https://fixture.invalid', STATUS:{
    get:async () => saved, put:async (_key, value) => { saved = JSON.parse(value); },
  }};
  await sample(env, async () => Response.json(ready({})), 1000);
  await sample(env, async () => { throw Error('secret fixture payload'); }, 2000);
  assert.ok(Object.values(saved.current).every(state => state === 'unknown'));
  assert.ok(!JSON.stringify(saved).includes('secret'));
  await sample(env, async () => Response.json(ready({})), 3000);
  assert.equal(saved.history.filter(row => row.component === 'relay').length, 3);
  assert.equal(update(saved.history,saved.current,31 * 86400_000).history.length, 4);
});
const stable = '0'.repeat(8) + '-0000-0000-0000-' + '0'.repeat(12);
const candidate = '1' + stable.slice(1);
test('rollout verifies each stage and automatically returns to stable', async () => {
  const calls = [];
  const options = {
    stable, candidate,
    backup: async () => calls.push('backup'),
    pause: async () => {},
    allocate: async (_s, _c, percent) => calls.push(percent),
    verify: async percent => percent !== 25,
  };
  await assert.rejects(rollout(options), /release checks failed at 25%/);
  assert.deepEqual(calls, ['backup', 5, 25, 0]);
  calls.length = 0;
  await assert.rejects(rollout({...options, backup:async () => { throw Error('backup failed'); }}), /backup failed/);
  assert.deepEqual(calls, []);
  await rollout({...options, verify:async () => true});
  assert.deepEqual(calls, ['backup', 5, 25, 100]);
});

test('healthy baseline cannot substitute for observed candidate and upstream must be checked', async () => {
  const revision = 'a'.repeat(40);
  const origin = 'https://fixture.invalid';
  const good = await probe(origin, revision, async () => Response.json({ok:true, ...ready({})}), 4);
  assert.deepEqual(good, {good:true, observed:0});
  const bad = await probe(origin, revision, async () => Response.json({ok:true, ...ready({upstream:null})}), 4);
  assert.deepEqual(bad, {good:false, observed:0});
  const candidate = await probe(origin, revision, async () => Response.json(
    {ok:true, ...ready({})}, {headers:{'x-kiana-release':revision}}), 4);
  assert.deepEqual(candidate, {good:true, observed:4});
});

test('only regular static files from the PR are admitted into preview staging', async () => {
  const {previewAsset} = await import('../scripts/preview.mjs');
  assert.equal(previewAsset('cloud/web/index.html','100644'),true);
  for (const path of ['cloud/web/_worker.js','cloud/web/_redirects','cloud/web/tmp/../../worker.js',
    'cloud/web/sneaky/.well-known/secret.js','cloud/scripts/real.js','cloud/web/README.md']) {
    assert.equal(previewAsset(path,'100644'),false);
  }
  assert.equal(previewAsset('cloud/web/index.html','120000'),false);
});
