// 模型目录价格的展示文案。纯函数，不读 DOM，可在 Node 里单测。

/** @param {unknown} value */
function finite(value) {
  return typeof value === 'number' && Number.isFinite(value);
}

/**
 * 模型列表“价格”一栏。缓存读/写和 5 分钟 / 1 小时单价只有目录里配置了才显示。
 * @param {{pricing?: string, cost?: Record<string, unknown>}} model
 * @param {(value: number) => string} cash
 * @param {(zh: string, en: string) => string} text
 */
export function priceText(model, cash, text) {
  if (model.pricing === 'free') return text('免费', 'Free');
  const cost = model.cost ?? {};
  if (model.pricing === 'unlisted' || !finite(cost.input) || !finite(cost.output))
    return text('未提供价格', 'Price not listed');
  const parts = [cash(/** @type {number} */ (cost.input)) + ' / ' + cash(/** @type {number} */ (cost.output))
    + text(' 每百万输入 / 输出 token', ' per million input / output tokens')];
  if (finite(cost.cacheRead))
    parts.push(text('缓存读取 ', 'Cache read ') + cash(/** @type {number} */ (cost.cacheRead))
      + text(' / 百万 token', ' / million tokens'));
  if (finite(cost.cacheWrite))
    parts.push(text('缓存写入 ', 'Cache write ') + cash(/** @type {number} */ (cost.cacheWrite))
      + text(' / 百万 token', ' / million tokens'));
  if (finite(cost.cacheWrite5m))
    parts.push(text('缓存写入 5 分钟 ', 'Cache write 5m ') + cash(/** @type {number} */ (cost.cacheWrite5m))
      + text(' / 百万 token', ' / million tokens'));
  if (finite(cost.cacheWrite1h))
    parts.push(text('缓存写入 1 小时 ', 'Cache write 1h ') + cash(/** @type {number} */ (cost.cacheWrite1h))
      + text(' / 百万 token', ' / million tokens'));
  return parts.join(' · ');
}
