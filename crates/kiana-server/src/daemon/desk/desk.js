// Only the fragment of the launch URL carries the temporary capability.
// Never persist it, echo it in content or send it to another origin.
'use strict';
const input = $('#composer textarea');
const blockers = {
  authority: '授权', scope: '范围', dependency: '外部依赖', budget: '预算', evidence: '证据', other: '其他',
};
let secret = '';
let connection = 0;
let view = null;
let selected = '';
let timer;
let changePending = false;
let latestRead = 0;
let lastPortfolio = '';
let localWarning = '';
let previousDeskModel = null;
let modelSwitchError = '';
let modelSwitching = false;
let modelOptionSignature = '';
let deskImageSignature = '';
let modelSelectChoices = [];
const chosen = new Set();
let batchPending = false;
let batchWarning = '';
let approval = '';
let questionOpen = false;

function tab(projects) {
  work.home(projects);
  $('main').classList.toggle('show-projects', projects);
  $('#projects-tab').setAttribute('aria-pressed', String(projects));
  $('#chat-tab').setAttribute('aria-pressed', String(!projects));
}
$('#projects-tab').onclick = () => tab(true);
$('#chat-tab').onclick = () => tab(false);

function draft(text) {
  tab(false);
  if (input.value.trim()) {
    localWarning = '输入框已有草稿。请先处理当前草稿，再选择其他话题。';
  } else {
    localWarning = '';
    input.value = text;
  }
  input.focus();
  controls();
}

