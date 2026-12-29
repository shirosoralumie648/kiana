import {test} from 'node:test';
import assert from 'node:assert/strict';
import {searchValue} from '../web/usage-search.js';

globalThis.document = {documentElement:{lang:'zh-CN'}};
const row = (requests, uses, fee, missingUses, missingFee, unverified = 0) => ({
  requests, searchUses:uses, searchCostMicros:fee, unknownSearch:missingUses,
  unknownSearchCost:missingFee, unverifiedSearchCost:unverified
});
test('搜索次数和费用分别区分未知、已知小计和精确零', () => {
  const timeout = row(1,0,0,1,1);
  assert.equal(searchValue('searchUses', timeout), '未知');
  assert.equal(searchValue('searchCostMicros', timeout), '未知');
  const zero = row(1,0,0,0,0);
  assert.equal(searchValue('searchUses', zero), '0 次');
  assert.equal(searchValue('searchCostMicros', zero), 'US$0.00');
  const mixed = row(2,1,10000,1,1);
  assert.equal(searchValue('searchUses', mixed), '已知 1 次，另有 1 条未知');
  assert.equal(searchValue('searchCostMicros', mixed), '已知 US$0.01');
  const noPrice = row(1,1,0,0,1);
  assert.equal(searchValue('searchUses', noPrice), '1 次');
  assert.equal(searchValue('searchCostMicros', noPrice), '未知');
  assert.equal(searchValue('searchCostMicros', row(1,1,0,0,0)), 'US$0.00');
  assert.equal(searchValue('searchCostMicros', row(1,1,10000,0,0)), 'US$0.01');
  assert.equal(searchValue('searchCostMicros', row(5,0,0,0,0,5)), '未知');
  assert.equal(searchValue('searchCostMicros', row(6,0,0,0,0,5)), '已知 US$0.00');
});
