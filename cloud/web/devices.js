import {request} from './console-api.js';
import {confirmAction, dataTable, showState} from './console-components.js';
import {failure, summary, time} from './console-data-page.js';

const state = typeof document === 'undefined' ? null : document.getElementById('state');
const active = typeof document === 'undefined' ? null : document.getElementById('active');
const history = typeof document === 'undefined' ? null : document.getElementById('history');
const detail = typeof document === 'undefined' ? null : document.getElementById('detail');
const refresh = typeof document === 'undefined' ? null : document.getElementById('refresh');
let listingVersion = 0;
let detailVersion = 0;

const labels = {
  revoked:'已撤销', expired:'已过期', active:'已登记',
  running:'执行中', queued:'排队中', accepted:'已验收', accepted_manual:'已验收（人工）',
  reworked:'已退回返工', failed:'失败',
  needs_review:'待确认', cancelled:'已取消'
};

// 与 crates/kiana-pm-core/src/reasons.rs 的固定类别保持一致，只显示固定文案。
const reasonLabels = {
  model_auth_failed:'模型鉴权失败', no_model:'没有可用模型', sandbox_failed:'沙箱启动失败',
  timeout:'超时', checks_unverifiable:'验收条件无法检查',
  workspace_unavailable:'允许目录不可用', workspace_not_writable:'允许目录不可写'
};

export function deviceReady(device) {
  return device?.ready !== false;
}

export function readinessReason(device) {
  if (deviceReady(device)) return null;
  return device.readyReason || reasonLabels[device.ceiling?.reason] || '原因未知';
}

export function acceptLabel(device) {
  if (!deviceReady(device)) return '未就绪';
  return device.canAccept ? '可接单' : '不可接单';
}

export function ceilingLabel(values) {
  return Array.isArray(values) && values.length ? values.join('、') : '未登记';
}

export function deviceRows(items) {
  return items.map(device => {
    const button = document.createElement('button');
    button.type = 'button';
    button.textContent = device.name;
    button.addEventListener('click', () => void openDevice(device.id));
    return [
      button, device.os, labels[device.status] ?? device.status,
      device.online ? '在线' : '离线', time(device.lastSeenAt),
      time(device.enrolledAt), time(device.expiresAt),
      ceilingLabel(device.ceiling?.projects), ceilingLabel(device.ceiling?.capabilities), acceptLabel(device)
    ];
  });
}

async function load() {
  const current = ++listingVersion;
  active.replaceChildren();
  history.replaceChildren();
  showState(state, 'loading');
  try {
    const data = await request('/api/devices', {query:{history:1}});
    if (current !== listingVersion) return;
    const live = data.devices.filter(device => device.status === 'active');
    const inactive = data.devices.filter(device => device.status !== 'active');
    const soon = live.filter(device => device.expiresSoon);
    const fields = ['名称','系统','状态','连接','最近在线','登记时间','到期时间','已登记项目','权限上限','派工'];
    if (!data.devices.length) {
      showState(state, 'empty', '没有设备。可在终端登录 Kiana 并完成配对。');
      return;
    }
    showState(state, 'ready', soon.length
      ? `${soon.length} 台设备将在 14 天内到期。请在对应设备的终端运行 kiana login 重新登录 Kiana。`
      : `${live.length} 台已登记设备`);
    if (live.length) active.append(dataTable('已登记设备', fields, deviceRows(live)));
    if (inactive.length) history.append(dataTable('最近 90 天过期或撤销', fields, deviceRows(inactive)));
  } catch (error) {
    if (current === listingVersion) failure(state, error, load);
  }
}

async function openDevice(id, focus = true) {
  const current = ++detailVersion;
  showState(detail, 'loading');
  if (focus) detail.focus();
  try {
    const {device, jobs} = await request(`/api/devices/${encodeURIComponent(id)}`);
    if (current !== detailVersion) return;
    const heading = document.createElement('h2');
    heading.textContent = device.name;
    const block = document.createElement('div');
    const jobsTable = jobs.length ? dataTable('当前与最近派工',
      ['工单','项目','状态','更新时间'], jobs.map(job => [
        job.taskId, job.project ?? '—', labels[job.state] ?? '待确认', time(job.updatedAt)
      ])) : document.createTextNode('暂无派工记录。');
    const projects = device.ceiling.projects.map(alias => [
      alias, device.ceiling.descriptions?.[alias] ?? '—'
    ]);
    detail.replaceChildren(heading, block);
    detail.setAttribute('aria-busy', 'false');
    summary(block, '设备状态', [
      {label:'连接',value:device.online ? '在线' : '离线'},
      {label:'就绪状态',value:readinessReason(device) ? `未就绪：${readinessReason(device)}` : '已就绪'},
      {label:'最近在线',value:time(device.lastSeenAt)},
      {label:'权限上限',value:ceilingLabel(device.ceiling?.capabilities)},
      {label:'到期时间',value:time(device.expiresAt)}
    ]);
    if (projects.length) detail.append(dataTable('登记项目',['别名','简介'],projects));
    detail.append(jobsTable);
    if (device.status === 'active') detail.append(actions(device, jobs));
  } catch (error) {
    if (current === detailVersion) failure(detail, error, () => void openDevice(id));
  }
}

function actions(device, jobs) {
  const form = document.createElement('form');
  form.className = 'console-data-controls';
  const label = document.createElement('label');
  label.textContent = '设备名称';
  const input = document.createElement('input');
  input.value = device.name;
  input.required = true;
  input.maxLength = 64;
  label.append(input);
  const save = document.createElement('button');
  save.type = 'submit';
  save.textContent = '保存名称';
  const revoke = document.createElement('button');
  revoke.type = 'button';
  revoke.textContent = '撤销设备';
  form.append(label, save, revoke);
  form.addEventListener('submit', async event => {
    event.preventDefault();
    save.disabled = true;
    try {
      await request(`/api/devices/${encodeURIComponent(device.id)}`, {method:'PATCH',body:{name:input.value.trim()}});
      await load();
      await openDevice(device.id);
    } catch (error) {
      failure(state, error, load);
    } finally {
      save.disabled = false;
    }
  });
  revoke.addEventListener('click', async () => {
    const running = jobs.filter(job => ['running','queued'].includes(job.state)).map(job => job.taskId);
    const approved = await confirmAction({
      title:`撤销 ${device.name}`,
      message: running.length ? `将断开设备。以下工单的执行结果将需要核对：${running.join('、')}。` : '设备将立即断开，需要重新登录才能重新登记。',
      confirmLabel:'确认撤销'
    });
    if (!approved) return;
    revoke.disabled = true;
    try {
      await request(`/api/devices/${encodeURIComponent(device.id)}`, {method:'DELETE'});
      await load();
      await openDevice(device.id);
    } catch (error) {
      failure(state, error, load);
    } finally {
      revoke.disabled = false;
    }
  });
  return form;
}

if (refresh) {
  refresh.addEventListener('click', load);
  void load();
}
