'use strict';
const api = acquireVsCodeApi();
const $ = (id) => document.getElementById(id);
const post = (action, extra = {}) => api.postMessage({ action, scope: current.scope, ...extra });
let current = { mode: 'agent' },
  atBottom = true;
const drafts = new Map();
const tagsByDraft = new Map();
const dismissedCurrent = new Set();
const IMAGE_TYPES = ['image/png', 'image/jpeg', 'image/webp', 'image/gif'];
const MAX_IMAGE_BYTES = 4718592;
const MAX_IMAGES = 8;
let tagSeq = 0;
let candidateSeq = 0;
let candidateTimer = 0;
let candidateItems = [];
let candidateIndex = -1;
let candidateRange = null;
let historyIndex = -1;
let historyDraft = '';
let sensitivePending = '';
let localNotice = '';
const editor = providerEditor($, post);
const renderConversation = conversationView($('messages'), post);
const recordView =
  typeof recordPanel === 'function'
    ? recordPanel($('recordPanel'), $('claimNotice'), post)
    : { toggle() {}, update() {}, receive() {} };
const draftKey = (s) =>
  s.scope +
  '/' +
  s.mode +
  '/' +
  (s.conversationId || '') +
  (s.mode === 'work' ? '/' + (s.workDraft || '') : '');
let conversations = [];
let historyOpen = false,
  historyQuery = '',
  historyArchived = false,
  historyLimit = 100,
  renaming = '',
  renameValue = '',
  deleting = '';
