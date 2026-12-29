import {count, dollars} from './console-data-page.js';

export function searchValue(key, row) {
  const fee = key === 'searchCostMicros';
  const missing = fee ? row.unknownSearchCost : row.unknownSearch;
  const unverified = fee ? row.unverifiedSearchCost : 0;
  const value = fee ? dollars(row[key]) : `${count(row[key])} 次`;
  if (!missing && !unverified) return value;
  if (!unverified && missing === row.requests) return '未知';
  if (unverified && row[key] === 0 && missing + unverified >= row.requests) return '未知';
  return fee ? `已知 ${value}` : `已知 ${value}，另有 ${count(missing)} 条未知`;
}
