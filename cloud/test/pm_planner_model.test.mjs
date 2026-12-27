import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';

const source=readFileSync(new URL('../src/service/relay/pm.rs',import.meta.url),'utf8');
const start=source.indexOf('pub(super) async fn pm_request');
const end=source.indexOf('async fn send_job',start);
const pmRequest=source.slice(start,end);

test('pm_request applies with the planner model the Worker already resolved',()=>{
  assert.ok(start>=0&&end>start,'pm_request 和 send_job 应该还在 relay/pm.rs');
  assert.match(
    pmRequest,
    /let desk = self\.load\(\)\.await\?;\s*\n\s*let model = self\.planner_model\(&desk\)\.await;/,
  );
  assert.match(pmRequest,/core::apply_advised_with_model\(/);
  assert.equal(pmRequest.includes('default_planner_model'),false);
});

test('an explicit planner choice only counts while the model is still usable',()=>{
  const from=source.indexOf('async fn planner_model');
  const to=source.indexOf('pub(super) async fn snapshot_with_planner',from);
  const body=source.slice(from,to);
  assert.ok(from>=0&&to>from);
  assert.match(body,/return self\.usable_planner_model\(id\)\.await;/);
  assert.match(body,/if desk\.preferences\.model_disabled \{\s*\n\s*return None;/);
});
