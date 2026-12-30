import {request} from './console-api.js';
import {dataTable, dateRange, showState} from './console-components.js';
import {count, day, dollars, failure, recentRequestDays, summary, time, utcDay, utcRange} from './console-data-page.js';
import {costBreakdown} from './cost-breakdown.js';

const state = document.getElementById('state');
const results = document.getElementById('results');
const detail = document.getElementById('detail');
const latency = document.getElementById('latency');
const more = document.getElementById('more');
const fields = ['model','api','device','key','finish','status'];
const field = name => /** @type {HTMLInputElement|HTMLSelectElement} */ (document.getElementById(name));
// Keep the applied filters separate from edits. Pagination and detail links
// belong to the list already on screen, even while another query is typed.
let applied = new URLSearchParams();
let next;
let rows = [];
let pending;
let detailVersion = 0;
const search = /** @type {HTMLInputElement} */ (document.getElementById('request-id'));

const labels = {
  completed:'完成', upstream_error:'上游错误', client_disconnected:'客户端断开',
  timeout:'超时', rejected:'未受理', unfinished:'未完成', pending:'处理中',
};
const reasons = {
  api_key_denied:'密钥没有此模型的权限，或密钥已失效。',
  api_key_limit:'该密钥今日的请求上限已用完。',
  daily_limit:'已用完今日托管额度。可等待 UTC 零点重置或使用自有渠道。',
  five_hour:'5 小时额度已用完。可查看用量页的恢复时间或使用自有渠道。',
  weekly:'本周额度已用完。可查看用量页的恢复时间或使用自有渠道。',
  monthly:'本月额度已用完。可查看用量页的恢复时间或使用自有渠道。',
  upstream_auth:'上游拒绝认证。请联系服务维护者。',
  upstream_rate_limit:'上游限流。请稍后再试。',
  upstream_request:'上游拒绝请求。请核对模型支持的参数。',
  upstream_timeout:'上游超时。可稍后重试或选用另一模型。',
  upstream_server:'上游服务错误。请稍后再试。',
  upstream_response:'上游响应格式与接口不符。请联系服务维护者。',
  upstream_connection:'未能建立上游连接。',
  upstream_interrupted:'上游传输中断。',
  upstream_stream_error:'上游在流中报告错误。',
  web_search_unavailable:'这个模型不能联网搜索。',
  web_search_disabled:'管理员或账号已停用联网搜索。',
  web_search_not_allowed:'这个接口密钥没有允许联网搜索。',
  web_search_tool_denied:'请求包含联网搜索清单以外的工具。',
  client_disconnected:'客户端中途断开，可能只接收到部分内容。',
  unfinished:'服务未保存结束记录。'
};