function welcome() {
  greet();
  const actions = [
    ['看看待办', '今天有哪些项目需要我做决定？'],
    ['安排一周', '帮我安排这周的优先级。'],
    ['拆解新项目', '帮我把一个新项目拆成可以逐项验收的工作，先和我确认目标。'],
  ];
  for (const [label, text] of actions) {
    const button = node('button', label);
    button.onclick = () => draft(text);
    $('#suggestions').append(button);
  }
}
function controls() {
  const busy = view?.pending != null;
  $('#send').hidden = busy;
  $('#send').disabled = !secret || !view?.model || !input.value.trim() || changePending ||
    modelSwitching || view?.modelSwitching === true;
  $('#stop').hidden = !busy;
  $('#stop').disabled = changePending || !!view?.stopping;
  const warning = view?.problem || localWarning || '';
  $('#notice').hidden = !warning;
  $('#notice').textContent = warning;
  renderModelControls();
  renderDeskImages();
}
function charterCard(alias, charter, open) {
  const box = node('details', undefined, 'charter');
  box.dataset.id = 'charter-' + alias;
  box.open = open.has(box.dataset.id);
  const summary = node('summary');
  summary.append(node('span', '项目章程 · 第 ' + charter.stamp.revision + ' 版', 'alias'),
    node('p', charter.goal || '章程已清空', 'goal'),
    node('div', charter.constraints.length + ' 项约束 · ' + charter.mustNot.length + ' 项禁止事项', 'meta'));
  const body = node('div', undefined, 'detail');
  for (const item of charter.constraints) body.append(node('p', '约束 · ' + item));
  for (const item of charter.mustNot) body.append(node('p', '禁止 · ' + item));
  body.append(node('p', '在登记的项目目录运行 kiana work charter ' + alias + ' 查看和修订章程。'));
  box.append(summary, body);
  return box;
}
function localTicketLabel(row,state) {
  if (state === 'accepted_manual') return row.activity?.deskConfirmation ? '由你确认收下' : '旧的人工收下记录';
  return states[state] || '待核对';
}
function ticketState(row) {
  return row.outdated ? 'outdated' :
    row.state === 'queued' && row.waitingFor.length ? 'waiting' : row.state;
}
function showPrerequisite(id) {
  // Resolve against the latest local snapshot. A retired project must never
  // be substituted with a new ticket that happens to have the same alias.
  const target = view?.portfolio.tickets.find(row => row.id === id);
  if (!target) return;
  if (selected && selected !== target.project) {
    selected = '';
    portfolio(view.portfolio, view.execution);
    updateBatch();
  }
  const card = [...$('#briefs').querySelectorAll('details')].find(box => box.dataset.id === id);
  if (!card) return;
  card.open = true;
  const heading = card.querySelector('summary');
  heading.focus({preventScroll:true});
  heading.scrollIntoView({block:'start'});
}
function item(row, open, execution, byId) {
  const box = node('details');
  box.dataset.id = row.id;
  box.open = open;
  const summary = node('summary');
  const head = node('div', undefined, 'item-head');
  const state = ticketState(row);
  head.append(node('span', row.project, 'alias'), node('span', localTicketLabel(row,state), 'state ' + state));
  const updated = new Date(row.updatedAtMs).toLocaleString('zh-CN', {
    month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit', hour12: false,
  });
  summary.append(head, node('p', row.objective, 'goal'), node('div', updated + ' 更新', 'meta'));
  const body = node('div', undefined, 'detail');
  const add = part => body.append(node('p', part));
  const receipt = row.receipt;
  const progress = receipt?.progress;
  if (row.delivery) add('交付结论 · ' + row.delivery);
  if (row.outdated) {
    add('原状态 · ' + localTicketLabel(row,row.state));
    add('项目登记或相关章程已变更。请核对新要求后重新委托。');
  }
  if (row.charterRevision) add('委托时章程 · 第 ' + row.charterRevision + ' 版');
  if (receipt) {
    add('Work ' + receipt.workId + ' · ' + receipt.evidence + ' 条证据');
    if (receipt.phase) add('第 ' + receipt.phase + ' 阶段 · ' + (progress?.milestones ?? '未知') + ' 个里程碑');
    if (progress?.escalated && row.state === 'needs_review') {
      add('需要决定 · ' + (blockers[progress.blocker] || '其他'));
      if (!row.outdated && !receipt.runId && execution?.projects.includes(row.project)) {
        const button = node('button', '查看项目问题', 'ask decision');
        button.onclick = () => submitBatch(false, row.id);
        body.append(button);
      } else if (!row.outdated && !receipt.runId) {
        add('在项目 PM 首页查看问题 · :work decision ' + row.id);
      }
    }
    if (progress?.checks) add('检查结果 · ' + (checks[progress.checks] || '未知'));
    if (progress?.workspaceRevision) add('验收版本 · ' + progress.workspaceRevision);
    if (row.state === 'accepted' && !row.outdated) {
      if (row.siteCheck) {
        const status = row.siteCheck.status;
        const caption = {same:'版本一致',changed:'版本已变化',unknown:'无法确认版本'};
        const when = new Date(row.siteCheck.observedAtMs).toLocaleString('zh-CN', {hour12:false});
        summary.append(node('p', '上次核对 · ' + caption[status], 'comparison ' + status));
        add(when + ' 对比本机 Git 版本。原验收记录保留，未重新运行检查。');
      } else {
        add('此回执只代表验收时的版本。');
      }
      if (execution?.projects.includes(row.project)) {
        const reply = node('button', '查看执行者答复', 'ask show-reply');
        reply.onclick = () => projectReply.open(row);
        body.append(reply);
        const button = node('button','核对项目版本','ask site-check');
        button.title = '对比这个项目的全部有效验收记录，不启动 Agent';
        button.onclick = () => reportSite(row.project);
        body.append(button);
      } else {
        add('在登记目录查答复 · kiana work result ' + row.id);
        add('在登记目录核对 · kiana work report ' + row.project);
      }
    }
  }
  for (const id of row.waitingFor) {
    const source = byId.get(id);
    if (!source) {
      add('前置委托已不在当前清单 · ' + id);
      continue;
    }
    const link = node('button', undefined, 'prerequisite');
    link.append(node('strong', '查看前置 · ' + source.project + ' · ' + localTicketLabel(source,ticketState(source))),
      node('span', source.objective), node('small', id));
    link.onclick = () => showPrerequisite(id);
    body.append(link);
  }
  if (row.assignment) {
    add('团队成员 · ' + row.assignment.member + '   工具上限 · ' + row.assignment.tools.join('、'));
    const task = node('button', '查看团队任务', 'ask');
    task.onclick = () => work.openRun(row.assignment.run);
    body.append(task);
  }
  if (row.takeHint) add(row.takeHint);
  for (const [i,check] of row.checks.entries()) {
    const result = checks[progress?.checkResults?.[i]?.status];
    const label = result ? '第 ' + (i + 1) + ' 项 · ' + result : '验收条件';
    add(label + ' · ' + check);
  }
  add('委托 · ' + row.id);
  const ask = node('button', '追问这项工作', 'ask');
  ask.onclick = () => draft('只读：委托 ' + row.id + ' 进展如何？');
  body.append(ask);
  box.append(summary, body);
  return box;
}
function portfolio(data, execution) {
  const { projects, tickets } = data;
  if (!projects.includes(selected)) selected = '';
  const canSelect = row => execution?.projects.includes(row.project) && row.state === 'queued' && !row.outdated;
  for (const id of chosen) {
    if (!tickets.some(row => row.id === id && canSelect(row))) chosen.delete(id);
  }
  const key = JSON.stringify([selected, data, execution]);
  if (key === lastPortfolio) return;
  lastPortfolio = key;
  const choices = $('#projects');
  choices.replaceChildren();
  if (projects.length) {
    for (const alias of ['', ...projects]) {
      const button = node('button', alias || '全部');
      button.setAttribute('aria-pressed', String(selected === alias));
      button.onclick = () => { selected = alias; portfolio(data, execution); updateBatch(); };
      choices.append(button);
    }
  }
  const rows = tickets.filter(row => !selected || row.project === selected);
  $('#count').textContent = rows.length + ' 项';
  const open = new Set([...document.querySelectorAll('details[open]')].map(box => box.dataset.id));
  const list = $('#briefs');
  const byId = new Map(tickets.map(row => [row.id, row]));
  list.replaceChildren(...rows.map(row => {
    const card = item(row, open.has(row.id), execution, byId);
    if (!canSelect(row)) return card;
    const group = node('div', undefined, 'selectable');
    const check = node('input');
    check.type = 'checkbox';
    check.value = row.id;
    check.checked = chosen.has(row.id);
    check.setAttribute('aria-label', '选中 ' + row.project + ' 的委托 ' + row.objective);
    check.onchange = () => {
      check.checked ? chosen.add(row.id) : chosen.delete(row.id);
      batchWarning = '';
      updateBatch();
    };
    group.append(check, card);
    return group;
  }));
  if (selected && Object.hasOwn(data.charters, selected)) {
    list.prepend(charterCard(selected, data.charters[selected], open));
  }
  if (!rows.length) {
    const blank = node('div', undefined, 'blank');
    if (!projects.length) {
      blank.append(node('strong', '还没有登记项目'), node('p', '在项目目录打开终端，给它起一个简短的名字。例如'), node('code', 'kiana work link gallery'));
      blank.append(node('p', '登记后刷新页面，就可以在这里委托任务了。'));
    } else {
      const alias = selected || projects[0];
      const ask = node('button', '给 ' + alias + ' 安排任务', 'ask');
      ask.onclick = () => draft('请派给 ' + alias + '，');
      blank.append(node('strong', '还没有委托'), node('p', '告诉 Kiana 工作目标和验收条件。'), ask);
    }
    list.append(blank);
  }
  const current = rows.filter(row => !row.outdated);
  const waiting = current.filter(row => ['needs_review','failed'].includes(row.state)).length;
  const done = current.filter(row => row.state === 'accepted').length;
  const collected = current.filter(row => row.state === 'accepted_manual' && row.activity?.deskConfirmation).length;
  const old = rows.length - current.length;
  $('#summary').textContent = waiting + ' 项待核对　·　' + done + ' 项已验收' + (collected ? '　·　' + collected + ' 项由你确认收下' : '') + (old ? '　·　' + old + ' 项已过期' : '');
}
function connectionLabel(label, ready = false) {
  $('#connection').textContent = label;
  $('#connection').classList.toggle('ready', ready);
}
function disconnect() {
  ++connection;
  clearTimeout(timer);
  secret = '';
  view = null;
  selected = lastPortfolio = localWarning = '';
  previousDeskModel = null;
  modelSwitchError = '';
  modelSwitching = false;
  modelOptionSignature = '';
  deskImageSignature = '';
  modelSelectChoices = [];
  closeReview();
  projectReply.close();
  devices.close();
  settings.close();
  brief.clear();
  dispatch.clear();
  work.reset();
  $('#settings').disabled = true;
  $('#outbox').hidden = true;
  chosen.clear();
  batchWarning = '';
  batchPending = false;
  $('#batch-note').textContent = '';
  $('#batch').hidden = true;
  changePending = false;
  input.value = '';
  for (const id of ['#messages', '#briefs', '#projects', '#model', '#summary', '#count', '#model-select', '#desk-images']) $(id).replaceChildren();
  $('#offline').hidden = false;
  $('main').hidden = $('nav').hidden = true;
  $('#lock').disabled = $('#refresh').disabled = true;
  connectionLabel('未连接');
  controls();
}
function request(route, fields, extra = {}) {
  const options = {
    cache: 'no-store', credentials: 'omit', redirect: 'error',
    headers: { ...extra, Authorization: 'Bearer ' + secret },
    signal: AbortSignal.timeout(['decision/preview','site-check','project-result'].includes(route) ? 35000 : 12000),
  };
  if (fields) {
    options.method = 'POST';
    options.headers['Content-Type'] = 'application/json';
    options.body = JSON.stringify(fields);
  }
  return fetch('/api/' + route, options);
}
async function refresh() {
  if (!secret) return;
  clearTimeout(timer);
  const started = connection;
  const serial = ++latestRead;
  try {
    const response = await request('desk');
    if (started !== connection || serial !== latestRead) return;
    if (response.status === 401) return disconnect();
    if (!response.ok) throw new Error();
    const next = await response.json();
    if (started !== connection || serial !== latestRead || next.revision < view?.revision) return;
    $('main').hidden = $('nav').hidden = false;
    $('#offline').hidden = true;
    portfolio(next.portfolio, next.execution);
    view = next;
    work.update(next);
    projectReply.update(next);
    brief.update(next);
    dispatch.update(next);
    $('#settings').disabled = false;
    $('#outbox').hidden = !next.channel;
    devices.update(next);
    updateBatch();
    $('#model').textContent = next.model || '尚未选择模型 · 查看配置';
    $('#suggestions').hidden = !next.model;
    $('#local-start').hidden = !!next.model;
    input.placeholder = next.model ? '聊聊今天的安排，或交代一个项目…' : '可先起草，重启前请复制草稿…';
    connectionLabel('本机已连接', true);
    controls();
  } catch {
    if (started !== connection || serial !== latestRead) return;
    connectionLabel('正在重连');
    if (!view) $('#offline').hidden = false;
  } finally {
    if (started === connection && serial === latestRead && secret) {
      timer = setTimeout(refresh, document.hidden ? 9000 : 900);
    }
  }
}
let refreshImpl = refresh;

