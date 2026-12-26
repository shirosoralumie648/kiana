import {ConsoleError, describe, loginHref, request} from './console-api.js';
import {dataTable, showState} from './console-components.js';
import {streamTrial} from './model-trial.js';

const id = key => document.getElementById(key);
const text = (zh,en) => document.documentElement.lang === 'en' ? en : zh;
const search = id('model-search'), ability = id('model-ability'), order = id('model-order');
const selected = new Set();
const latency = new Map();
const successes = new Map();
let models = [];
let trialModel;
let active;
let accountReady = false;
let ready = false;
const status = id('model-status');
const format = value => new Intl.NumberFormat(document.documentElement.lang).format(value);
const cash = value => new Intl.NumberFormat(document.documentElement.lang,
  {style:'currency',currency:'USD',maximumFractionDigits:6}).format(value);

function price(model) {
  if (model.pricing === 'free') return text('免费','Free');
  if (model.pricing === 'unlisted' || !Number.isFinite(model.cost?.input) || !Number.isFinite(model.cost?.output))
    return text('未提供价格','Price not listed');
  return cash(model.cost.input) + ' / ' + cash(model.cost.output) + text(' 每百万输入 / 输出 token',' per million input / output tokens');
}

function searchPrice(model) {
  if (model.webSearch !== true) return text('不支持','Not available');
  if (!Number.isFinite(model.searchCostPer1000)) return text('未提供搜索价格','Search price not listed');
  return text('能联网搜索','Web search available') + ' · '
    + cash(model.searchCostPer1000) + text(' / 1000 次搜索',' per 1000 searches');
}

function fieldLabels() {
  return [text('协议','Protocol'),text('上下文 / 输出上限','Context / output limit'),
    text('推理档位','Reasoning levels'),text('价格','Pricing'),
    text('联网搜索','Web search'),
    text('近期成功率 / 首字 P50','Recent success / first output P50'),text('管家规划','Assistant planning')];
}

function fields(model) {
  const unknown = text('未知','Unknown');
  const totals = successes.get(model.id);
  const sample = latency.get(model.id)?.p50;
  return [model.api,format(model.contextWindow)+' / '+format(model.maxTokens),
    Object.keys(model.thinkingLevelMap ?? {}).join(', ') || '—',price(model),searchPrice(model),
    (totals?.requests ? format(Math.round(100 * totals.succeeded / totals.requests)) + '%' : unknown)
      +' / '+(Number.isFinite(sample) ? format(sample)+' ms' : unknown),
    model.structuredOutput === true ? text('支持','Available') : text('未配置结构化输出','Structured output unconfigured')];
}

function card(model) {
  const tile = document.createElement('article');
  tile.className = 'console-card';
  const title = document.createElement('h2');
  title.textContent = model.name;
  const name = document.createElement('code');
  name.textContent = model.id;
  const details = document.createElement('dl');
  fields(model).forEach((value,index) => {
    const key = document.createElement('dt'), row = document.createElement('dd');
    key.textContent = fieldLabels()[index];
    row.textContent = value;
    details.append(key,row);
  });
  const select = document.createElement('button');
  select.type = 'button';
  const checked = selected.has(model.id);
  select.textContent = checked ? text('取消比较','Remove from comparison') : text('加入比较','Compare');
  select.setAttribute('aria-pressed',String(checked));
  select.disabled = !checked && selected.size >= 3;
  select.addEventListener('click',() => {
    if (checked) selected.delete(model.id); else selected.add(model.id);
    render();
    id('model-compare').querySelector('h2').tabIndex = -1;
    id('model-compare').querySelector('h2').focus();
  });
  const trial = document.createElement('button');
  trial.type='button';
  trial.textContent=text('试用','Try model');
  trial.disabled = !accountReady;
  trial.addEventListener('click',() => {
    if (active) return;
    trialModel=model;
    id('model-trial').hidden=false;
    id('trial-title').textContent=text('试用 ','Try ') + model.name;
    const searchBox=id('trial-search');
    searchBox.checked=false;
    searchBox.disabled=model.webSearch!==true;
    id('trial-search-row').hidden=model.webSearch!==true;
    id('trial-output').textContent='';
    id('trial-sources').replaceChildren();
    id('trial-sources-wrap').hidden=true;
    id('trial-prompt').focus();
  });
  const copy = document.createElement('button');
  copy.type='button';
  copy.textContent=text('复制终端配置示例','Copy terminal setup');
  copy.addEventListener('click',async () => {
    try {
      await navigator.clipboard.writeText('kiana login --device-code\nkiana --provider kiana --model ' + model.id);
      showState(status,'ready',text('已复制。','Copied.'));
    } catch { showState(status,'error',text('无法访问剪贴板。','Clipboard unavailable.')); }
  });
  tile.append(title,name,details,select,trial,copy);
  return tile;
}