function duration(value) { return value == null ? '—' : `${count(value)} ms`; }
function unitPrice(value, unit) { return value == null ? '—' : `$${value} / ${unit}`; }
function costFee(value) { return value == null ? '—' : dollars(value); }
function costTotal(row, cost) {
  if (cost.total == null) return row.searchRequested ? '未知' : '—';
  return cost.estimated ? `${dollars(cost.total)}（估算）` : dollars(cost.total);
}
function cacheWriteFeeText(cost) {
  const total = cost.tokens.cacheWrite;
  if (total == null) return '—';
  const write5m = cost.tokens.cacheWrite5m ?? 0;
  const write1h = cost.tokens.cacheWrite1h ?? 0;
  const rest = total - write5m - write1h;
  /** @type {string[]} */
  const parts = [];
  if (write5m > 0) parts.push(`${count(write5m)} × ${unitPrice(cost.prices.cacheWrite5m ?? cost.prices.cacheWrite,'百万 token')}`);
  if (write1h > 0) parts.push(`${count(write1h)} × ${unitPrice(cost.prices.cacheWrite1h ?? cost.prices.cacheWrite,'百万 token')}`);
  if (rest > 0 || parts.length === 0) parts.push(`${count(rest)} × ${unitPrice(cost.prices.cacheWrite,'百万 token')}`);
  return `${parts.join(' + ')} = ${costFee(cost.fees.cacheWrite)}`;
}
function searchFeeText(row, cost) {
  if (row.searchRequested && row.searchUses == null) return '次数未知';
  if (row.searchRequested && cost.prices.searchCostPer1000 == null) return `${count(row.searchUses)} 次 · 缺少搜索单价`;
  if (cost.fees.search == null) return '—';
  return `${count(row.searchUses)} 次 × ${unitPrice(cost.prices.searchCostPer1000,'千次')} = ${costFee(cost.fees.search)}`;
}
function costBlock(row) {
  const cost = costBreakdown(row);
  const block = document.createElement('div');
  summary(block,'价格与计算过程',[
    {label:'价格版本',value:cost.priceVersion ?? '—'},
    {label:'输入单价',value:unitPrice(cost.prices.input,'百万 token')},
    {label:'缓存读取单价',value:unitPrice(cost.prices.cacheRead,'百万 token')},
    {label:'缓存写入单价',value:unitPrice(cost.prices.cacheWrite,'百万 token')},
    {label:'缓存写入 5 分钟单价',value:unitPrice(cost.prices.cacheWrite5m,'百万 token')},
    {label:'缓存写入 1 小时单价',value:unitPrice(cost.prices.cacheWrite1h,'百万 token')},
    {label:'搜索单价',value:unitPrice(cost.prices.searchCostPer1000,'千次')},
    {label:'未缓存输入费',value:`${count(cost.tokens.input)} × ${unitPrice(cost.prices.input,'百万 token')} = ${costFee(cost.fees.input)}`},
    {label:'缓存读取费',value:`${count(cost.tokens.cacheRead)} × ${unitPrice(cost.prices.cacheRead,'百万 token')} = ${costFee(cost.fees.cacheRead)}`},
    {label:'缓存写入费',value:cacheWriteFeeText(cost)},
    {label:'输出费（含思考）',value:`${count(cost.tokens.output)} × ${unitPrice(cost.prices.output,'百万 token')} = ${costFee(cost.fees.output)}`},
    {label:'搜索费',value:searchFeeText(row, cost)},
    {label:'合计（含搜索费）',value:costTotal(row, cost)},
    {label:'费用估算',value:cost.total == null ? '—' : cost.estimated ? '是（按已收到内容估算）' : '否'}
  ]);
  return block;
}
function rowView(row) {
  const link = document.createElement('a');
  link.textContent = row.id.slice(0,10) + '…';
  const query = new URLSearchParams(applied);
  query.set('id',row.id);
  link.href = '/requests?' + query;
  link.addEventListener('click', event => {
    if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    history.pushState(null,'',link.href);
    search.value = row.id;
    void openDetail(row.id);
  });
  const searches = !row.searchRequested ? '—'
    : row.searchUses == null ? '次数未知' : `${count(row.searchUses)} 次`;
  return [
    link,time(row.startedAt),row.model,row.api,row.deviceId ?? '—',
    labels[row.finish] ?? '未知',duration(row.firstOutputMs),duration(row.elapsedMs),searches
  ];
}

function filters(cursor) {
  const values = utcRange(applied.get('from'),applied.get('to'));
  for (const name of fields) {
    const value = applied.get(name);
    if (value) values[name] = value;
  }
  if (cursor) values.cursor = cursor;
  return values;
}

async function list(cursor) {
  pending?.abort();
  const controller = new AbortController();
  pending = controller;
  more.hidden = true;
  showState(state,'loading');
  try {
    const data = await request('/api/requests',{query:filters(cursor),signal:controller.signal});
    if (controller.signal.aborted) return;
    rows = cursor ? rows.concat(data.rows) : data.rows;
    next = data.nextCursor;
    more.hidden = !next;
    showState(state,rows.length ? 'ready' : 'empty',rows.length ? `已加载 ${rows.length} 条记录。` : '所选条件下没有请求。');
    results.replaceChildren();
    if (rows.length) results.append(dataTable('请求列表',['编号','受理时间','模型','协议','设备','状态','首字','总耗时','联网搜索'],rows.map(rowView)));
    latency.replaceChildren();
    if (data.latency.length) latency.append(dataTable(
      data.latencySampled ? '首字延迟和输出速度（最近最多 2,000 个样本）' : '首字延迟和输出速度',
      ['模型','样本','p50','p95','平均输出 token/秒'],data.latency.map(item => [
        item.model,count(item.samples),item.samples >= 5 ? duration(item.p50) : '样本不足',
        item.samples >= 5 ? duration(item.p95) : '样本不足',item.outputPerSecond == null ? '—' : item.outputPerSecond.toFixed(1)
      ])
    ));
  } catch (error) {
    if (!controller.signal.aborted) failure(state,error,()=>void list(cursor));
  }
}

