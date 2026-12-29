export const day = 86_400_000;

/** @param {string} period @param {string[]} custom @param {number} now @param {string} mode */
export function usagePeriod(period, custom, now, mode) {
  const midnight = Math.floor(now / day) * day;
  const base = period === '1' ? {from:now-day,to:now} : period === 'custom'
    ? {from:Date.parse(`${custom[0]}T00:00:00Z`),to:Date.parse(`${custom[1]}T00:00:00Z`)+day}
    : {from:midnight-(Number(period)-1)*day,to:midnight+day};
  const active = base.from < now && now < base.to;
  let current = base;
  let comparison;
  let notice = '';
  if (active && mode === 'aligned') {
    const previousFrom = base.from - (base.to-base.from);
    const previousTo = previousFrom + now-base.from;
    // Keep a full day of margin against clock skew and the 31-day receipt cutoff.
    if (previousTo % day && previousTo < now-30*day) {
      mode = 'complete';
      notice = '上一期的部分日期明细可能已清理，已改为完整日期比较。';
    } else {
      current = {from:base.from,to:now};
      comparison = {from:previousFrom,to:previousTo};
      notice = '按相同时刻比较。';
    }
  }
  if (active && mode === 'complete') {
    const from = period !== 'custom' && period !== '1' ? midnight-Number(period)*day : base.from;
    if (from < midnight) {
      current = {from,to:midnight};
      notice += '只比较已经结束的 UTC 整日。';
    } else {
      notice += '所选范围没有完整日期，仍显示原周期。';
    }
  }
  comparison ??= {from:current.from-(current.to-current.from),to:current.from};
  return {current,comparison,notice,active:current.from < now && current.to>now, asOf:now};
}