function renderModelControls() {
  const select = $('#model-select');
  if (!select) return;
  const options = (view?.modelOptions || []).slice();
  if (view?.modelInfo && !options.some(o => o.provider === view.modelInfo.provider && o.id === view.modelInfo.id)) {
    options.push({
      provider: view.modelInfo.provider,
      id: view.modelInfo.id,
      label: view.modelInfo.name || view.modelInfo.id,
      vision: !!view.modelInfo.vision,
    });
  }
  const sig = JSON.stringify(options.map(o => [o.provider, o.id, o.label, !!o.vision]));
  if (sig !== modelOptionSignature) {
    modelOptionSignature = sig;
    modelSelectChoices = options;
    select.replaceChildren(...options.map((o, i) => {
      const opt = document.createElement('option');
      opt.value = String(i);
      opt.textContent = o.label || (o.id + ' · ' + o.provider);
      return opt;
    }));
  }
  const curIdx = options.findIndex(o => view?.modelInfo && o.provider === view.modelInfo.provider && o.id === view.modelInfo.id);
  if (document.activeElement !== select) select.value = curIdx >= 0 ? String(curIdx) : '';
  const switching = modelSwitching || view?.modelSwitching === true;
  select.disabled = switching || view?.pending != null || !view?.modelInfo;
  $('#model-vision').hidden = switching || !view?.modelInfo || view.modelInfo.vision === true || !options.some(o => o.vision);
  $('#model-back').hidden = switching || !previousDeskModel;
  const errEl = $('#model-switch-error');
  errEl.hidden = !modelSwitchError;
  errEl.textContent = modelSwitchError;
}