async function openDetail(id) {
  const version = ++detailVersion;
  showState(detail,'loading');
  detail.focus();
  try {
    const row = await request(`/api/requests/${encodeURIComponent(id)}`);
    if (version !== detailVersion) return;
    const heading = document.createElement('h2');
    heading.textContent = '请求明细';
    const explanation = document.createElement('p');
    explanation.textContent = reasons[row.errorClass] ?? '';
    const timeline = document.createElement('ol');
    for (const [label, offset] of [['受理',0],['首字或响应首块',row.firstOutputMs],['结束',row.elapsedMs]]) {
      const entry = document.createElement('li');
      entry.textContent = `${label} · ${offset == null ? '无记录' : time(row.startedAt + offset)}`;
      timeline.append(entry);
    }
    const block = document.createElement('div');
    summary(block,'请求指标',[
      {label:'请求编号',value:row.id},{label:'模型 / 协议',value:`${row.model} / ${row.api}`},
      {label:'密钥编号',value:row.apiKeyId??'—'},
      {label:'来源 / 设备',value:`${row.source} / ${row.deviceId ?? '—'}`},
      {label:'状态',value:`${labels[row.finish] ?? '未知'} · ${row.status || '无状态码'}`},
      {label:'流式',value:row.streamed == null ? '—' : row.streamed ? '是' : '否'},
      {label:'输入 / 输出 token',value:`${count(row.inputTokens)} / ${count(row.outputTokens)}`},
      {label:'缓存读 / 写 token',value:`${count(row.cacheReadTokens)} / ${count(row.cacheWriteTokens)}`},
      {label:'缓存写 5 分钟 / 1 小时 token',value:`${count(row.cacheWrite5mTokens)} / ${count(row.cacheWrite1hTokens)}`},
      {label:'思考 token',value:count(row.reasoningTokens)},
      {label:'联网搜索',value:row.searchRequested ? '已请求' : '未请求'},
      {label:'搜索次数',value:!row.searchRequested ? '0' : row.searchUses == null ? '未知' : count(row.searchUses)},
      {label:'搜索费',value:dollars(row.searchCostMicros)}
    ]);
    detail.setAttribute('aria-busy','false');
    detail.replaceChildren(heading,explanation,block,costBlock(row),timeline);
  } catch (error) {
    if (version === detailVersion) failure(detail,error,()=>void openDetail(id));
  }
}


function restore() {
  const query = new URLSearchParams(location.search);
  const validDay = value => /^\d{4}-\d{2}-\d{2}$/u.test(value)
    && Number.isFinite(Date.parse(value)) && utcDay(value) === value;
  let from = query.get('from');
  let to = query.get('to');
  if (!validDay(from) || !validDay(to) || to < from || to > utcDay(Date.now())
    || Date.parse(to)-Date.parse(from) >= 31*day) {
    ({from,to} = recentRequestDays());
  }
  applied = new URLSearchParams({from,to});
  document.getElementById('dates').replaceChildren(dateRange(from,to,()=>{}));
  const [start,end] = document.querySelectorAll('#dates input');
  for (const input of [start,end]) {
    input.setAttribute('required','');
    input.setAttribute('max', utcDay(Date.now()));
  }
  for (const name of fields) {
    const input = field(name);
    const value = (query.get(name) ?? '').trim();
    input.value = '';
    if (value && value.length <= 180 && !/[\u0000-\u001f]/u.test(value)) {
      input.value = value;
      if ((input instanceof HTMLInputElement && value.length > input.maxLength) || !input.validity.valid) input.value = '';
      if (input.value) applied.set(name,input.value);
    }
  }
  detailVersion++;
  detail.replaceChildren();
  detail.removeAttribute('aria-busy');
  results.replaceChildren();
  latency.replaceChildren();
  const id = query.get('id');
  search.value = id && /^[A-Za-z0-9_-]{43}$/u.test(id) ? id : '';
  if (search.value) void openDetail(search.value);
  void list();
}

document.getElementById('filters').addEventListener('submit', event => {
  event.preventDefault();
  const [start,end] = /** @type {NodeListOf<HTMLInputElement>} */ (document.querySelectorAll('#dates input'));
  if (start.value > end.value || Date.parse(end.value)-Date.parse(start.value) >= 31*day) {
    showState(state,'error','起始日期应早于或等于结束日期，最多查询 31 天。');
    return;
  }
  const query = new URLSearchParams({from:start.value,to:end.value});
  for (const name of fields) {
    const value = field(name).value.trim();
    if (value) query.set(name,value);
  }
  if (search.value.trim()) query.set('id',search.value.trim());
  if (query.toString() !== location.search.slice(1)) history.pushState(null,'','/requests?' + query);
  restore();
});
more.addEventListener('click',()=> { if (next) void list(next); });
window.addEventListener('popstate',restore);
restore();
