import {request} from './console-api.js';
import {dataTable, dateRange, showState} from './console-components.js';
import {count, dollars, failure, summary, time} from './console-data-page.js';

const state = document.getElementById('state');
const results = document.getElementById('results');
const detail = document.getElementById('detail');
const latency = document.getElementById('latency');
const more = document.getElementById('more');
const day = 86_400_000;
const calendar = value => new Date(value).toISOString().slice(0,10);
let from = calendar(Date.now()-6*day);
let to = calendar(Date.now());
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
  client_disconnected:'客户端中途断开，可能只接收到部分内容。',
  unfinished:'服务未保存结束记录。'
};

function duration(value) { return value == null ? '—' : `${count(value)} ms`; }
function rowView(row) {
  const link = document.createElement('a');
  link.textContent = row.id.slice(0,10) + '…';
  link.href = '/requests?' + new URLSearchParams({id:row.id});
  link.addEventListener('click', event => {
    if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    history.replaceState(null,'',link.href);
    search.value = row.id;
    void openDetail(row.id);
  });
  return [
    link,time(row.startedAt),row.model,row.api,row.deviceId ?? '—',
    labels[row.finish] ?? '未知',duration(row.firstOutputMs),duration(row.elapsedMs)
  ];
}

function filters(cursor) {
  const values = {from: Date.parse(`${from}T00:00:00Z`), to: Date.parse(`${to}T00:00:00Z`) + day};
  for (const name of ['model','api','device','key','finish']) {
    const value = (/** @type {HTMLInputElement|HTMLSelectElement} */ (document.getElementById(name))).value.trim();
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
    if (rows.length) results.append(dataTable('请求列表',['编号','受理时间','模型','协议','设备','状态','首字','总耗时'],rows.map(rowView)));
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
      {label:'思考 token',value:count(row.reasoningTokens)},
      {label:'参考价估算',value:dollars(row.costMicros)}
    ]);
    detail.setAttribute('aria-busy','false');
    detail.replaceChildren(heading,explanation,block,timeline);
  } catch (error) {
    if (version === detailVersion) failure(detail,error,()=>void openDetail(id));
  }
}

document.getElementById('dates').append(dateRange(from,to,(start,end)=>{from=start;to=end;}));
document.getElementById('filters').addEventListener('submit', event => {
  event.preventDefault();
  const id = search.value.trim();
  if (id) {
    history.replaceState(null,'','/requests?' + new URLSearchParams({id}));
    void openDetail(id);
  } else {
    history.replaceState(null,'','/requests');
    detailVersion++;
    detail.replaceChildren();
    void list();
  }
});
more.addEventListener('click',()=> { if (next) void list(next); });
const pageQuery = new URLSearchParams(location.search);
const keyId=pageQuery.get('key');
if(keyId&&/^[0-9a-f-]{36}$/u.test(keyId)) (/** @type {HTMLInputElement} */(document.getElementById('key'))).value=keyId;
const id = pageQuery.get('id');
const finish = pageQuery.get('finish');
const finishInput = /** @type {HTMLSelectElement} */ (document.getElementById('finish'));
if (finish && [...finishInput.options].some(option=>option.value === finish)) finishInput.value=finish;
if (id && /^[A-Za-z0-9_-]{43}$/u.test(id)) { search.value=id; void openDetail(id); }
void list();
