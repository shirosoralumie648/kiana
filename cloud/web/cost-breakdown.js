// 请求明细的单价与分项费用计算。纯函数，不读 DOM，可在 Node 里单测。

/** @param {unknown} value */
function numberOrNull(value) {
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

/** @param {unknown} value */
function snapshotOf(value) {
  if (typeof value === 'string') {
    try { value = JSON.parse(value); } catch { return null; }
  }
  return value && typeof value === 'object' ? /** @type {Record<string, unknown>} */ (value) : null;
}

/**
 * 按受理时的价格快照和请求明细算分项费用。金额单位是微美元（1e-6 美元），
 * 与 row.costMicros 相同；缺失的值返回 null，由调用方显示为 —。
 * @param {Record<string, any>} row
 */
export function costBreakdown(row) {
  const snap = snapshotOf(row.priceSnapshot) ?? {};
  const price = (/** @type {string} */ name) => numberOrNull(snap[name]);
  const inputPrice = price('input');
  const outputPrice = price('output');
  const cacheReadPrice = price('cacheRead');
  const cacheWritePrice = price('cacheWrite');
  const cacheWrite5mPrice = price('cacheWrite5m');
  const cacheWrite1hPrice = price('cacheWrite1h');
  const searchPrice = price('searchCostPer1000');

  const inputTokens = numberOrNull(row.inputTokens);
  const cacheReadTokens = numberOrNull(row.cacheReadTokens);
  const cacheWriteTokens = numberOrNull(row.cacheWriteTokens);
  const cacheWrite5mTokens = numberOrNull(row.cacheWrite5mTokens);
  const cacheWrite1hTokens = numberOrNull(row.cacheWrite1hTokens);
  const outputTokens = numberOrNull(row.outputTokens);

  // 后端入账的 inputTokens 已经是未缓存输入，这里不再按协议扣缓存读/写。
  const billableInput = inputTokens;

  const write5m = cacheWriteTokens == null ? null : Math.min(cacheWrite5mTokens ?? 0, cacheWriteTokens);
  const write1h = cacheWriteTokens == null ? null : Math.min(cacheWrite1hTokens ?? 0, cacheWriteTokens - write5m);
  const writeRest = cacheWriteTokens == null ? null : cacheWriteTokens - write5m - write1h;

  const fee = (/** @type {number|null} */ tokens, /** @type {number|null} */ unit) =>
    tokens == null || unit == null ? null : tokens * unit;
  const cacheWriteFee = cacheWriteTokens == null || (cacheWritePrice == null && cacheWrite5mPrice == null && cacheWrite1hPrice == null) ? null
    : write5m * (cacheWrite5mPrice ?? cacheWritePrice ?? 0)
      + write1h * (cacheWrite1hPrice ?? cacheWritePrice ?? 0)
      + writeRest * (cacheWritePrice ?? 0);

  const searchUses = numberOrNull(row.searchUses);
  const searchFee = searchUses == null || searchPrice == null ? null : searchUses * searchPrice * 1000;

  return {
    priceVersion: row.priceVersion ?? null,
    prices: {input: inputPrice, output: outputPrice, cacheRead: cacheReadPrice, cacheWrite: cacheWritePrice,
      cacheWrite5m: cacheWrite5mPrice, cacheWrite1h: cacheWrite1hPrice, searchCostPer1000: searchPrice},
    tokens: {input: billableInput, cacheRead: cacheReadTokens, cacheWrite: cacheWriteTokens,
      cacheWrite5m: write5m, cacheWrite1h: write1h, output: outputTokens},
    fees: {input: fee(billableInput, inputPrice), cacheRead: fee(cacheReadTokens, cacheReadPrice),
      cacheWrite: cacheWriteFee, output: fee(outputTokens, outputPrice), search: searchFee},
    total: numberOrNull(row.costMicros),
    estimated: row.costEstimated === 1,
  };
}
