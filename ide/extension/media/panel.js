'use strict';
const api = acquireVsCodeApi();
const $ = (id) => document.getElementById(id);
const post = (action, extra = {}) => api.postMessage({ action, scope: current.scope, ...extra });
let current = { mode: 'agent' },
  atBottom = true;
const drafts = new Map();
const editor = providerEditor($, post);
const draftKey = (s) => s.scope + '/' + s.mode;
function projects(rows) {
  $('projectPicker').hidden = rows.length < 2;
  render('project', rows, (p) => new Option(p.name + (p.pending ? ' · 待审批 ' + p.pending : ''), p.scope));
  $('project').value = current.scope;
}
$('project').onchange = () => {
  const value = $('project').value;
  $('project').value = current.scope;
  settings(false);
  post('selectProject', { value });
};
const el = (tag, text, cls) => {
  const item = document.createElement(tag);
  if (text !== undefined) item.textContent = text;
  if (cls) item.className = cls;
  return item;
};
function button(label, onclick, primary = false) {
  const item = el('button', label, primary ? 'positive' : '');
  item.onclick = onclick;
  return item;
}
const card = (title) => {
  const box = el('section', undefined, 'card');
  box.append(el('strong', title));
  return box;
};
function approval(a) {
  const box = card(
    '等待审批 · ' + ({ high: '高风险', low: '低风险', medium: '中风险' }[a.risk] || '请核对'),
  );
  const detail = el('details');
  detail.append(el('summary', '请求范围'), el('pre', [a.id, ...a.resources].join('\n')));
  const args = el('pre', a.detail);
  const row = el('div', undefined, 'actions');
  const answer = (allow) => post('decision', { id: a.id, seq: a.seq, allow });
  row.append(button('拒绝', () => answer(false)));
  if (a.allow) {
    const allow = button('允许一次', () => answer(true), true);
    row.append(allow);
    const check = () => {
      allow.disabled =
        args.clientHeight === 0 || args.scrollHeight - args.scrollTop > args.clientHeight + 3;
    };
    args.onscroll = check;
    requestAnimationFrame(check);
    allow.title = '请先完整阅读工具参数';
  }
  box.append(args, detail, row);
  return box;
}
function review(file) {
  const box = card('文件改动');
  box.append(button(file.path, () => post('diff', { path: file.path })));
  file.hunks.forEach((h, i) => {
    const row = el('div', undefined, 'actions');
    const choose = (choice) => post('hunk', { path: file.path, id: h.id, choice });
    row.append(
      el('span', '#' + (i + 1) + ' · 第 ' + Math.max(1, h.line) + ' 行'),
      button('拒绝', () => choose('revert')),
      button('接受并暂存', () => choose('accept'), true),
    );
    box.append(row);
  });
  return box;
}
function ticket(t) {
  const states = {
    queued: '已排队',
    running: '处理中',
    accepted: '已验收',
    needs_review: '等待复核',
    cancelled: '已取消',
    expired: '已超时',
    failed: '失败',
    rejected: '未接单',
    waiting: '等待确认',
  };
  const box = card([t.project, states[t.state] || t.state].filter(Boolean).join(' · '));
  box.append(el('p', t.objective));
  if (t.projection) {
    box.append(
      el('p', t.projection.routeDetail.replaceAll('\n', ' · ')),
      el('p', t.projection.resultDetail.replaceAll('\n', ' · ')),
    );
  }
  const row = el('div', undefined, 'actions');
  t.decisions.forEach((label, index) =>
    row.append(button(label, () => post('workDecision', { id: t.id, index }))),
  );
  if (row.childElementCount) box.append(row);
  return box;
}
function field(f) {
  const node = el('label'),
    row = el('div', undefined, 'row');
  const desc = el('p', f.description);
  const change = el('select');
  const choices = f.options ?? [
    { label: '开启', value: true },
    { label: '关闭', value: false },
  ];
  change.setAttribute('aria-label', f.label);
  choices.forEach((c) => {
    const op = el('option', c.label);
    op.value = String(c.value);
    op.selected = f.value === c.value;
    op.disabled = !!c.disabled;
    op.title = c.description || '';
    change.append(op);
    if (op.selected && c.description) desc.textContent = c.description;
  });
  change.disabled = !!f.disabled || current.busy;
  change.onchange = () => {
    const choice = choices[change.selectedIndex];
    change.value = String(f.value);
    post('save', { key: f.key, value: choice.value, version: current.version });
  };
  row.append(el('span', f.label), change);
  node.append(row, desc);
  return node;
}
function settings(show) {
  if (!show) editor.clear();
  $('config').hidden = !show;
  $('settings').setAttribute('aria-expanded', String(show));
  if (show) {
    $('close').focus();
    post('refreshSettings');
  } else
    requestAnimationFrame(() =>
      document.querySelectorAll('#approvals pre').forEach((n) => n.dispatchEvent(new Event('scroll'))),
    );
}
function submit() {
  if (!current.ready) return;
  if (current.busy) {
    if (current.turnId) post('stop', { id: current.turnId });
    return;
  }
  const text = $('prompt').value;
  if (!text.trim()) return;
  $('send').disabled = true;
  post('send', { text });
  $('prompt').value = '';
  drafts.delete(draftKey(current));
  atBottom = true;
}
function updateSend() {
  $('send').textContent = current.turnId ? '停止' : current.busy ? '处理中' : '发送 ↑';
  $('send').disabled = !current.ready || (!current.turnId && (current.busy || !$('prompt').value.trim()));
}
// Preserve reading position, selections and expanded details on background refresh.
const rendered = new Map();
function render(id, data, create) {
  const key = JSON.stringify(data);
  if (rendered.get(id) === key) return;
  rendered.set(id, key);
  $(id).replaceChildren(...data.map(create));
}
function update(s) {
  if (draftKey(s) !== draftKey(current)) {
    drafts.set(draftKey(current), $('prompt').value);
    $('prompt').value = drafts.get(draftKey(s)) || '';
    rendered.clear();
    atBottom = true;
    settings(false);
  }
  current = s;
  projects(s.projects);
  editor.state(s.busy || !s.ready);
  const agent = s.mode === 'agent';
  $('agent').setAttribute('aria-pressed', String(agent));
  $('work').setAttribute('aria-pressed', String(!agent));
  const destination =
    { local: '本机管家', cloud: '云端管家', selfhost: '自托管管家' }[s.location] || '私人管家';
  $('connection').textContent = s.ready ? (agent ? s.folder : destination) : s.status;
  $('connection').className = s.ready ? 'ready' : '';
  $('welcome').hidden = s.ready && (s.messages.length > 0 || s.busy || s.tickets.length > 0);
  $('heading').textContent = s.ready ? (agent ? '在这里开始开发' : '交给私人管家') : 'Kiana';
  $('intro').textContent = s.ready
    ? agent
      ? '描述你想实现的功能。在编辑器里逐块审查改动。'
      : '说说你的目标。管家会跟踪任务、协调设备和汇总结果。'
    : s.status;
  $('start').hidden = s.ready && (!agent || !!s.model);
  $('start').textContent = s.canConnect ? '重新连接' : s.trusted ? '打开文件夹' : '管理工作区信任';
  if (s.ready && !s.model && agent) {
    $('start').textContent = '选择或配置模型';
    $('intro').textContent = '请先选择上游和对话模型。';
  }
  $('start').onclick = () =>
    post(s.ready ? 'model' : s.canConnect ? 'reconnect' : s.trusted ? 'open' : 'trust');
  $('model').textContent = s.model || '选择或配置模型';
  $('model').disabled = s.busy || !s.ready;
  $('thinking').textContent = '思考 · ' + (s.thinking || '默认');
  $('thinking').disabled = s.busy || !s.hasLevels;
  $('prompt').placeholder = agent ? '给 Agent 发消息' : '告诉管家要做什么';
  $('prompt').disabled = !s.ready;
  $('terminal').textContent = agent ? '终端审批' : '打开 Work 终端';
  $('terminal').onclick = () => post(agent ? 'terminal' : 'workTerminal');
  $('mode').textContent = agent
    ? (s.settings
        ?.find((f) => f.key === 'permission_mode')
        ?.options?.find((o) => o.value === s.settings.find((f) => f.key === 'permission_mode').value)
        ?.label || '权限') + ' ▾'
    : destination;
  $('mode').onclick = () => settings(true);
  $('error').textContent = s.error || '';
  $('error').hidden = !s.error;
  $('pending').hidden = !s.busy;
  $('pending').textContent = s.tool ? '使用工具 · ' + s.tool : '正在处理';
  $('stream').hidden = !s.partial;
  $('stream').textContent = s.partial;
  render('messages', s.messages, (m) => el('article', m.text, m.role === 'user' ? 'user' : 'assistant'));
  render('tickets', s.tickets, ticket);
  render('reviews', [...s.changes, ...(s.canUndo ? [null] : [])], (f) =>
    f ? review(f) : button('撤销上次处理', () => post('undo')),
  );
  render('approvals', s.approvals, approval);
  render(
    'fields',
    (s.settings || []).map((f) => ({ ...f, version: s.version, busy: s.busy })),
    field,
  );
  updateSend();
  if (atBottom)
    requestAnimationFrame(() => {
      $('scroll').scrollTop = $('scroll').scrollHeight;
    });
}
$('scroll').onscroll = () => {
  const x = $('scroll');
  atBottom = x.scrollHeight - x.scrollTop - x.clientHeight < 45;
};
$('prompt').oninput = updateSend;
$('prompt').onkeydown = (e) => {
  if (e.key === 'Enter' && !e.shiftKey && !e.isComposing && e.keyCode !== 229 && !current.busy) {
    e.preventDefault();
    submit();
  }
};
$('send').onclick = submit;
$('agent').onclick = () => post('mode', { value: 'agent' });
$('work').onclick = () => post('mode', { value: 'work' });
$('activity').onclick = () => post('activity');
$('settings').onclick = () => settings($('config').hidden);
$('close').onclick = () => settings(false);
$('model').onclick = () => post('model');
$('thinking').onclick = () => post('thinking');
$('restart').onclick = () => {
  settings(false);
  post('reconnect');
};
window.addEventListener('message', ({ data }) => {
  if (data.action === 'state') update(data);
  if (data.action === 'settings') settings(true);
  if (data.scope !== current.scope) return;
  if (data.action === 'providers') editor.update(data);
  if (data.action === 'projects') projects(data.projects);
  if (data.action === 'configureProvider') {
    settings(true);
    $('upstream').open = true;
  }
});
post('ready');
