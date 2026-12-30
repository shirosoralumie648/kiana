import {test} from 'node:test';
import assert from 'node:assert/strict';
import {day, usagePeriod} from '../web/usage-period.js';

const midnight = Date.parse('2026-12-29T00:00:00Z');
const custom = ['2026-12-01','2026-12-07'];
const hours = range => (range.to-range.from)/3_600_000;

test('日历周期显示真实范围，可按相同时刻或完整日比较', () => {
  for (const n of [7,30,90]) {
    const now = midnight+12*3_600_000;
    const original = usagePeriod(String(n),custom,now,'original');
    assert.equal(hours(original.current),n*24);
    assert.equal(hours(original.comparison),n*24);
    assert.equal(original.active,true);
    const aligned = usagePeriod(String(n),custom,now,'aligned');
    if (n < 90) {
      assert.equal(hours(aligned.current),(n-1)*24+12);
      assert.equal(hours(aligned.comparison),hours(aligned.current));
      assert.equal(aligned.comparison.from,original.comparison.from);
      assert.equal(aligned.active,false);
    } else {
      assert.equal(hours(aligned.current),90*24);
      assert.equal(hours(aligned.comparison),90*24);
      assert.match(aligned.notice,/明细可能已清理/);
    }
    const complete = usagePeriod(String(n),custom,now,'complete');
    assert.equal(hours(complete.current),n*24);
    assert.equal(complete.current.to,midnight);
    assert.equal(hours(complete.comparison),n*24);
  }
});

test('午夜、23 点、过去 24 小时及已结束自选区间', () => {
  for (const hour of [0,23]) {
    const now = midnight+hour*3_600_000;
    const aligned = usagePeriod('7',custom,now,'aligned');
    assert.equal(hours(aligned.current),144+hour);
    assert.equal(hours(aligned.comparison),144+hour);
  }
  const rolling = usagePeriod('1',custom,midnight+12*3_600_000,'aligned');
  assert.equal(hours(rolling.current),24);
  assert.equal(hours(rolling.comparison),24);
  const ended = usagePeriod('custom',custom,midnight+23*3_600_000,'aligned');
  assert.equal(hours(ended.current),7*24);
  assert.equal(hours(ended.comparison),7*24);
  assert.equal(ended.current.to,Date.parse('2026-12-08T00:00:00Z'));
});

test('选到仅今天时无完整日期，明确提示保留原范围', () => {
  const result = usagePeriod('custom',['2026-12-29','2026-12-29'],midnight+day/2,'complete');
  assert.equal(hours(result.current),24);
  assert.match(result.notice,/没有完整日期/);
  assert.equal(result.active,true);
});