function sendModelChange(payload) {
  return fetch('/api/model', {
    method: 'POST',
    cache: 'no-store',
    credentials: 'omit',
    redirect: 'error',
    headers: { 'Content-Type': 'application/json', Authorization: 'Bearer ' + secret },
    body: JSON.stringify(payload),
    signal: AbortSignal.timeout(12000),
  });
}

async function performDeskSwitch(target, isBack) {
  if (modelSwitching || view?.modelSwitching === true || !view || view.pending != null || !target) return;
  const before = view.modelInfo ? { provider: view.modelInfo.provider, id: view.modelInfo.id } : null;
  let switched = false;
  let uncertain = false;
  let failureText = '';
  let nextPrevious = previousDeskModel;
  modelSwitching = true;
  modelSwitchError = '';
  controls();
  try {
    const response = await sendModelChange({ revision: view.revision, provider: target.provider, id: target.id });
    if (!response.ok) {
      const txt = (await response.text().catch(() => '')).replace(/\s+/g, ' ').trim().slice(0, 240);
      failureText = txt || '模型未能切换，请稍后重试。';
    } else {
      const data = await response.json();
      switched = true;
      nextPrevious = isBack ? null : (data.previous && data.previous.provider
        ? { provider: data.previous.provider, id: data.previous.id }
        : before);
    }
  } catch (_) {
    uncertain = true;
    failureText = '未能确认切换结果，请查看最新模型状态。';
  } finally {
    modelSwitching = false;
  }
  if (switched) {
    previousDeskModel = nextPrevious;
    modelSwitchError = '';
    localWarning = '';
  } else {
    modelSwitchError = failureText;
    const select = $('#model-select');
    if (select && view?.modelInfo) {
      const curIdx = modelSelectChoices.findIndex(
        o => o.provider === view.modelInfo.provider && o.id === view.modelInfo.id
      );
      select.value = curIdx >= 0 ? String(curIdx) : '';
    }
  }
  controls();
  if (switched || uncertain) {
    try {
      await refreshImpl();
    } catch (_) {}
  }
}

