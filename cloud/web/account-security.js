const byId = (id) => document.getElementById(id);
const status = byId('account-status');
const login = byId('account-login');
const date = (at) => at ? new Date(at).toLocaleString() : '未记录';
let current = null;

async function request(path, method = 'GET', data) {
  const response = await fetch(path, {
    method,
    credentials: 'same-origin',
    headers: data ? { 'Content-Type': 'application/json' } : undefined,
    body: data ? JSON.stringify(data) : undefined,
  });
  if (response.status === 204) return null;
  const body = await response.json();
  if (response.ok) return body;
  if (response.status === 401 || body.error === 'recent_login_required' || body.error?.code === 'recent_login_required') {
    login.hidden = false;
    throw new Error('需要重新登录以继续。');
  }
  throw new Error('操作未完成，请刷新后重试。');
}

function action(id, operation) {
  const button = byId(id);
  button.addEventListener('click', async () => {
    button.disabled = true;
    status.textContent = '';
    try { await operation(); }
    catch (error) { status.textContent = error.message; }
    finally { button.disabled = false; }
  });
}

function expiry() {
  if (!current) return;
  const remaining = current.expiresAt - Date.now();
  byId('session-expiry').textContent = remaining <= 0
    ? '当前会话已到期。'
    : remaining < 300_000
      ? `当前会话将在 ${Math.ceil(remaining / 60_000)} 分钟内到期。绝对到期时间 ${date(current.absoluteAt)}。`
      : `当前有效期至 ${date(current.expiresAt)}。绝对到期时间 ${date(current.absoluteAt)}。`;
  if (remaining <= 0) login.hidden = false;
}

async function load() {
  const data = await request('/api/account/security');
  current = data.sessions.find((row) => row.current);
  expiry();
  byId('browser-sessions').replaceChildren(...data.sessions.map((row) => {
    const item = document.createElement('li');
    item.textContent = `${row.browser || '浏览器'} · ${row.os || '系统未知'} · 登录 ${date(row.createdAt)} · 最近使用 ${date(row.lastUsedAt)}`;
    if (row.current) {
      item.append(' · 当前');
    } else {
      const revoke = document.createElement('button');
      revoke.type = 'button';
      revoke.textContent = '退出';
      revoke.onclick = async () => {
        revoke.disabled = true;
        try {
          await request('/api/account/security/revoke', 'POST', { id: row.id });
          await load();
        } catch (error) {
          status.textContent = error.message;
          revoke.disabled = false;
        }
      };
      item.append(' ', revoke);
    }
    return item;
  }));
  byId('security-events').replaceChildren(...data.events.map((event) => {
    const item = document.createElement('li');
    const labels = {
      login: '浏览器登录', device_paired: '设备配对', device_revoked: '撤销设备',
      browser_revoked: '退出浏览器', preferences_changed: '修改设置',
      api_key_created: '创建 API 密钥', api_key_rotated: '轮换 API 密钥',
      api_key_disabled: '停用 API 密钥', api_key_deleted: '删除 API 密钥',
      push_revoked: '撤销通知设备', push_failing: '通知连续失败',
    };
    item.textContent = `${date(event.at)} · ${labels[event.kind] || '账号安全变动'}`;
    return item;
  }));
  byId('account-deletion').textContent = data.deletion ? `计划注销时间 ${date(data.deletion.dueAt)}。` : '';
  byId('account-delete').hidden = Boolean(data.deletion);
  byId('account-cancel').hidden = !data.deletion;
}

action('session-renew', async () => { await request('/api/account/security/renew', 'POST'); await load(); });
action('session-others', async () => {
  if (!window.confirm('退出除当前浏览器外的所有登录会话？')) return;
  await request('/api/account/security/revoke', 'POST', { id: 'others' });
  await load();
});
action('account-delete', async () => {
  if (!window.confirm('申请注销，并在 7 天后删除账号数据及备份？')) return;
  await request('/api/account/delete', 'POST', { confirm: 'delete' });
  await load();
});
action('account-cancel', async () => { await request('/api/account/delete', 'DELETE'); await load(); });
action('account-export', async () => {
  const data = { version: 1 };
  for (const section of ['settings', 'devices', 'usage', 'conversation', 'tickets', 'security']) {
    data[section] = [];
    let offset = 0;
    do {
      const page = await request(`/api/account/export?section=${section}&offset=${offset}`);
      data[section].push(...page.rows);
      offset = page.nextOffset;
    } while (offset !== null);
  }
  const url = URL.createObjectURL(new Blob([JSON.stringify(data, null, 2)], { type: 'application/json' }));
  const link = document.createElement('a');
  link.href = url;
  link.download = 'kiana-account.json';
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
});
setInterval(expiry, 30_000);
load().catch((error) => { status.textContent = error.message; });
