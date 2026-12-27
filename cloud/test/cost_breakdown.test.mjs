import assert from 'node:assert/strict';
import {test} from 'node:test';
import {costBreakdown} from '../web/cost-breakdown.js';

const snapshot = {input: 3, output: 15, cacheRead: 0.3, cacheWrite: 3.75};

test('openai 的 inputTokens 已是未缓存输入，分项费用按快照单价算', () => {
  const cost = costBreakdown({
    api: 'openai-completions', inputTokens: 5000, cacheReadTokens: 15000, cacheWriteTokens: 0,
    outputTokens: 2000, costMicros: 49500, priceSnapshot: JSON.stringify(snapshot),
  });
  assert.equal(cost.tokens.input, 5000);
  assert.equal(cost.fees.input, 15000);
  assert.equal(cost.fees.cacheRead, 4500);
  assert.equal(cost.fees.output, 30000);
  assert.equal(cost.fees.cacheWrite, 0);
  assert.equal(cost.fees.input + cost.fees.cacheRead + cost.fees.output, cost.total);
  assert.equal(cost.estimated, false);
});

test('SLOW_FIRST 真实形状：分项和与 costMicros 只差舍入的 1 微美元以内', () => {
  const cost = costBreakdown({
    api: 'openai-completions', inputTokens: 7, cacheReadTokens: 4, outputTokens: 5,
    costMicros: 26, priceSnapshot: JSON.stringify({input: 1.2, output: 3.5, cacheRead: 0, cacheWrite: 0}),
  });
  assert.equal(cost.tokens.input, 7);
  assert.equal(cost.fees.input, 7 * 1.2);
  assert.equal(cost.fees.cacheRead, 0);
  assert.equal(cost.fees.output, 5 * 3.5);
  assert.ok(Math.abs(cost.fees.input + cost.fees.cacheRead + cost.fees.output - cost.total) <= 1);
  assert.equal(cost.total, 26);
});

test('anthropic messages 的输入数不扣缓存，缓存写按 5 分钟 / 1 小时分桶计价', () => {
  const cost = costBreakdown({
    api: 'anthropic-messages', inputTokens: 100, cacheReadTokens: 0, cacheWriteTokens: 5,
    cacheWrite5mTokens: 2, cacheWrite1hTokens: 3, outputTokens: 0,
    priceSnapshot: {input: 1, output: 5, cacheRead: 0.1, cacheWrite: 1, cacheWrite5m: 2, cacheWrite1h: 3},
  });
  assert.equal(cost.tokens.input, 100);
  assert.equal(cost.fees.cacheWrite, 2 * 2 + 3 * 3);
  assert.equal(cost.tokens.cacheWrite5m, 2);
  assert.equal(cost.tokens.cacheWrite1h, 3);
  assert.equal(cost.prices.cacheWrite5m, 2);
  assert.equal(cost.prices.cacheWrite1h, 3);
});

test('cacheWrite5m/1h token 返回截断到 cacheWriteTokens 之后的值', () => {
  const cost = costBreakdown({
    api: 'anthropic-messages', inputTokens: 10, cacheWriteTokens: 5, cacheWrite5mTokens: 9, cacheWrite1hTokens: 9,
    priceSnapshot: snapshot,
  });
  assert.equal(cost.tokens.cacheWrite5m, 5);
  assert.equal(cost.tokens.cacheWrite1h, 0);
});

test('token 列为 null 时费用是 null，不当 0', () => {
  const cost = costBreakdown({priceSnapshot: snapshot, cacheReadTokens: null, cacheWriteTokens: null, outputTokens: null});
  assert.equal(cost.tokens.cacheRead, null);
  assert.equal(cost.tokens.cacheWrite, null);
  assert.equal(cost.fees.input, null);
  assert.equal(cost.fees.cacheRead, null);
  assert.equal(cost.fees.cacheWrite, null);
  assert.equal(cost.fees.output, null);
});

test('旧快照没有 5 分钟 / 1 小时单价时缓存写全部按 cacheWrite 计价', () => {
  const cost = costBreakdown({
    api: 'anthropic-messages', inputTokens: 10, cacheWriteTokens: 4, cacheWrite5mTokens: 2, cacheWrite1hTokens: 0,
    priceSnapshot: snapshot,
  });
  assert.equal(cost.prices.cacheWrite5m, null);
  assert.equal(cost.fees.cacheWrite, 4 * 3.75);
});

test('搜索费按千次单价乘次数，未知次数不给 0', () => {
  const known = costBreakdown({searchUses: 2, priceSnapshot: {...snapshot, searchCostPer1000: 10}});
  assert.equal(known.fees.search, 20000);
  const unknown = costBreakdown({searchUses: null, priceSnapshot: {...snapshot, searchCostPer1000: 10}});
  assert.equal(unknown.fees.search, null);
});

test('没有价格快照时各分项是 null，估算标记照原样带出', () => {
  const cost = costBreakdown({inputTokens: 10, outputTokens: 2, costMicros: 63, costEstimated: 1});
  assert.equal(cost.prices.input, null);
  assert.equal(cost.fees.input, null);
  assert.equal(cost.total, 63);
  assert.equal(cost.estimated, true);
  assert.equal(costBreakdown({costEstimated: 0}).estimated, false);
});

test('priceVersion 原样带出', () => {
  assert.equal(costBreakdown({priceVersion: 'abc123'}).priceVersion, 'abc123');
  assert.equal(costBreakdown({}).priceVersion, null);
});
