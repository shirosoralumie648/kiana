import {request} from './console-api.js';
import {barChart, dataTable, dateRange, showState} from './console-components.js';
import {count, dollars, failure, summary, time} from './console-data-page.js';
import {showQuotas} from './usage-quota.js';
import {searchValue} from './usage-search.js';
import {day, usagePeriod} from './usage-period.js';

const period = /** @type {HTMLSelectElement} */ (document.getElementById('period'));
const comparisonMode = /** @type {HTMLSelectElement} */ (document.getElementById('comparison-mode'));
const timezone = /** @type {HTMLSelectElement} */ (document.getElementById('timezone'));
const dimension = /** @type {HTMLSelectElement} */ (document.getElementById('dimension'));
const dates = document.getElementById('dates');
const state = document.getElementById('state');
const stats = document.getElementById('summary');
const comparison = document.getElementById('comparison');
const trend = document.getElementById('trend');
const table = document.getElementById('table');
const download = /** @type {HTMLAnchorElement} */ (document.getElementById('download'));
const breakdown = document.getElementById('breakdown');
const protocols = document.getElementById('protocols');
const date = value => new Date(value).toISOString().slice(0,10);
let custom = [date(Date.now()-29*day), date(Date.now())];
let snapshot;
let inFlight;

dates.append(dateRange(custom[0],custom[1], (from, to) => { custom = [from,to]; void load(); }));
period.addEventListener('change', () => { dates.hidden = period.value !== 'custom'; void load(); });
comparisonMode.addEventListener('change', () => { void load(); });
timezone.addEventListener('change', () => { if (snapshot) draw(snapshot); });
dimension.addEventListener('change', () => { if (snapshot) draw(snapshot); });
document.getElementById('filters').addEventListener('submit', event => { event.preventDefault(); void load(); });

const fields = [
  ['requests','请求'],['succeeded','成功'],['inputTokens','非缓存输入'],['outputTokens','输出'],
  ['cacheReadTokens','缓存读取'],['cacheWriteTokens','缓存写入'],['reasoningTokens','思考'],
  ['costMicros','已知费用估算'],['unknownCost','费用未知'],
  ['searchUses','搜索次数'],['searchCostMicros','搜索费估算'],['unknownSearch','搜索次数未知']
];

function groupRows(rows, field) {
  const groups = new Map();
  for (const row of rows) {
    const key = row[field] || '未归因';
    const item = groups.get(key) ?? Object.fromEntries([...fields.map(([name]) => name), 'unknownSearchCost', 'unverifiedSearchCost'].map(name => [name,0]));
    for (const name of Object.keys(item)) item[name] += row[name] ?? 0;
    groups.set(key,item);
  }
  return [...groups.entries()];
}

