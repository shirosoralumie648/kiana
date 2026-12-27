import {accountStatus, describe, loginHref, request} from './console-api.js';
import {approvalCount} from './console-shell.js';
import {recentRequestDays, time, utcRange} from './console-data-page.js';

const heading = document.getElementById('heading');
const host = document.getElementById('overview-cards');
const status = document.getElementById('overview-status');
const expiry = /** @type {HTMLElement} */ (document.getElementById('overview-expiry'));
const quotaHost = document.getElementById('overview-quota');
const login = /** @type {HTMLAnchorElement} */ (document.getElementById('signin'));
const refresh = /** @type {HTMLButtonElement} */ (document.getElementById('overview-refresh'));
const text = (zh, en) => document.documentElement.lang === 'en' ? en : zh;
let failedDays = recentRequestDays();
/** @type {[string, string, string|null, string|null, (value:any)=>number|string|null][]} */
const cards = [
  ['设备在线数','Online devices','/devices','/api/devices', result =>
    Array.isArray(result.devices) ? result.devices.filter(device => device.online === true).length : null],
  ['需要处理','Needs attention','/pm#needs','/api/pm',approvalCount],
  ['今日用量 / 额度','Today / daily limit','/usage','/api/usage',result =>
    Number.isFinite(result.today?.requests) && Number.isFinite(result.limit)
      ? [result.today.requests,result.limit].map(format).join(' / ') : null],
  ['最近失败的请求','Recent failed requests','/requests','/api/requests',result =>
    Array.isArray(result.rows) ? (result.nextCursor ? format(result.rows.length) + '+' : result.rows.length) : null],
  ['最近一次完整备份','Latest complete backup','/backups','/api/backups/manage',result =>
    Number.isFinite(result.latestSuccessAt) ? time(result.latestSuccessAt) : null]
];
let generation = 0;
let values = [];
let quota = null;
let expiring = 0;
function format(value) { return new Intl.NumberFormat(document.documentElement.lang).format(value); }
function render() {
  heading.textContent = text('总览','Overview');
  document.getElementById('overview-setup').textContent = text('首次使用','Get started');
  refresh.textContent = text('刷新','Refresh');
  login.textContent = text('登录 Kiana','Sign in to Kiana');
  login.href = loginHref();
  host.replaceChildren(...cards.map(([zh,en,link], index) => {
    const section = document.createElement('section');
    section.className = 'console-card';
    const heading = document.createElement('h2');
    heading.textContent = text(zh,en);
    const value = document.createElement('p');
    const current = values[index];
    value.textContent = current == null ? text('未知','Unknown') : typeof current === 'number' ? format(current) : current;
    section.append(heading,value);
    if (link) {
      const action = document.createElement('a');
      action.href = link === '/requests'
        ? link + '?' + new URLSearchParams({...failedDays,finish:'failed'}) : link;
      action.textContent = text('查看','View') + ' ' + heading.textContent;
      section.append(action);
    }
    return section;
  }));
  expiry.hidden = expiring === 0;
  if (expiring) {
    const link = document.createElement('a');
    link.href = '/devices';
    link.textContent = text('查看设备','View devices');
    expiry.replaceChildren(text(
      `${format(expiring)} 台设备将在 14 天内到期。请在对应设备的终端运行 kiana login 重新登录 Kiana。`,
      `${format(expiring)} device${expiring === 1 ? '' : 's'} will expire within 14 days. Run kiana login in the terminal on each device to sign in to Kiana again.`
    ), ' ', link);
  } else {
    expiry.replaceChildren();
  }
}
function renderQuota() {
  const rows = Array.isArray(quota?.windows) ? quota.windows : [];
  quotaHost.hidden = !rows.length;
  quotaHost.replaceChildren(...rows.map(row => {
    const card = document.createElement('section');
    card.className = 'console-card';
    const h = document.createElement('h2');
    h.textContent = ({five_hour:text('五小时额度','Five-hour quota'),weekly:text('每周额度','Weekly quota'),
      monthly:text('每月额度','Monthly quota')})[row.window] ?? text('额度','Quota');
    const used = document.createElement('p');
    const renderValue = value => quota.unit === 'cost_micros'
      ? new Intl.NumberFormat(document.documentElement.lang,{style:'currency',currency:'USD',maximumFractionDigits:6}).format(value / 1_000_000)
      : format(value);
    used.textContent = typeof row.used === 'number' && typeof row.limit === 'number'
      ? renderValue(row.used) + ' / ' + renderValue(row.limit) : text('未知','Unknown');
    const link = document.createElement('a');
    link.href = '/usage';
    link.textContent = text('查看额度','View quota');
    card.append(h,used,link);
    return card;
  }));
}

async function load() {
  const ticket = ++generation;
  expiry.hidden = true;
  expiring = 0;
  login.hidden = true;
  refresh.disabled = true;
  host.setAttribute('aria-busy','true');
  status.textContent = text('正在加载…','Loading…');
  try {
    await accountStatus();
    const requestDays = recentRequestDays();
    const failedQuery = {...utcRange(requestDays.from,requestDays.to),finish:'failed'};
    let soon = 0;
    const [data, limits] = await Promise.all([
      Promise.allSettled(cards.map(([, , , path, read]) => path
        ? request(path,{query:path === '/api/requests' ? failedQuery : path === '/api/devices' ? {history:1} : undefined})
          .then(result => {
            if (path === '/api/devices') soon = Array.isArray(result.devices)
              ? result.devices.filter(device => device.expiresSoon === true).length : 0;
            return read(result);
          }) : null)),
      request('/api/usage/quota').catch(() => null)
    ]);
    if (ticket !== generation) return;
    quota = limits;
    failedDays = requestDays;
    expiring = soon;
    values = data.map(record => record.status === 'fulfilled' ? record.value : null);
    if (data.some(record => record.status === 'rejected' && record.reason.status === 401)) {
      values = [];
      quota = null;
      expiring = 0;
      login.hidden = false;
      status.textContent = text('登录已过期，请重新登录。','Sign in again to continue.');
    } else {
      status.textContent = data.some(record => record.status === 'rejected')
        ? text('部分数据无法读取。','Some data is unavailable.') : '';
    }
  } catch (error) {
    if (ticket !== generation) return;
    values = [];
    quota = null;
    expiring = 0;
    login.hidden = error.status !== 401;
    status.textContent = describe(error);
  } finally {
    if (ticket === generation) {
      refresh.disabled = false;
      host.setAttribute('aria-busy','false');
      render();
      renderQuota();
    }
  }
}
refresh.addEventListener('click',load);
window.addEventListener('online',load);
window.addEventListener('offline',load);
document.addEventListener('console-preferences',()=>{render(); renderQuota(); load();});
render();
load();