function render() {
  for (const [key,zh,en] of [
    ['models-title','模型','Models'], ['search-title','搜索','Search'],['ability-title','能力','Capability'],
    ['order-title','排序','Sort'],['compare-title','比较模型','Compare models'],['trial-title','在线试用','Model trial'],
    ['trial-label','输入一句话','Enter a sentence'],['trial-search-label','联网搜索','Web search'],
    ['trial-sources-title','搜索出处','Search sources'],
    ['trial-submit','发送','Run trial'],['trial-stop','停止','Stop'],
    ['trial-policy','试用消耗账号额度。内容不保存到 Kiana 请求日志或管家记录。开启联网搜索时，搜索词会发给该模型服务商，Kiana 只记录搜索次数和费用。',
      'A trial uses your account quota. Trial content is not saved in Kiana request logs or Assistant history. With web search on, search terms are sent to the model provider; Kiana records only the number of searches and their cost.']
  ]) id(key).textContent = text(zh,en);
  [text('全部','All'),text('图片','Images'),text('推理','Reasoning'),text('管家规划','Assistant planning'),text('能联网搜索','Web search')]
    .forEach((label,index) => {ability.options[index].textContent = label;});
  [text('名称','Name'),text('输入价格从低到高','Input price, low to high')]
    .forEach((label,index) => {order.options[index].textContent = label;});
  const term = search.value.toLocaleLowerCase();
  const found = models.filter(model => (model.id+' '+model.name).toLocaleLowerCase().includes(term)
    && (!ability.value || (ability.value === 'image' ? model.input?.includes('image')
      : ability.value === 'planner' ? model.structuredOutput === true
      : ability.value === 'search' ? model.webSearch === true : model.reasoning)));
  const inputCost = model => model.pricing === 'unlisted' ? Infinity : model.cost?.input ?? Infinity;
  found.sort((left,right) => (order.value === 'low' ? inputCost(left) - inputCost(right) : 0)
    || left.name.localeCompare(right.name,document.documentElement.lang));
  id('model-cards').replaceChildren(...found.map(card));
  if (ready && models.length && !found.length) {
    const empty = document.createElement('p');
    empty.textContent=text('没有符合筛选的模型。','No models match the filters.');
    id('model-cards').append(empty);
  }
  const rows = models.filter(model => selected.has(model.id));
  id('model-compare').hidden = !rows.length;
  if (rows.length) {
    id('comparison').replaceChildren(dataTable(text('已选模型','Selected models'),
      [text('能力','Capability'),...rows.map(model => model.name)],
      fieldLabels().map((label,index) => [label,...rows.map(model => fields(model)[index])])));
  }
}

async function load() {
  showState(status,'loading');
  try {
    const catalog = await request('/api/models/providers/kiana');
    models = Array.isArray(catalog.models) ? catalog.models : [];
    ready = true;
    if (!models.length) {
      showState(status,'empty',text('这个服务尚未配置托管模型。可在终端用 /model 添加自有渠道。',
        'Hosted models are not configured. Use /model in the terminal to add your own provider.'));
      return;
    }
    try {
      await request('/api/auth/status');
      accountReady=true;
      const results = await Promise.allSettled([request('/api/requests'), request('/api/usage/history')]);
      if (results[0].status === 'fulfilled') {
        for (const row of results[0].value.latency ?? []) latency.set(row.model,row);
      }
      if (results[1].status === 'fulfilled') {
        for (const row of results[1].value.rows ?? []) {
          const totals = successes.get(row.model) ?? {requests:0,succeeded:0};
          totals.requests += row.requests;
          totals.succeeded += row.succeeded;
          successes.set(row.model,totals);
        }
      }
      status.replaceChildren();
    } catch (error) {
      if (error.status !== 401) throw error;
      showState(status,'expired',text('登录后可以试用并查看个人统计。','Sign in to try models and view your statistics.'));
      const link = document.createElement('a');
      link.href=loginHref();
      link.textContent=text('登录','Sign in');
      status.append(link);
    }
  } catch (error) {
    showState(status,error.code === 'offline' ? 'offline' : 'error',describe(error),load);
  } finally { render(); }
}