function draw(data) {
  const current = data.totals, previous = data.previous;
  const utc = timezone.value === 'utc';
  const ratio = current.requests ? `${(100*current.succeeded/current.requests).toFixed(1)}%` : '—';
  const unknown = current.requests ? `${(100*current.unknownCost/current.requests).toFixed(1)}%` : '—';
  const cost = current.unknownCost === current.requests && current.requests ? null : current.costMicros;
  summary(stats,'本期概览',[
    {label:'请求数',value:count(current.requests)},
    {label:'成功率',value:ratio},
    {label:'输入 / 输出 token',value:`${count(current.inputTokens)} / ${count(current.outputTokens)}`},
    {label:'已知费用估算',value:dollars(cost)},
    {label:'费用未知占比',value:unknown},
    {label:'每日额度重置',value:time(data.resetAt,true)}
  ]);
  const metrics = fields.map(([key,label]) => {
    const render = (n, total) => key === 'costMicros' ? dollars(total.requests && total.requests === total.unknownCost ? null : n)
      : key === 'searchCostMicros' || key === 'searchUses' ? searchValue(key,total) : count(n);
    return [label,render(current[key],current),render(previous[key],previous)];
  });
  const info = document.createElement('p');
  const ranges = data.period;
  info.textContent = `本期 ${time(ranges.current.from,true)} 至 ${time(ranges.current.to,true)}；上一期 ${time(ranges.comparison.from,true)} 至 ${time(ranges.comparison.to,true)}（均含起点、不含终点）。${ranges.active || ranges.current.to === ranges.asOf ? `今天截至 ${time(ranges.asOf,true)}。` : ''}${ranges.notice === '按相同时刻比较。' ? '上一期按相同时刻截取' : ranges.comparison.to > ranges.asOf ? '上一期尚未结束' : '上一期完整'}。${ranges.notice}`;
  comparison.replaceChildren(info,dataTable('与上一周期比较',['指标','本期','上一期'],metrics));
  const series = groupRows(data.rows,'day').map(([key,value]) => ({label:time(Number(key),utc),value:value.requests}));
  trend.replaceChildren();
  if (series.length) {
    const chart = barChart('按天请求趋势',series);
    chart.tabIndex = 0;
    trend.append(chart);
  }
  const protocolTitles = {
    'openai-completions':'Chat Completions','openai-responses':'Responses',
    'anthropic-messages':'Messages','google-generative-ai':'Gemini',legacy:'旧记录'
  };
  const protocolRows = groupRows(data.rows,'api');
  breakdown.hidden = !protocolRows.length;
  protocols.replaceChildren(...protocolRows.map(([name,row]) => {
    const item = document.createElement('div');
    const term = document.createElement('dt');
    const description = document.createElement('dd');
    term.textContent = protocolTitles[name] ?? String(name);
    description.textContent = `${count(row.requests)} 次 · ${count(row.succeeded)} 成功`;
    item.append(term,description);
    return item;
  }));
  const view = groupRows(data.rows,dimension.value).map(([key,row]) => [
    dimension.value === 'day' ? time(Number(key),utc) : String(key),
    ...fields.map(([name]) => name === 'costMicros' ? dollars(row.unknownCost === row.requests ? null : row[name])
      : name === 'searchCostMicros' || name === 'searchUses' ? searchValue(name,row) : count(row[name]))
  ]);
  table.replaceChildren();
  if (view.length) table.append(dataTable('用量分布',['分组', ...fields.map(([,label])=>label)],view));
}

async function load() {
  inFlight?.abort();
  const controller = new AbortController();
  inFlight = controller;
  const selected = usagePeriod(period.value,custom,Date.now(),comparisonMode.value);
  const query = selected.current;
  download.hidden = true;
  showState(state,'loading');
  try {
    const [data,today] = await Promise.all([
      request('/api/usage/history',{query,signal:controller.signal}),
      request('/api/usage',{signal:controller.signal})
    ]);
    if (controller.signal.aborted) return;
    if (selected.comparison.to !== query.from) {
      const previous = await request('/api/usage/history',{query:selected.comparison,signal:controller.signal});
      if (controller.signal.aborted) return;
      data.previous = previous.totals;
    }
    data.period = selected;
    snapshot = data;
    document.getElementById('requests').textContent = String(today.today.requests);
    document.getElementById('limit').textContent = String(today.limit);
    document.getElementById('reset').textContent = `重置 ${time(today.resetAt,true)}`;
    document.getElementById('stats').hidden = false;
    showState(state,data.rows.length ? 'ready' : 'empty',data.rows.length
      ? '历史数据按 UTC 日期汇总。切换时区只改变日期和时间的显示。'
      : '此时间范围没有托管模型用量。');
    draw(data);
    void showQuotas(document.getElementById('quota'));
    download.href = '/api/usage/export?' + new URLSearchParams(Object.entries(query).map(([key,value])=>[key,String(value)]));
    download.hidden = false;
  } catch (error) {
    if (controller.signal.aborted) return;
    snapshot = undefined;
    breakdown.hidden = true;
    document.getElementById('stats').hidden = true;
    document.getElementById('quota').replaceChildren();
    for (const node of [stats,comparison,trend,table]) node.replaceChildren();
    failure(state,error,load);
  }
}
void load();
