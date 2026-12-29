// Node-side mirror of the cloud/src/catalog.rs Model validation rules. Shared
// by deploy:setup and doctor so both reject the same shapes before any
// Cloudflare write or upstream probe. This module never sees secret values.

export const OPENAI = 'openai-completions';
export const MESSAGES = 'anthropic-messages';
export const RESPONSES = 'openai-responses';
export const GEMINI = 'google-generative-ai';

export const MODEL_APIS = [
  { value: OPENAI, label: 'OpenAI Chat Completions' },
  { value: MESSAGES, label: 'Anthropic Messages' },
  { value: RESPONSES, label: 'OpenAI Responses' },
  { value: GEMINI, label: 'Google Gemini' },
];

const CONTROL = /[\p{Cc}\u202a-\u202e\u2066-\u2069]/u;
const LEVELS = new Set(['off', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max']);
const COST_FIELDS = new Set(['input', 'output', 'cacheRead', 'cacheWrite', 'cacheWrite5m', 'cacheWrite1h']);
const MODEL_FIELDS = new Set([
  'id',
  'name',
  'api',
  'contextWindow',
  'maxTokens',
  'thinkingLevelMap',
  'images',
  'structuredOutput',
  'webSearch',
  'searchCostPer1000',
  'cost',
  'pricing',
  'endpoint',
  'secret',
]);

export function safeLabel(value, max) {
  return (
    typeof value === 'string' &&
    value.length > 0 &&
    value.trim() === value &&
    [...value].length <= max &&
    !CONTROL.test(value)
  );
}

export function validGeminiId(id) {
  return (
    typeof id === 'string' &&
    id !== '' &&
    id !== '.' &&
    id !== '..' &&
    Buffer.byteLength(id) <= 180 &&
    /^[A-Za-z0-9._-]+$/.test(id)
  );
}

export function canPlan(model) {
  return model?.structuredOutput ?? model?.api === OPENAI;
}

function loopbackHost(hostname) {
  return hostname === '[::1]' || /^127(?:\.\d{1,3}){3}$/.test(hostname);
}

function finite(value) {
  return typeof value === 'number' && Number.isFinite(value);
}

// Returns [{kind, message}] where kind is address, secret or api.
export function checkModel(model, { local = false } = {}) {
  if (!model || typeof model !== 'object' || Array.isArray(model)) {
    return [{ kind: 'address', message: '模型必须是 JSON 对象' }];
  }
  const issues = [];
  const add = (kind, message) => issues.push({ kind, message });
  for (const key of Object.keys(model))
    if (!MODEL_FIELDS.has(key)) add('address', '未知字段 ' + key);
  const { id, name, api, contextWindow, maxTokens, cost, endpoint, secret } = model;
  let url;
  if (typeof endpoint !== 'string') add('address', 'endpoint 必须是字符串');
  else {
    try {
      url = new URL(endpoint);
    } catch {
      add('address', 'endpoint 不是有效的 URL');
    }
  }
  if (url) {
    if (!(url.protocol === 'https:' || (local && url.protocol === 'http:' && loopbackHost(url.hostname))))
      add('address', 'endpoint 必须是 https 地址' + (local ? '（本地部署可用 http 回环）' : ''));
    if (endpoint.includes('?') || endpoint.includes('#'))
      add('address', 'endpoint 不能带查询参数或片段');
    if (url.username !== '' || url.password !== '') add('address', 'endpoint 不能带用户名或密码');
    if (!url.hostname) add('address', 'endpoint 缺少主机名');
  }
  if (
    typeof secret !== 'string' ||
    !secret.startsWith('MODEL_KEY_') ||
    secret.length <= 10 ||
    secret.length > 100 ||
    !/^[A-Z0-9_]+$/.test(secret)
  )
    add('secret', 'secret 名必须以 MODEL_KEY_ 开头，长度 11..=100，只含大写字母、数字、下划线');
  if (typeof id !== 'string' || !safeLabel(id, 180) || !/^[A-Za-z0-9._:/-]+$/.test(id))
    add('address', 'id 只能含字母数字和 ._:/-，长度 1..=180');
  if (!safeLabel(name, 120)) add('address', 'name 不能为空、不能有首尾空白，最长 120 字符');
  if (!MODEL_APIS.some((entry) => entry.value === api))
    add('api', 'api 必须是四种托管协议之一：' + MODEL_APIS.map((entry) => entry.value).join(' / '));
  if (api === GEMINI) {
    if (!validGeminiId(id)) add('api', 'Gemini 模型 id 只允许字母数字和 ._-');
    const path = url ? url.pathname : '';
    const at = path.lastIndexOf('/models/');
    const tail = at >= 0 ? path.slice(at + '/models/'.length) : undefined;
    const tailId = tail?.endsWith(':generateContent') ? tail.slice(0, -':generateContent'.length) : undefined;
    if (
      typeof endpoint !== 'string' ||
      !endpoint.endsWith(':generateContent') ||
      !tailId ||
      !validGeminiId(tailId)
    )
      add('api', 'Gemini endpoint 必须以 /models/<id>:generateContent 结尾');
  }
  if (model.images !== undefined && typeof model.images !== 'boolean')
    add('address', 'images 必须是布尔值');
  if (model.webSearch !== undefined && typeof model.webSearch !== 'boolean')
    add('address', 'webSearch 必须是布尔值');
  if (model.structuredOutput !== undefined && model.structuredOutput !== null && typeof model.structuredOutput !== 'boolean')
    add('address', 'structuredOutput 必须是布尔值');
  const pricing = model.pricing === undefined ? 'published' : model.pricing;
  if (!['published', 'unlisted', 'free'].includes(pricing)) add('address', 'pricing 只能是 published / unlisted / free');
  if (!cost || typeof cost !== 'object' || Array.isArray(cost))
    add('address', '缺少 cost（input、output 数字）');
  else {
    for (const key of Object.keys(cost))
      if (!COST_FIELDS.has(key)) add('address', 'cost 的未知字段 ' + key);
    const read = cost.cacheRead === undefined ? 0 : cost.cacheRead;
    const write = cost.cacheWrite === undefined ? 0 : cost.cacheWrite;
    const optional = [cost.cacheWrite5m, cost.cacheWrite1h].filter((value) => value != null);
    const numbers = [cost.input, cost.output, read, write, ...optional];
    if (!numbers.every((value) => finite(value) && value >= 0))
      add('address', 'cost 的 input/output/cacheRead/cacheWrite/cacheWrite5m/cacheWrite1h 必须是非负有限数字');
    if (pricing === 'free' && !numbers.every((value) => value === 0))
      add('address', 'pricing: free 时所有价格必须为 0');
  }
  if (model.searchCostPer1000 != null && !(finite(model.searchCostPer1000) && model.searchCostPer1000 >= 0))
    add('address', 'searchCostPer1000 必须是非负有限数字');
  if (pricing === 'free' && model.searchCostPer1000 != null && model.searchCostPer1000 !== 0)
    add('address', 'pricing: free 时 searchCostPer1000 必须为 0');
  if (!Number.isInteger(contextWindow) || contextWindow <= 0 || contextWindow > 0xffffffff)
    add('address', 'contextWindow 必须是 1..=4294967295 的整数');
  if (!Number.isInteger(maxTokens) || maxTokens <= 0 || maxTokens > 0xffffffff)
    add('address', 'maxTokens 必须是 1..=4294967295 的整数');
  if (Number.isInteger(contextWindow) && Number.isInteger(maxTokens) && maxTokens >= contextWindow)
    add('address', 'maxTokens 必须小于 contextWindow');
  if (model.thinkingLevelMap !== undefined) {
    if (model.thinkingLevelMap === null || typeof model.thinkingLevelMap !== 'object' || Array.isArray(model.thinkingLevelMap))
      add('address', 'thinkingLevelMap 必须是对象');
    else
      for (const [level, value] of Object.entries(model.thinkingLevelMap))
        if (!LEVELS.has(level) || (value != null && !safeLabel(value, 32)))
          add('address', 'thinkingLevelMap 的档位或值不合法：' + level);
  }
  return issues;
}

// Validates a whole MODEL_CATALOG text. Returns a list of problem strings.
export function catalogProblems(text, { local = false } = {}) {
  let list;
  try {
    list = JSON.parse(text);
  } catch {
    return ['MODEL_CATALOG 不是有效的 JSON'];
  }
  if (!Array.isArray(list)) return ['MODEL_CATALOG 必须是 JSON 数组'];
  const problems = [];
  if (list.length > 128) problems.push('MODEL_CATALOG 最多 128 个模型');
  const seen = new Set();
  list.forEach((model, index) => {
    const id = model && typeof model === 'object' ? model.id : '';
    if (seen.has(id)) problems.push('模型 id 重复：' + id);
    seen.add(id);
    for (const issue of checkModel(model, { local }))
      problems.push((id || '第 ' + (index + 1) + ' 个模型') + '：' + issue.message);
  });
  return problems;
}

export function readCatalog(text, { local = false } = {}) {
  if (text == null || text === '') return [];
  if (catalogProblems(text, { local }).length) return null;
  return JSON.parse(text);
}

// Replace an existing model with the same id, otherwise append.
export function upsertModel(text, model, { local = false } = {}) {
  let list;
  if (text == null || text === '') list = [];
  else {
    try {
      list = JSON.parse(text);
    } catch {
      throw new Error('MODEL_CATALOG 不是有效的 JSON');
    }
  }
  if (!Array.isArray(list)) throw new Error('MODEL_CATALOG 必须是 JSON 数组');
  const index = list.findIndex((entry) => entry?.id === model.id);
  if (index >= 0) list[index] = model;
  else list.push(model);
  const problems = catalogProblems(JSON.stringify(list), { local });
  if (problems.length) throw new Error(problems.join('；'));
  return JSON.stringify(list);
}

// MODEL_KEY_<ID> upper-case, non-alnum collapsed to _. Stays 11..=100 bytes and
// never collides with an existing secret name.
export function secretNameFor(id, taken = new Set()) {
  let base = 'MODEL_KEY_' + String(id ?? '').toUpperCase().replace(/[^A-Z0-9]+/g, '_').replace(/^_+|_+$/g, '');
  if (base.length <= 10) base = 'MODEL_KEY_MODEL';
  base = base.slice(0, 100);
  let name = base;
  for (let n = 2; taken.has(name); n++) name = base.slice(0, 100 - String(n).length - 1) + '_' + n;
  return name;
}