function switchDeskModel(provider, id) {
  return performDeskSwitch({ provider, id }, false);
}

function switchBackDeskModel() {
  return previousDeskModel
    ? performDeskSwitch({ provider: previousDeskModel.provider, id: previousDeskModel.id }, true)
    : Promise.resolve();
}

function renderDeskImages() {
  const hostEl = $('#desk-images');
  if (!hostEl) return;
  const items = view?.imageItems || [];
  const count = view?.imageCount || 0;
  const vision = view?.modelInfo ? view.modelInfo.vision === true : true;
  const sig = count + '|' + vision + '|' + items.map(it =>
    it.key + ':' + (it.dataUrl ? it.dataUrl.length : 0) + ':' + (it.status || '') + ':' + (it.reason || '')
  ).join('|');
  if (sig === deskImageSignature) return;
  deskImageSignature = sig;
  hostEl.replaceChildren();
  if (count > 0) hostEl.append(node('div', '图片 ' + count + ' 张', 'desk-image-count'));
  if (view?.modelInfo && !vision && count > 0) {
    hostEl.append(node('div', '当前模型看不到这张图（原图已保留）', 'desk-image-warning'));
  }
  let hasImg = false;
  for (const it of items) {
    if (typeof it.dataUrl === 'string' && /^data:image\/(png|jpeg|gif|webp);base64,[A-Za-z0-9+/=]+$/.test(it.dataUrl)) {
      const img = document.createElement('img');
      img.className = 'desk-image-thumb';
      img.src = it.dataUrl;
      img.alt = '会话图片缩略图';
      hostEl.append(img);
      hasImg = true;
    }
    const note = typeof it.reason === 'string' && it.reason
      ? it.reason
      : (!hasImg ? (it.status ? '图片预览暂不可用，原图仍保留在会话中。' : '图片预览加载中…') : '');
    if (note) hostEl.append(node('div', note, 'desk-image-note'));
  }
}
async function change(stop) {
  if (!secret || !view || changePending || (view.pending != null) !== stop) return;
  const text = input.value;
  if (!stop && !text.trim()) return;
  const sentToTeam = !stop && work.routeMessage(text.trim());
  if (sentToTeam) {
    if (sentToTeam !== 'hold') input.value = '';
    controls();
    return;
  }
  if (!stop && !view.model) {
    localWarning = '尚未发送。请先配置模型，重启前请复制草稿。';
    controls();
    return;
  }
  changePending = true;
  localWarning = '';
  controls();
  updateBatch();
  const started = connection;
  try {
    const data = {revision: view.revision};
    if (!stop) data.text = text;
    const response = await request(stop ? 'stop' : 'turn', data);
    if (started !== connection) return;
    if (response.status === 401) return disconnect();
    if (response.status === 409) {
      localWarning = '另一页已更新会话。请核对最新进度后再操作。';
    } else if (response.status === 412) {
      localWarning = '尚未发送。请先配置模型，重启前请复制草稿。';
    } else if (response.status === 403) {
      localWarning = '本次链接没有个人安排或话题权限。需要时请用 kiana work --web --personal-settings 重新启动。';
    } else if (response.status === 400 || response.status === 413) {
      localWarning = '请输入 16 KiB 以内的普通文字。命令请在终端使用。';
    } else if (!response.ok) {
      throw new Error();
    } else if (!stop && input.value === text) {
      input.value = '';
    }
  } catch {
    if (started === connection) localWarning = '未确认请求结果。请先核对对话和项目进展，避免重复委托。';
  } finally {
    if (started === connection) {
      await refresh();
      if (started === connection) {
        changePending = false;
        controls();
        updateBatch();
      }
    }
  }
}
function updateBatch() {
  const exec = view?.execution;
  $('#batch').hidden = !exec;
  $('#confirm').disabled = batchPending || (questionOpen && !validAnswer());
  if (!exec) return;
  const running = exec.running.length;
  const busy = batchPending || changePending || running || view.pending != null;
  for (const button of document.querySelectorAll('.decision, .site-check, .show-reply')) button.disabled = !!busy;
  $('#review').disabled = !!busy || !chosen.size;
  $('#review').textContent = chosen.size ? '核对 ' + chosen.size + ' 项委托' : '核对委托';
  for (const box of document.querySelectorAll('.selectable input')) {
    box.disabled = !!busy || (!box.checked && chosen.size >= 4);
  }
  let note = '勾选本机项目的委托，每次最多 4 项。';
  if (running) note = '项目正在处理 ' + running + ' 项委托，可继续对话。';
  else if (exec.completed === false) note = '上一批有未确认项，请核对项目回执和上游版本。';
  else if (exec.completed) note = '上一批委托均已验收。';
  $('#batch-note').textContent = batchWarning || note;
}
function validAnswer() {
  const text = $('#answer').value;
  const length = new TextEncoder().encode(text).length;
  const invalid = length > 768 || /[\p{Cc}]/u.test(text);
  $('#answer-size').textContent = invalid ? '请填写单行答复，最多 768 字节。' : length + ' / 768 字节';
  $('#answer-size').classList.toggle('over', invalid);
  return !!text.trim() && !invalid;
}
$('#answer').oninput = updateBatch;
function closeReview() {
  approval = '';
  questionOpen = false;
  $('#answer').value = '';
  $('#answer-size').textContent = '';
  $('#approval').close();
  $('#plan').replaceChildren();
}
function reviewDialog(response) {
  const plan = $('#plan');
  plan.replaceChildren();
  questionOpen = typeof response.question === 'string';
  $('#batch-info').hidden = questionOpen;
  $('#answer-panel').hidden = $('#decision-info').hidden = !questionOpen;
  $('#review-title').textContent = questionOpen ? '核对项目问题' : '确认交给本机项目';
  $('#confirm').textContent = questionOpen ? '答复并继续' : '确认接单';
  if (questionOpen) {
    const question = node('div', undefined, 'question');
    question.append(node('strong', '项目 PM 的问题'), node('p', response.question));
    plan.append(question);
  }
  for (const job of response.jobs.sort((a, b) => a.wave - b.wave)) {
    const line = node('div', undefined, 'job');
    const title = questionOpen ? '原委托 · ' + job.project : '第 ' + job.wave + ' 批 · ' + job.project;
    line.append(node('strong', title), node('p', job.objective));
    if (job.charter?.goal) {
      line.append(node('p', '章程第 ' + job.charter.stamp.revision + ' 版 · ' + job.charter.goal));
      for (const rule of job.charter.constraints) line.append(node('p', '约束 · ' + rule));
      for (const rule of job.charter.mustNot) line.append(node('p', '禁止 · ' + rule));
    }
    if (job.sourceProjects?.length) line.append(node('p', '核对上游版本 · ' + job.sourceProjects.join('、')));
    for (const check of job.checks) line.append(node('p', '验收 · ' + check));
    line.append(node('small', job.id));
    plan.append(line);
  }
  approval = response.token;
  $('#approval').showModal();
  plan.scrollTop = 0;
}
async function reportSite(project) {
  if (batchPending || !view?.execution?.projects.includes(project)) return;
  const started = connection;
  batchPending = true;
  batchWarning = '正在核对 ' + project + ' 的 Git 版本…';
  updateBatch();
  try {
    const response = await request('site-check', {project, revision:view.revision});
    if (started !== connection) return;
    if (response.status === 401) return disconnect();
    batchWarning = response.ok ? '已更新 ' + project + ' 的核对记录。原验收结论保留。'
      : '项目或对话状态有变化。请刷新后在项目空闲时重试。';
  } catch {
    if (started === connection) batchWarning = '未确认本次核对结果，请刷新查看上次核对时间。';
  } finally {
    if (started === connection) {
      await refresh();
      if (started === connection) {
        batchPending = false;
        updateBatch();
      }
    }
  }
}
async function submitBatch(start, questionId) {
  if (!view?.execution || batchPending || (start ? !approval : !questionId && !chosen.size)) return;
  const started = connection;
  const decision = start ? questionOpen : !!questionId;
  if (start && decision && !validAnswer()) return;
  const payload = start ? {token: approval} : {revision:view.revision, ids:decision ? [questionId] : [...chosen]};
  if (start && decision) payload.answer = $('#answer').value;
  const route = decision ? (start ? 'decision/reply' : 'decision/preview') : (start ? 'batch/start' : 'batch/preview');
  batchPending = true;
  batchWarning = '';
  if (start) closeReview();
  updateBatch();
  try {
    const response = await request(route, payload);
    if (started !== connection) return;
    if (response.status === 401) return disconnect();
    if (response.status === 409) {
      batchWarning = decision ? '请重新查看问题。项目变化、其他窗口核对或超过两分钟后需要再次确认。' :
        '请核对项目和依赖，再重新预览。未选择的上游目录可用 --source-dir 指定。对话更新或预览超过两分钟后需要再次确认。';
    } else if (!response.ok) {
      throw new Error();
    } else if (start) {
      if (!decision) chosen.clear();
      lastPortfolio = '';
    } else {
      const data = await response.json();
      if (started === connection) reviewDialog(data);
    }
  } catch {
    if (started === connection) batchWarning = start ? '未确认接单结果。请先核对回执，避免重复操作。' : '未能生成预览，请刷新项目清单。';
  } finally {
    if (started === connection) {
      await refresh();
      if (started === connection) {
        batchPending = false;
        updateBatch();
      }
    }
  }
}
$('#review').onclick = () => submitBatch(false);
$('#confirm').onclick = () => submitBatch(true);
$('#cancel-review').onclick = closeReview;
$('#approval').oncancel = closeReview;

