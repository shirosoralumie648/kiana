const el = id => document.getElementById(id);
const formatter = new Intl.NumberFormat('zh-CN');
async function reload() {
  el('refresh').disabled = true;
  el('stats').hidden = el('login').hidden = true;
  try {
    const r = await fetch('/api/usage', {cache: 'no-store'});
    if (r.status === 401) {
      el('status').textContent = '登录后可查看整个账号的用量。';
      el('login').hidden = false;
      return;
    }
    if (!r.ok) throw new Error();
    const {today, limit, resetAt} = await r.json();
    const reset = new Date(resetAt).toLocaleString('zh-CN', {hour12: false});
    el('status').textContent = '按 UTC 日统计。下次重置时间为本地 ' + reset;
    for (const [field, value] of Object.entries({
      requests: today.requests, limit, succeeded: today.succeeded,
      input: today.inputTokens, output: today.outputTokens
    })) el(field).textContent = formatter.format(value);
    el('bar').max = Math.max(1, limit);
    el('bar').value = today.requests;
    el('incomplete').hidden = !today.unmetered;
    el('incomplete').textContent = '上游有 ' + today.unmetered + ' 次未返回 token 数，合计可能偏低。';
    el('stats').hidden = false;
  } catch {
    el('status').textContent = '暂时无法读取用量，请稍后刷新。';
  } finally {
    el('refresh').disabled = false;
  }
}
el('refresh').addEventListener('click', reload);
reload();