id('trial-form').addEventListener('submit',async event => {
  event.preventDefault();
  if (active || !trialModel) return;
  const model = trialModel;
  const input = id('trial-prompt').value.trim();
  if (!input) return;
  const controller = new AbortController();
  active = controller;
  const useSearch = model.webSearch === true && id('trial-search').checked;
  const start = performance.now();
  const timeout = setTimeout(() => controller.abort(),useSearch ? 600000 : 30000);
  const out = id('trial-output'), status = id('trial-status');
  const sources = id('trial-sources');
  const seenSources = new Set();
  out.textContent='';
  sources.replaceChildren();
  id('trial-sources-wrap').hidden=true;
  status.textContent=text('连接模型…','Connecting to model…');
  id('trial-submit').disabled=true;
  id('trial-stop').hidden=false;
  let first=null, tokensIn=null,tokensOut=null;
  try {
    await streamTrial(model,input,controller.signal,row => {
      if (row.text) {
        first ??= Math.round(performance.now()-start);
        out.append(document.createTextNode(row.text));
      }
      tokensIn = row.input ?? tokensIn;
      tokensOut = row.output ?? tokensOut;
      for (const item of row.sources ?? []) {
        if (seenSources.has(item.url)) continue;
        seenSources.add(item.url);
        const entry = document.createElement('li');
        const link = document.createElement('a');
        link.href=item.url;
        link.target='_blank';
        link.rel='noopener noreferrer';
        link.textContent=item.title || item.url;
        entry.append(link);
        sources.append(entry);
      }
      id('trial-sources-wrap').hidden = !seenSources.size;
    },useSearch);
    const estimated = tokensIn != null && tokensOut != null && model.pricing !== 'unlisted'
      ? cash((tokensIn*model.cost.input+tokensOut*model.cost.output)/1e6) : text('未知','Unknown');
    status.textContent = text('首字 ','First output ') + (first == null ? '—' : format(first)+' ms')
      +' · '+(tokensIn ?? '—')+'/'+(tokensOut ?? '—')+' token · '+text('估算 ','Estimate ')+estimated;
  } catch (error) {
    const reset = error.quota?.resetAt;
    status.textContent = controller.signal.aborted ? text('试用已停止。','Trial stopped.')
      : error.status === 429 && !error.message?.includes('搜索') ? text('额度已用完。','Quota reached.') + (reset ? ' '+new Date(reset).toLocaleString(document.documentElement.lang) : '')
      : error.message && error.status ? error.message
      : describe(new ConsoleError('unavailable',error.status));
  } finally {
    clearTimeout(timeout);
    active = null;
    id('trial-submit').disabled=false;
    id('trial-stop').hidden=true;
  }
});
id('trial-stop').addEventListener('click',() => active?.abort());
window.addEventListener('pagehide',() => {
  active?.abort();
  id('trial-prompt').value='';
  id('trial-output').replaceChildren();
  id('trial-sources').replaceChildren();
  id('trial-sources-wrap').hidden=true;
});
const viewParams = new URLSearchParams(location.search);
search.value = viewParams.get('q') ?? '';
ability.value = viewParams.get('capability') ?? '';
order.value = viewParams.get('sort') ?? '';
for (const el of [search,ability,order]) el.addEventListener('input',() => {
  const url = new URL(location.href);
  for (const [key,value] of [['q',search.value],['capability',ability.value],['sort',order.value]]) {
    if (value) url.searchParams.set(key,value); else url.searchParams.delete(key);
  }
  history.replaceState(null,'',url);
  render();
});
document.addEventListener('console-preferences',render);
render();
load();