function connect() {
  const value = location.hash.slice(1);
  history.replaceState(null, '', '/');
  disconnect();
  if (!/^[0-9a-f]{64}$/.test(value)) return;
  secret = value;
  $('#offline').hidden = true;
  $('#lock').disabled = $('#refresh').disabled = false;
  connectionLabel('正在连接');
  tab(false);
  refresh();
}

$('#composer').onsubmit = event => { event.preventDefault(); change(false); };
$('#stop').onclick = () => change(true);
$('#lock').onclick = disconnect;
$('#refresh').onclick = refresh;
$('#model-select').onchange = () => {
  const idx = Number($('#model-select').value);
  const pick = modelSelectChoices[idx];
  if (pick && view?.modelInfo && (pick.provider !== view.modelInfo.provider || pick.id !== view.modelInfo.id)) {
    switchDeskModel(pick.provider, pick.id);
  }
};
$('#model-vision').onclick = () => {
  const pick = (view?.modelOptions || []).find(o => o.vision);
  if (pick) switchDeskModel(pick.provider, pick.id);
};
$('#model-back').onclick = () => { switchBackDeskModel(); };
input.oninput = () => { localWarning = ''; controls(); };
input.onkeydown = event => {
  if (event.key === 'Enter' && !event.shiftKey && !event.isComposing && event.keyCode !== 229 && !matchMedia('(pointer: coarse)').matches) {
    event.preventDefault();
    change(false);
  }
};
window.addEventListener('hashchange', connect);
window.addEventListener('pagehide', disconnect);
document.addEventListener('visibilitychange', () => { if (!document.hidden) refresh(); });
const settings = setupSettings({$, node, request, refresh, disconnect, draft, composing: () => !!input.value.trim()});
const projectReply = setupProjectReply({$, request, disconnect, current: () => view});
$('#model-guide').onclick = $('#model').onclick = () => settings.open('runtime');
$('#local-agenda').onclick = () => settings.open('agenda');
const devices = setupDevices({$, node, request, refresh, disconnect, states, checks, draft,
  composing: () => !!input.value.trim(),
  current: () => ({connection, view}),
});
const dispatch = setupDispatch({$, node, pair, request, refresh, disconnect, draft,
  composing: () => !!input.value.trim(),
  current: () => ({connection,view}),
  warn: text => { localWarning = text; controls(); },
  plan: text => { draft(text); if (input.value === text) change(false); },
  run: id => work.openRun(id),
  project: id => { tab(true); showPrerequisite(id); },
});
const brief = setupBrief({$, node, request, refresh, disconnect,
  current: () => ({connection, view}),
  warn: text => { localWarning = text; controls(); },
});
const work = setupWork({$, node, request, refresh, disconnect, tab, current: () => view,
  ticket: id => {
    tab(true);
    if (id) showPrerequisite(id);
    else $('aside').scrollIntoView({block:'nearest'});
  },
  settings: () => settings.open('runtime'),
});
welcome();
connect();