const STATUS_LABELS = { idle: '空闲', running: '运行中', waiting: '等待审批', archived: '已归档' };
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
  const command = (choice) => post('reviewAction', { path: file.path, choice });
  const labels = {
    added: '新增',
    deleted: '删除',
    modified: '修改',
    source_control_only: '源代码管理状态有变更',
  };
  box.append(button(file.path, () => post('diff', { path: file.path })));
  box.append(
    el(
      'div',
      [
        file.turnCount ? '合计 · ' + file.turnCount + ' 轮' : labels[file.status],
        file.kind === 'binary' ? '二进制' : '',
        file.pairedPath ? '可能重命名 · ' + file.pairedPath : '',
        file.source === 'unknown' ? '可能是其他程序改的' : 'Agent 写入记录与当前内容一致',
      ]
        .filter(Boolean)
        .join(' · '),
    ),
  );
  const row = el('div', undefined, 'actions');
  if (file.kind === 'text' && file.status !== 'deleted')
    row.append(button('查看差异', () => post('diff', { path: file.path, preview: true })));
  if (!file.disposition && !file.turnCount) {
    if (file.restorable) row.append(button('拒绝文件', () => command('revert')));
    row.append(button('接受文件', () => command('accept'), true));
  } else if (file.disposition) row.append(el('span', file.disposition === 'accept' ? '已接受' : '已拒绝'));
  row.append(button('写意见', () => command('comment')));
  box.append(row);
  if (!file.disposition)
    for (const hunk of file.hunks ?? []) {
      const hunkRow = el('div', undefined, 'actions');
      const choose = (choice) => post('hunk', { path: file.path, id: hunk.id, choice });
      hunkRow.append(
        el('span', '第 ' + hunk.line + ' 行'),
        button('接受此处', () => choose('accept')),
      );
      if (file.restorable) hunkRow.append(button('拒绝此处', () => choose('revert')));
      box.append(hunkRow);
    }
  return box;
}
function reviewBar(state) {
  const box = card('改动审查');
  const select = el('select');
  select.setAttribute('aria-label', '选择审查轮次');
  select.append(new Option('全部轮次', ''));
  state.reviewTurns.forEach((turn, i) => select.append(new Option('第 ' + (i + 1) + ' 轮', turn)));
  select.value = state.reviewSelected;
  select.onchange = () => post('reviewTurn', { turn: select.value });
  box.append(select);
  const pending = state.changes.filter((file) => !file.disposition && !file.turnCount);
  const index = pending.findIndex((file) => file.path === state.reviewPath);
  const row = el('div', undefined, 'actions');
  const action = (choice) => post('reviewAction', { choice });
  if (pending.length)
    row.append(
      el('span', '第 ' + Math.max(1, index + 1) + ' 个文件，共 ' + pending.length + ' 个'),
      button('上一处', () => action('previous')),
      button('下一处', () => action('next')),
      button('全部拒绝', () => action('revertAll')),
      button('全部接受', () => action('acceptAll'), true),
    );
  if (state.reviewFeedback)
    row.append(button('发送 ' + state.reviewFeedback + ' 条意见', () => action('feedback')));
  if (state.canUndo) row.append(button('撤销上次还原', () => post('undo')));
  box.append(row);
  if (state.preexisting.length) {
    const details = el('details');
    details.append(el('summary', '本轮开始前已有的改动'));
    state.preexisting.forEach(([path, status]) => details.append(el('div', path + ' · ' + status)));
    box.append(details);
  }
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
  box.dataset.ticketId = t.id;
  box.append(el('p', t.objective));
  if (t.projection) {
    box.append(el('p', t.projection.routeDetail), el('p', t.projection.resultDetail));
  }
  const row = el('div', undefined, 'actions');
  t.decisions.forEach((label, index) =>
    row.append(
      button(label, () =>
        post('workDecision', { id: t.id, index, workEpoch: t.workEpoch, selection: t.selection }),
      ),
    ),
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
  if (show && historyOpen) setHistory(false);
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
function draftTags(s) {
  const key = draftKey(s);
  let list = tagsByDraft.get(key);
  if (!list) {
    list = [];
    tagsByDraft.set(key, list);
  }
  return list;
}
function currentTags() {
  return draftTags(current);
}
function newTagId(prefix) {
  return prefix + '-' + Date.now().toString(36) + '-' + ++tagSeq;
}
// 与 extension/src/composer.ts 的 isSensitivePath 同一套规则（两份代码，改一处要同步改另一处）。
function isSensitive(path) {
  const parts = String(path || '')
    .split('/')
    .filter(Boolean)
    .map((part) => part.toLowerCase());
  if (parts.some((part) => ['.ssh', '.aws', '.gnupg'].includes(part))) return true;
  const base = parts[parts.length - 1] || '';
  if (['.env', '.npmrc', '.pypirc', '.netrc', '.htpasswd'].includes(base)) return true;
  if (base.startsWith('.env.') && !/^\.env\.(example|sample|template|dist|defaults?)$/.test(base))
    return true;
  if (/\.(pem|key|p12|pfx|jks|keystore)$/.test(base)) return true;
  if (/^id_(rsa|dsa|ecdsa|ed25519)/.test(base)) return true;
  return /(credentials?|secrets?)/.test(base);
}
function tagText(tag) {
  if (tag.kind === 'image') return tag.label || '图片';
  return tag.token || tag.label || '';
}
function renderTags() {
  const box = $('tags');
  if (!box) return;
  const list = currentTags();
  box.hidden = list.length === 0;
  box.replaceChildren();
  for (const tag of list) {
    const chip = el(
      'span',
      undefined,
      'tag' +
        (tag.kind === 'image' ? ' image' : '') +
        (tag.path && isSensitive(tag.path) ? ' sensitive' : ''),
    );
    if (tag.kind === 'image' && tag.dataUrl) {
      const img = el('img');
      img.src = tag.dataUrl;
      img.alt = tag.label || '图片';
      chip.append(img);
    }
    chip.append(el('span', tagText(tag), 'tag-label'));
    const remove = el('button', '×', 'tag-remove');
    remove.type = 'button';
    remove.title = '移除引用';
    remove.setAttribute('aria-label', '移除 ' + tagText(tag));
    remove.onclick = () => removeTag(tag.id);
    chip.append(remove);
    box.append(chip);
  }
  updateEstimate();
}
function removeTag(id) {
  const list = currentTags();
  const index = list.findIndex((tag) => tag.id === id);
  if (index < 0) return;
  const [tag] = list.splice(index, 1);
  if (tag.kind === 'current' && tag.path) dismissedCurrent.add(draftKey(current) + '|' + tag.path);
  sensitivePending = '';
  localNotice = '';
  renderTags();
  updateSend();
  paintNotice();
}
function addTag(tag) {
  if (!tag || !tag.id || !tag.kind) return;
  if (current.mode !== 'agent') {
    localNotice = 'Work 模式暂不支持引用和图片。';
    paintNotice();
    return;
  }
  const list = currentTags();
  if (list.some((item) => item.id === tag.id)) return;
  list.push(tag);
  localNotice = '';
  if (tag.kind === 'image' && current.imageCapable === false) {
    localNotice = current.hasVisionModels
      ? '当前模型看不到图片，可以先点「换一个能看图的模型」再发。'
      : '当前模型看不到图片，且没有可用的图片模型，请先在设置中配置支持图片的模型。';
  }
  renderTags();
  updateSend();
  paintNotice();
}
function syncCurrentFile(s) {
  const list = draftTags(s);
  const path = s.activeFile || '';
  const existing = list.findIndex((tag) => tag.kind === 'current');
  if (!path || dismissedCurrent.has(draftKey(s) + '|' + path)) {
    if (existing >= 0) list.splice(existing, 1);
    return;
  }
  if (existing >= 0) {
    if (list[existing].path === path) return;
    list.splice(existing, 1);
  }
  list.unshift({ id: 'current:' + path, kind: 'current', label: path, path, token: '@' + path });
}
function updateEstimate() {
  const box = $('estimate');
  if (!box) return;
  const list = currentTags();
  if (!list.length) {
    box.hidden = true;
    box.textContent = '';
    return;
  }
  const refs = list.filter((tag) => tag.kind !== 'image');
  const images = list.length - refs.length;
  const bits = [];
  if (refs.length) bits.push(refs.length + ' 个引用');
  if (images) bits.push(images + ' 张图片');
  let chars = $('prompt').value.length;
  for (const tag of refs) if (typeof tag.chars === 'number') chars += tag.chars;
  box.hidden = false;
  box.textContent = '本次带入：' + bits.join('、') + '，约 ' + Math.ceil(chars / 4) + ' token';
}
function paintNotice() {
  const box = $('composerNotice');
  if (!box) return;
  const text = localNotice || current.composerNotice || '';
  box.textContent = text;
  box.hidden = !text;
}
function renderQueue(s) {
  const box = $('queue');
  if (!box) return;
  const list = Array.isArray(s.queue) ? s.queue : [];
  const paused = s.queuePaused || '';
  const owner = {
    scope: s.scope,
    mode: s.mode,
    conversationId: s.conversationId,
    queueRevision: s.queueRevision,
  };
  const sig = JSON.stringify([list, paused, owner]);
  if (box.dataset.sig === sig) return;
  box.dataset.sig = sig;
  box.hidden = list.length === 0 && !paused;
  box.replaceChildren();
  if (paused) box.append(el('div', paused, 'queue-paused'));
  for (let i = 0; i < list.length; i++) {
    const item = list[i];
    const row = el('div', undefined, 'queue-item');
    const text = item.text || (item.images ? item.images + ' 张图片' : '');
    row.append(el('span', '排队 ' + (i + 1) + '：' + text, 'queue-text'));
    for (const [label, action] of [
      ['编辑', () => post('queueEdit', { ...owner, id: item.id })],
      ['↑', () => post('queueMove', { id: item.id, delta: -1 })],
      ['↓', () => post('queueMove', { id: item.id, delta: 1 })],
      ['删除', () => post('queueDelete', { id: item.id })],
    ]) {
      const b = button(label, action);
      b.type = 'button';
      b.className = 'ghost';
      row.append(b);
    }
    box.append(row);
  }
  if (paused && list.length) {
    const resume = button('继续排队', () => post('queueResume', { ...owner, id: list[0].id }));
    resume.type = 'button';
    box.append(resume);
  }
}
function renderModelChoices(s) {
  const select = $('inlineModel');
  if (!select) return;
  const choices = Array.isArray(s.modelChoices) ? s.modelChoices : [];
  const value = JSON.stringify([s.sessionModelProvider || '', s.sessionModelId || '']);
  const sig = JSON.stringify([choices, value]);
  if (select.dataset.sig !== sig) {
    select.dataset.sig = sig;
    select.replaceChildren();
    const currentLabel = [s.sessionModelProvider, s.sessionModelId].filter(Boolean).join(' · ');
    if (!choices.length) {
      const opt = el('option', currentLabel || '本会话模型');
      opt.value = value;
      select.append(opt);
    } else {
      for (const choice of choices) {
        const opt = el('option', choice.label || choice.id);
        opt.value = JSON.stringify([choice.provider, choice.id]);
        select.append(opt);
      }
      if (
        currentLabel &&
        !choices.some((choice) => JSON.stringify([choice.provider, choice.id]) === value)
      ) {
        const opt = el('option', currentLabel);
        opt.value = value;
        select.append(opt);
      }
    }
    select.value = value;
  }
  select.disabled = !s.ready || !!s.busy || choices.length === 0;
  select.title = s.modelSwitchError || '本会话模型';
}
function candidateQuery() {
  const input = $('prompt');
  const before = input.value.slice(0, input.selectionStart ?? input.value.length);
  const match = /(^|[\s(（\[【])@([^\s@]*)$/.exec(before);
  if (!match) return null;
  return { query: match[2], start: before.length - match[2].length - 1, end: before.length };
}
function hideCandidates() {
  candidateSeq += 1;
  if (candidateTimer) clearTimeout(candidateTimer);
  candidateTimer = 0;
  candidateItems = [];
  candidateIndex = -1;
  candidateRange = null;
  const box = $('candidates');
  if (box) {
    box.hidden = true;
    box.replaceChildren();
  }
}
function scheduleCandidates() {
  if (current.mode !== 'agent') {
    hideCandidates();
    return;
  }
  const range = candidateQuery();
  if (!range) {
    hideCandidates();
    return;
  }
  candidateRange = range;
  candidateSeq += 1;
  const seq = candidateSeq;
  if (candidateTimer) clearTimeout(candidateTimer);
  candidateTimer = setTimeout(() => {
    candidateTimer = 0;
    post('candidates', { seq, query: range.query });
  }, 50);
}
function renderCandidates() {
  const box = $('candidates');
  if (!box) return;
  if (!candidateItems.length) {
    box.hidden = true;
    box.replaceChildren();
    return;
  }
  box.hidden = false;
  box.replaceChildren();
  candidateItems.forEach((item, index) => {
    const row = el('div', undefined, 'candidate' + (index === candidateIndex ? ' active' : ''));
    row.setAttribute('role', 'option');
    row.setAttribute('aria-selected', String(index === candidateIndex));
    row.append(el('span', item.kind || '', 'candidate-kind'), el('span', item.label || ''));
    row.onclick = () => pickCandidate(index);
    box.append(row);
  });
}
function pickCandidate(index) {
  const item = candidateItems[index];
  const range = candidateRange;
  const input = $('prompt');
  if (!item || !range) return;
  if (item.kind === 'history' && item.text) {
    input.value = input.value.slice(0, range.start) + item.text + input.value.slice(range.end);
    input.selectionStart = input.selectionEnd = range.start + item.text.length;
    hideCandidates();
    updateSend();
    updateEstimate();
    return;
  }
  input.value = input.value.slice(0, range.start) + input.value.slice(range.end);
  input.selectionStart = input.selectionEnd = range.start;
  const tag = {
    id: newTagId('ref'),
    kind: item.kind || 'file',
    label: item.label || '',
    ...(item.path ? { path: item.path } : {}),
    ...(item.line !== undefined ? { line: item.line } : {}),
    ...(item.token ? { token: item.token } : {}),
    ...(item.text ? { text: item.text } : {}),
  };
  const duplicate = currentTags().some(
    (existing) =>
      existing.kind !== 'image' &&
      (tag.token ? existing.token === tag.token : existing.kind === tag.kind && existing.path === tag.path),
  );
  if (!duplicate) addTag(tag);
  hideCandidates();
  updateSend();
  updateEstimate();
}
function moveCandidate(delta) {
  if (!candidateItems.length) return;
  candidateIndex = (candidateIndex + delta + candidateItems.length) % candidateItems.length;
  renderCandidates();
}
function recallList() {
  const history = Array.isArray(current.history) ? current.history : [];
  const queue = Array.isArray(current.queue) ? current.queue.map((item) => item.text) : [];
  return history.concat(queue);
}
function recallOlder() {
  const list = recallList();
  if (!list.length) return;
  if (historyIndex < 0) {
    historyDraft = $('prompt').value;
    historyIndex = list.length;
  }
  if (historyIndex === 0) return;
  historyIndex -= 1;
  $('prompt').value = list[historyIndex];
  $('prompt').selectionStart = $('prompt').selectionEnd = $('prompt').value.length;
  updateSend();
  updateEstimate();
}
function recallNewer() {
  const list = recallList();
  if (historyIndex < 0) return;
  if (historyIndex < list.length - 1) {
    historyIndex += 1;
    $('prompt').value = list[historyIndex];
  } else {
    historyIndex = -1;
    $('prompt').value = historyDraft;
  }
  $('prompt').selectionStart = $('prompt').selectionEnd = $('prompt').value.length;
  updateSend();
  updateEstimate();
}
function addImageFile(file) {
  if (!file) return;
  if (current.mode !== 'agent') {
    localNotice = 'Work 模式暂不支持引用和图片。';
    paintNotice();
    return;
  }
  if (!IMAGE_TYPES.includes(file.type)) {
    localNotice = '只支持 PNG、JPEG、WebP 或 GIF 图片。';
    paintNotice();
    return;
  }
  if (file.size > MAX_IMAGE_BYTES) {
    localNotice = '图片太大，单张最多约 4.5 MiB。';
    paintNotice();
    return;
  }
  if (currentTags().filter((tag) => tag.kind === 'image').length >= MAX_IMAGES) {
    localNotice = '一条消息最多附带 8 张图片，请先移除部分图片。';
    paintNotice();
    return;
  }
  const key = draftKey(current);
  const reader = new FileReader();
  reader.onload = () => {
    if (draftKey(current) !== key) return;
    const dataUrl = String(reader.result || '');
    if (!dataUrl.startsWith('data:' + file.type + ';base64,')) {
      localNotice = '图片数据无效。';
      paintNotice();
      return;
    }
    addTag({
      id: newTagId('image'),
      kind: 'image',
      label: file.name || '图片',
      mediaType: file.type,
      dataUrl,
    });
  };
  reader.readAsDataURL(file);
}
function submit() {
  if (!current.ready) return;
  if (current.busy && !current.turnId) return;
  const text = $('prompt').value;
  const tags = currentTags();
  if (!text.trim() && !tags.some((tag) => tag.kind === 'image')) return;
  if (current.mode !== 'agent' && tags.length) {
    localNotice = 'Work 模式暂不支持引用和图片，请切回 Agent 模式再发。';
    paintNotice();
    return;
  }
  const sensitive = tags.find((tag) => tag.path && isSensitive(tag.path));
  if (sensitive) {
    const signature = text + '\u0000' + sensitive.path;
    if (sensitivePending !== signature) {
      sensitivePending = signature;
      localNotice = '引用里包含疑似密钥文件（' + sensitive.path + '），再按一次 Enter 确认发送。';
      paintNotice();
      return;
    }
  }
  if (current.busy && current.turnId) {
    post('steer', { text, tags, ...(sensitive ? { confirmSensitive: true } : {}) });
    clearSent();
    return;
  }
  $('send').disabled = true;
  post('send', {
    text,
    tags,
    mode: current.mode,
    ...(current.mode === 'work' ? { workEpoch: current.workEpoch, selection: current.selection } : {}),
    conversationId: current.conversationId || '',
    ...(sensitive ? { confirmSensitive: true } : {}),
  });
  clearSent();
}
function submitQueue() {
  if (!current.ready) return;
  if (current.mode !== 'agent') {
    localNotice = 'Work 模式暂不支持排队。';
    paintNotice();
    return;
  }
  const text = $('prompt').value;
  const tags = currentTags();
  if (!text.trim() && !tags.some((tag) => tag.kind === 'image')) return;
  if (!current.conversationId || !current.queueRevision) return;
  post('queue', {
    mode: current.mode,
    text,
    tags,
    conversationId: current.conversationId,
    queueRevision: current.queueRevision,
  });
  clearSent();
}
function clearSent() {
  $('prompt').value = '';
  drafts.delete(draftKey(current));
  tagsByDraft.delete(draftKey(current));
  const prefix = draftKey(current) + '|';
  for (const key of [...dismissedCurrent]) if (key.startsWith(prefix)) dismissedCurrent.delete(key);
  sensitivePending = '';
  localNotice = '';
  historyIndex = -1;
  historyDraft = '';
  atBottom = true;
  hideCandidates();
  renderTags();
  updateSend();
  paintNotice();
}
function updateSend() {
  $('send').textContent = '发送 ↑';
  const hasImage = currentTags().some((tag) => tag.kind === 'image');
  $('send').disabled =
    !current.ready || (!$('prompt').value.trim() && !hasImage) || (!!current.busy && !current.turnId);
  $('stop').hidden = !current.turnId;
  $('stop').disabled = !current.turnId;
}
// Preserve reading position, selections and expanded details on background refresh.
const rendered = new Map();
function render(id, data, create) {
  const key = JSON.stringify(data);
  if (rendered.get(id) === key) return;
  rendered.set(id, key);
  $(id).replaceChildren(...data.map(create));
}
// A message the Host did not run comes back to the input box once, in front of
// anything typed since.
const returned = new Map();
const returnedEdits = new Map();
function putBack(s) {
  const key = draftKey(s);
  if (!s.unsent || returned.get(key) === s.unsent.id) return;
  returned.set(key, s.unsent.id);
  if (Array.isArray(s.unsent.tags) && s.unsent.tags.length) {
    const list = tagsByDraft.get(key) || [];
    for (const tag of s.unsent.tags) if (!list.some((item) => item.id === tag.id)) list.push(tag);
    tagsByDraft.set(key, list);
  }
  const typed = $('prompt').value;
  if (typed.trim() === s.unsent.text.trim()) return;
  $('prompt').value = typed.trim() ? s.unsent.text + '\n\n' + typed : s.unsent.text;
}
function formatTime(ms) {
  if (!Number.isFinite(ms) || ms <= 0) return '';
  const date = new Date(ms);
  const now = new Date();
  const pad = (n) => String(n).padStart(2, '0');
  const clock = pad(date.getHours()) + ':' + pad(date.getMinutes());
  if (date.toDateString() === now.toDateString()) return '今天 ' + clock;
  return date.getFullYear() + '-' + pad(date.getMonth() + 1) + '-' + pad(date.getDate()) + ' ' + clock;
}
function filteredConversations() {
  const q = historyQuery.trim().toLowerCase();
  return conversations
    .filter(
      (c) =>
        (historyArchived || !c.archived) &&
        (!q || (c.title || '').toLowerCase().includes(q) || String(c.id).toLowerCase().includes(q)),
    )
    .slice()
    .sort((a, b) => (b.updatedAt || 0) - (a.updatedAt || 0));
}
function renderTabs(list) {
  const box = $('tabs');
  if (!box) return;
  const items = Array.isArray(list) ? list : [];
  const activeId = current.activeConversation || current.conversationId || '';
  box.hidden = items.length === 0;
  const key = JSON.stringify(items) + '#' + activeId;
  if (box.dataset.key === key) return;
  box.dataset.key = key;
  box.replaceChildren();
  items.forEach((tab) => {
    const item = el('div', undefined, 'tab' + (tab.id === activeId ? ' active' : ''));
    item.setAttribute('role', 'tab');
    item.setAttribute('aria-selected', String(tab.id === activeId));
    if (tab.status === 'running' || tab.status === 'waiting') {
      const dot = el('span', tab.status === 'running' ? '●' : '◐', 'tab-status ' + tab.status);
      dot.title = STATUS_LABELS[tab.status] || '';
      item.append(dot);
    }
    const select = el('button', tab.title || '新对话', 'tab-select');
    select.type = 'button';
    select.title = tab.title || '';
    select.onclick = () => post('selectConversation', { id: tab.id });
    const close = el('button', '×', 'tab-close');
    close.type = 'button';
    close.title = '关闭标签';
    close.setAttribute('aria-label', '关闭 ' + (tab.title || '对话'));
    close.onclick = (event) => {
      event.stopPropagation();
      post('closeConversation', { id: tab.id });
    };
    item.append(select, close);
    box.append(item);
  });
}
function historyRow(c) {
  const row = el(
    'article',
    undefined,
    'history-item' + (c.id === current.conversationId ? ' active' : '') + (c.archived ? ' archived' : ''),
  );
  row.dataset.id = c.id;
  if (renaming === c.id) {
    const input = el('input');
    input.type = 'text';
    input.value = renameValue;
    input.maxLength = 120;
    input.setAttribute('aria-label', '对话标题');
    input.oninput = () => {
      renameValue = input.value;
    };
    input.onkeydown = (event) => {
      if (event.key === 'Enter') {
        event.preventDefault();
        post('renameConversation', { id: c.id, name: input.value });
        renaming = '';
        renameValue = '';
        renderHistory();
      } else if (event.key === 'Escape') {
        renaming = '';
        renameValue = '';
        renderHistory();
      }
    };
    const line = el('div', undefined, 'row');
    line.append(
      input,
      button(
        '保存',
        () => {
          post('renameConversation', { id: c.id, name: input.value });
          renaming = '';
          renameValue = '';
          renderHistory();
        },
        true,
      ),
      button('取消', () => {
        renaming = '';
        renameValue = '';
        renderHistory();
      }),
    );
    row.append(line);
    return row;
  }
  const title = el('button', c.title || '新对话', 'history-title');
  title.type = 'button';
  title.title = '打开这个对话';
  title.onclick = () => {
    setHistory(false);
    post('selectConversation', { id: c.id });
  };
  const meta = el(
    'div',
    [
      formatTime(c.updatedAt),
      (c.changedFiles || 0) + ' 个文件改动',
      STATUS_LABELS[c.status] || c.status || '',
      c.source === 'terminal' ? '终端' : '',
    ]
      .filter(Boolean)
      .join(' · '),
    'history-meta',
  );
  const actions = el('div', undefined, 'actions');
  if (deleting === c.id) {
    actions.append(
      el('span', '确认删除这个对话？'),
      button('确认删除', () => {
        deleting = '';
        post('deleteConversation', { id: c.id });
        renderHistory();
      }),
      button('取消', () => {
        deleting = '';
        renderHistory();
      }),
    );
  } else {
    actions.append(
      button('重命名', () => {
        renaming = c.id;
        renameValue = c.title || '';
        renderHistory();
      }),
      button(c.archived ? '取消归档' : '归档', () =>
        post('archiveConversation', { id: c.id, archived: !c.archived }),
      ),
      button('删除', () => {
        deleting = c.id;
        renderHistory();
      }),
    );
  }
  row.append(title, meta, actions);
  return row;
}
function renderHistory() {
  const box = $('historyList');
  if (!box) return;
  const rows = filteredConversations();
  const shown = rows.slice(0, historyLimit);
  const sig = JSON.stringify([shown, renaming, deleting, current.conversationId]);
  if (box.dataset.sig === sig) return;
  box.dataset.sig = sig;
  if (!shown.length)
    box.replaceChildren(
      el('p', conversations.length ? '没有匹配的对话' : '还没有历史对话', 'history-empty'),
    );
  else box.replaceChildren(...shown.map(historyRow));
  const more = $('historyMore');
  more.hidden = rows.length <= historyLimit;
  more.textContent = '显示更多（还有 ' + (rows.length - shown.length) + ' 个）';
}
function setHistory(open) {
  historyOpen = open;
  $('conversations').hidden = !open;
  $('history').setAttribute('aria-expanded', String(open));
  if (open) {
    if (!$('config').hidden) settings(false);
    renderHistory();
    $('historySearch').focus();
  }
}
function renderContext(s, agent) {
  const notice = $('contextNotice');
  if (!notice) return;
  const usage = s.contextUsage;
  const percent = usage
    ? Math.max(
        0,
        Math.min(
          100,
          Number.isFinite(usage.percent)
            ? usage.percent
            : usage.contextWindow
              ? Math.round((usage.tokens / usage.contextWindow) * 100)
              : 0,
        ),
      )
    : 0;
  const show = agent && !!usage && percent >= 80;
  notice.hidden = !show;
  if (!show) return;
  $('contextText').textContent =
    '上下文已用 ' +
    Math.round(percent) +
    '%' +
    (usage.contextWindow ? '（' + usage.tokens + ' / ' + usage.contextWindow + ' token）' : '');
  $('compact').disabled = !!s.busy || !!s.compacting;
  $('compact').textContent = s.compacting ? '压缩中…' : '压缩';
  $('newWithSummary').disabled = !!s.compacting;
}
function update(s) {
  if (draftKey(s) !== draftKey(current)) {
    const typed = $('prompt').value;
    const saved = drafts.get(draftKey(s)) || '';
    const opening =
      current.mode === 'agent' &&
      s.mode === 'agent' &&
      current.scope === s.scope &&
      s.conversationId &&
      ((!current.conversationId && current.ready && !current.activeConversation) ||
        s.restoreDraftFrom === (current.conversationId || ''));
    if (opening && typed) {
      drafts.delete(draftKey(current));
      $('prompt').value = saved ? saved + '\n\n' + typed : typed;
    } else {
      drafts.set(draftKey(current), typed);
      $('prompt').value = saved;
    }
    rendered.clear();
    atBottom = true;
    settings(false);
    historyIndex = -1;
    historyDraft = '';
    sensitivePending = '';
    localNotice = '';
    dismissedCurrent.clear();
    hideCandidates();
  }
  current = s;
  if (Array.isArray(s.conversations)) conversations = s.conversations;
  if (Array.isArray(s.conversationTabs)) renderTabs(s.conversationTabs);
  if (historyOpen) renderHistory();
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
  $('visionModel').hidden = !s.visionAvailable || !!s.modelSwitching;
  $('modelBack').hidden = !s.canSwitchBack || !!s.modelSwitching;
  $('modelSwitchError').hidden = !s.modelSwitchError;
  $('modelSwitchError').textContent = s.modelSwitchError || '';
  $('fallbackNotice').hidden = !s.fallbackNotice;
  $('fallbackNotice').textContent = s.fallbackNotice || '';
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
  $('tool-output').hidden = !s.toolOutput;
  $('tool-terminal').hidden = s.mode !== 'agent' || !s.toolOutput;
  $('record').hidden = !agent;
  $('tool-terminal').onclick = () => post('conversationTerminal');
  $('tool-output').textContent = s.toolOutput || '';
  $('stream').hidden = !s.partial;
  $('stream').textContent = s.partial;
  renderPlanning(s, post);
  renderConversation(s.messages, s.scope + '/' + s.mode);
  recordView.update(s);
  render('tickets', s.tickets, ticket);
  render('reviews', s.reviewTurns?.length ? [null, ...s.changes] : [], (file) =>
    file ? review(file) : reviewBar(s),
  );
  render('approvals', s.approvals, approval);
  render(
    'fields',
    (s.settings || []).map((f) => ({ ...f, version: s.version, busy: s.busy })),
    field,
  );
  renderContext(s, agent);
  syncCurrentFile(s);
  putBack(s);
  renderTags();
  renderQueue(s);
  renderModelChoices(s);
  paintNotice();
  updateEstimate();
  updateSend();
  if (atBottom)
    requestAnimationFrame(() => {
      if (atBottom) $('scroll').scrollTop = $('scroll').scrollHeight;
    });
}
$('scroll').onscroll = () => {
  const x = $('scroll');
  atBottom = x.scrollHeight - x.scrollTop - x.clientHeight < 45;
};
$('prompt').oninput = () => {
  sensitivePending = '';
  localNotice = '';
  historyIndex = -1;
  paintNotice();
  updateSend();
  updateEstimate();
  scheduleCandidates();
};
$('prompt').onkeydown = (e) => {
  if (e.isComposing || e.keyCode === 229) return;
  if (candidateItems.length) {
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      moveCandidate(1);
      return;
    }
    if (e.key === 'ArrowUp') {
      e.preventDefault();
      moveCandidate(-1);
      return;
    }
    if (e.key === 'Enter' || e.key === 'Tab') {
      e.preventDefault();
      pickCandidate(candidateIndex);
      return;
    }
    if (e.key === 'Escape') {
      e.preventDefault();
      hideCandidates();
      return;
    }
  }
  if (e.key === 'Enter') {
    if (e.ctrlKey || e.metaKey) {
      e.preventDefault();
      if (current.mode === 'agent') submitQueue();
      else {
        localNotice = 'Work 模式暂不支持排队。';
        paintNotice();
      }
      return;
    }
    if (e.shiftKey) return;
    e.preventDefault();
    submit();
    return;
  }
  const input = $('prompt');
  if (
    e.key === 'ArrowUp' &&
    !e.ctrlKey &&
    !e.metaKey &&
    !e.altKey &&
    !e.shiftKey &&
    input.selectionStart === 0 &&
    input.selectionEnd === 0
  ) {
    e.preventDefault();
    recallOlder();
  } else if (e.key === 'ArrowDown' && historyIndex >= 0) {
    e.preventDefault();
    recallNewer();
  }
};
$('send').onclick = submit;
$('stop').onclick = () => {
  if (current.turnId) post('stop', { id: current.turnId });
};
$('inlineModel').onchange = (e) => {
  try {
    const [provider, id] = JSON.parse(e.target.value);
    if (provider && id) post('sessionModel', { provider, id });
  } catch {
    // 未选模型
  }
};
$('prompt').addEventListener('paste', (e) => {
  const items = e.clipboardData?.items;
  if (!items) return;
  const files = [];
  for (const item of items) {
    if (item.kind === 'file' && String(item.type || '').startsWith('image/')) {
      const file = item.getAsFile();
      if (file) files.push(file);
    }
  }
  if (!files.length) return;
  e.preventDefault();
  for (const file of files) addImageFile(file);
});
$('composer').addEventListener('dragover', (e) => e.preventDefault());
$('composer').addEventListener('drop', (e) => {
  const files = Array.from(e.dataTransfer?.files || []).filter((file) =>
    String(file.type || '').startsWith('image/'),
  );
  if (!files.length) return;
  e.preventDefault();
  for (const file of files) addImageFile(file);
});
$('agent').onclick = () => post('mode', { value: 'agent' });
$('work').onclick = () => post('mode', { value: 'work' });
$('newConversation').onclick = () => post('newConversation');
$('history').onclick = () => setHistory(!historyOpen);
$('historyClose').onclick = () => setHistory(false);
$('historySearch').oninput = (event) => {
  historyQuery = event.target.value;
  historyLimit = 100;
  renderHistory();
};
$('historyArchived').onchange = (event) => {
  historyArchived = event.target.checked;
  renderHistory();
};
$('historyMore').onclick = () => {
  historyLimit += 100;
  renderHistory();
};
$('compact').onclick = () => post('compactConversation');
$('newWithSummary').onclick = () => post('newConversationWithSummary');
$('activity').onclick = () => post('activity');
$('record').onclick = () => recordView.toggle();
$('settings').onclick = () => settings($('config').hidden);
$('close').onclick = () => settings(false);
$('model').onclick = () => post('model');
$('visionModel').onclick = () => post('switchVisionModel');
$('modelBack').onclick = () => post('switchModelBack');
$('thinking').onclick = () => post('thinking');
$('restart').onclick = () => {
  settings(false);
  post('reconnect');
};
window.addEventListener('keydown', (event) => {
  if ((event.ctrlKey || event.metaKey) && event.altKey && event.key.toLowerCase() === 'n') {
    event.preventDefault();
    post('newConversation');
  }
});
// A retained webview may resume before the extension can post its first refresh.
document.addEventListener('visibilitychange', () => {
  if (document.hidden && current.mode === 'work' && current.workEpoch)
    update({
      ...current,
      ready: false,
      workEpoch: undefined,
      workDraft: undefined,
      unsent: undefined,
      messages: [],
      tickets: [],
    });
});
window.addEventListener('message', ({ data }) => {
  if (data.action === 'state') update(data);
  if (data.action === 'settings') settings(true);
  // A delivered edit can arrive after the user has left its project or switched to Work.
  const lateEdit =
    data.action === 'queueEdit' &&
    data.mode === 'agent' &&
    data.conversationId &&
    (data.scope !== current.scope ||
      current.mode !== 'agent' ||
      data.conversationId !== current.conversationId ||
      data.queueRevision !== current.queueRevision ||
      !current.ready);
  if (data.scope !== current.scope && !lateEdit) return;
  if (data.action === 'returnDraft' || lateEdit) {
    const target = { scope: data.scope, mode: data.mode, conversationId: data.conversationId };
    const key = draftKey(target);
    const seen = lateEdit ? returnedEdits : returned;
    if (seen.get(key) !== data.id) {
      seen.set(key, data.id);
      const typed = key === draftKey(current) ? $('prompt').value : drafts.get(key) || '';
      const value =
        typed.trim() && typed.trim() !== data.text.trim() ? data.text + '\n\n' + typed : data.text;
      if (key === draftKey(current)) $('prompt').value = value;
      else drafts.set(key, value);
      if (Array.isArray(data.tags)) {
        const tags = tagsByDraft.get(key) || [];
        for (const tag of data.tags) if (!tags.some((item) => item.id === tag.id)) tags.push(tag);
        tagsByDraft.set(key, tags);
      }
      if (key === draftKey(current)) {
        renderTags();
        updateEstimate();
        updateSend();
      }
    }
    return;
  }
  if (data.action === 'focusWorkTicket' && typeof data.id === 'string') {
    if (data.workEpoch !== current.workEpoch) return;
    const item = [...$('tickets').children].find((node) => node.dataset.ticketId === data.id);
    if (item) {
      item.scrollIntoView({ block: 'center' });
      item.tabIndex = -1;
      item.focus();
    }
  }
  if (data.action === 'addTag' && data.tag) {
    addTag(data.tag);
    if (data.focus) $('prompt').focus();
  }
  if (data.action === 'queueEdit') {
    if (
      current.mode !== 'agent' ||
      data.conversationId !== current.conversationId ||
      data.queueRevision !== current.queueRevision
    )
      return;
    const old = $('prompt').value;
    const next = data.text || '';
    const keepOld = old.trim() && old.trim() !== next.trim();
    $('prompt').value = keepOld ? next + '\n\n' + old : next;
    localNotice = keepOld ? '编辑排队消息时，原来的草稿接在下面。' : '';
    const oldTags = currentTags();
    historyIndex = -1;
    historyDraft = '';
    sensitivePending = '';
    if (Array.isArray(data.tags)) {
      const fresh = data.tags.filter((tag) => !oldTags.some((item) => item.id === tag.id));
      tagsByDraft.set(draftKey(current), [...fresh, ...oldTags]);
    }
    renderTags();
    updateEstimate();
    updateSend();
    paintNotice();
    $('prompt').focus();
  }
  if (data.action === 'candidates' && data.seq === candidateSeq) {
    candidateItems = Array.isArray(data.items) ? data.items : [];
    candidateIndex = candidateItems.length ? 0 : -1;
    renderCandidates();
  }
  if (data.action === 'recordStep') recordView.receive(data);
  if (data.action === 'providers') editor.update(data);
  if (data.action === 'projects') projects(data.projects);
  if (data.action === 'configureProvider') {
    settings(true);
    $('upstream').open = true;
  }
});
post('ready');
