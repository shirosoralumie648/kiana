import {accountStatus, describe, loginHref, request} from './console-api.js';

const page = document.body.dataset.consolePage;
const main = document.querySelector('main') ?? document.querySelector('[data-console-content]');
/** @type {[string,string,string][]} */
const labels = [
  ['overview','总览','Overview'], ['pm','管家','Assistant'], ['usage','用量','Usage'],
  ['devices','设备','Devices'], ['requests','日志','Requests'], ['models','模型','Models'], ['backups','备份','Backups'],
  ['pair','配对','Pair device'], ['account','账号与安全','Account security'],
  ['notices','通知中心','Notifications'], ['setup','首次使用','Get started'], ['settings','设置','Settings']
];
const text = (zh, en) => document.documentElement.lang === 'en' ? en : zh;
let status;
let account;
let generation = 0;
let refreshAt = 0;

if (page && main) {
  main.id ||= 'console-main';
  const skip = document.createElement('a');
  skip.className = 'console-skip';
  skip.href = '#' + main.id;
  const shell = document.createElement('aside');
  shell.className = 'console-side';
  const brand = document.createElement('a');
  brand.className = 'console-brand';
  brand.href = '/overview';
  brand.textContent = 'Kiana';
  const nav = document.createElement('nav');
  const bar = document.createElement('div');
  bar.className = 'console-bar';
  const current = document.createElement('span');
  current.className = 'console-current';
  status = document.createElement('span');
  status.className = 'console-status';
  status.setAttribute('role', 'status');
  const needs = document.createElement('a');
  needs.href = '/pm#needs';
  const accountMenu = document.createElement('details');
  const menu = document.createElement('summary');
  const settings = document.createElement('a');
  settings.href = '/settings';
  const signIn = document.createElement('a');
  const logout = document.createElement('button');
  logout.type = 'button';
  logout.hidden = true;
  logout.addEventListener('click', async () => {
    logout.disabled = true;
    try {
      await request('/api/auth/logout',{method:'POST',headers:account ? {'X-Kiana-Account':account} : {}});
      location.reload();
    } catch (error) {
      status.textContent = describe(error);
      logout.disabled = false;
    }
  });
  accountMenu.append(menu, settings, signIn, logout);
  bar.append(current, status, needs, accountMenu);
  shell.append(brand, nav);
  document.body.prepend(skip, shell, bar);

  const link = ([path, zh, en]) => {
    const a = document.createElement('a');
    a.href = '/' + path;
    a.textContent = text(zh, en);
    if (path === page) a.setAttribute('aria-current', 'page');
    return a;
  };
  let count = null;
  let preferencesLoaded = false;
  const setupAdvice = /** @type {HTMLElement|null} */ (document.querySelector('[data-console-setup]'));
  let finishedSetup = false;
  const syncPreferences = async () => {
    if (preferencesLoaded) return;
    try {
      const preference = await request('/api/account/preferences');
      preferencesLoaded = true;
      if (preference.theme || preference.language) {
        document.dispatchEvent(new CustomEvent('console-set-preferences',{
          detail:{theme:preference.theme,lang:preference.language,localOnly:true}
        }));
      }
      if (setupAdvice) setupAdvice.hidden = finishedSetup || Boolean(preference.setupHidden);
    } catch { /* Browser defaults remain available. */ }
  };
  document.addEventListener('console-set-preferences', async event => {
    if (!(event instanceof CustomEvent) || !account || event.detail.localOnly) return;
    const {theme,lang} = event.detail;
    try {
      await request('/api/account/preferences',{
        method:'PUT',headers:{'X-Kiana-Account':account},body:{theme,language:lang}
      });
      update(text('已同步账号设置','Account settings synced'));
    } catch (error) { update(describe(error)); }
  });
  const updateCounter = () => {
    if (typeof navigator.setAppBadge === 'function' && count != null) {
      navigator.setAppBadge(count).catch(() => {});
    }
    needs.textContent = text('审批', 'Approvals') + (count == null ? '' : ' · ' + count);
  };
  const translate = () => {
    const title = labels.find(([path]) => path === page);
    current.textContent = title ? text(title[1], title[2]) : '';
    skip.textContent = text('跳到主要内容', 'Skip to main content');
    nav.setAttribute('aria-label', text('控制台', 'Console'));
    const primary = labels.slice(0, 3).map(link);
    const more = document.createElement('details');
    const summary = document.createElement('summary');
    summary.textContent = text('更多', 'More');
    const rest = document.createElement('div');
    rest.className = 'console-more';
    rest.append(...labels.slice(3).map(link));
    more.append(summary, rest);
    nav.replaceChildren(...primary, more);
    menu.textContent = text('账号', 'Account');
    settings.textContent = text('设置', 'Settings');
    signIn.textContent = text('登录', 'Sign in');
    signIn.href = loginHref();
    logout.textContent = text('退出登录', 'Sign out');
    updateCounter();
  };
  const keyboard = document.createElement('dialog');
  keyboard.className = 'console-palette';
  const paletteHeading = document.createElement('h2');
  paletteHeading.id = 'console-palette-title';
  keyboard.setAttribute('aria-labelledby', paletteHeading.id);
  const search = document.createElement('input');
  search.type = 'search';
  const list = document.createElement('ul');
  const close = document.createElement('button');
  close.type = 'button';
  close.addEventListener('click', () => keyboard.close());
  keyboard.append(paletteHeading, search, list, close);
  document.body.append(keyboard);
  let previousFocus;
  const filterLinks = () => {
    const filter = search.value.trim().toLocaleLowerCase();
    list.replaceChildren(...labels.filter(row => row.some(word => word.toLocaleLowerCase().includes(filter)))
      .map(row => {
        const item = document.createElement('li');
        item.append(link(row));
        return item;
      }));
  };
  search.addEventListener('input', filterLinks);
  keyboard.addEventListener('keydown', event => {
    if (event.key === 'Escape') {
      event.preventDefault();
      keyboard.close();
    }
  });
  keyboard.addEventListener('close', () => previousFocus?.focus());
  const paletteButton = document.createElement('button');
  paletteButton.type = 'button';
  const openPalette = () => {
    previousFocus = document.activeElement;
    paletteHeading.textContent = text('跳转页面','Jump to page');
    search.setAttribute('aria-label', text('搜索页面','Search pages'));
    close.textContent = text('关闭','Close');
    search.value = '';
    filterLinks();
    keyboard.showModal();
    search.focus();
  };
  paletteButton.textContent = '⌕';
  paletteButton.setAttribute('aria-label',text('跳转页面','Jump to page'));
  paletteButton.title = 'Ctrl / ⌘ + K';
  paletteButton.addEventListener('click', openPalette);
  bar.insertBefore(paletteButton, accountMenu);
  document.addEventListener('keydown', event => {
    if (!(event.ctrlKey || event.metaKey) || event.key.toLowerCase() !== 'k') return;
    const opened = document.querySelector('dialog[open]');
    if (opened && opened !== keyboard) return;
    event.preventDefault();
    if (keyboard.open) keyboard.close();
    else openPalette();
  });
  const update = value => {
    if (status.textContent !== value) status.textContent = value;
  };
  const refresh = async () => {
    const token = ++generation;
    // A local origin can still respond when the browser reports no network.
    if (!navigator.onLine) update(text('离线', 'Offline'));
    try {
      const result = await accountStatus();
      if (token !== generation) return;
      if (account !== result.accountId) preferencesLoaded = false;
      account = result.accountId;
      void syncPreferences();
      logout.hidden = false;
      signIn.hidden = true;
      update(text('已连接', 'Connected'));
      if (page === 'pm') return;
      const desk = await request('/api/pm');
      if (token !== generation) return;
      count = approvalCount(desk);
      finishedSetup = !!desk.tickets?.some(row => ['accepted','accepted_manual'].includes(row.state));
      if (setupAdvice && finishedSetup) setupAdvice.hidden = true;
      updateCounter();
    } catch (error) {
      if (token !== generation) return;
      if (error.status === 401) {
        account = undefined;
        count = null;
        logout.hidden = true;
        signIn.hidden = false;
        updateCounter();
      }
      update(describe(error));
    }
  };
  document.addEventListener('console-approvals', event => {
    if (!(event instanceof CustomEvent)) return;
    count = approvalCount(event.detail);
    updateCounter();
  });
  document.addEventListener('console-preferences', translate);
  window.addEventListener('online', refresh);
  window.addEventListener('offline', refresh);
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible' && Date.now() - refreshAt > 10000) {
      refreshAt = Date.now();
      refresh();
    }
  });
  for (const login of document.querySelectorAll('a[href="/api/auth/github"]')) login.setAttribute('href',loginHref());
  translate();
  update(text('连接中…', 'Connecting…'));
  refresh();
  if ('serviceWorker' in navigator && page !== 'pm') {
    navigator.serviceWorker.register('/console-offline.js',{scope:'/',updateViaCache:'none'}).catch(() => {});
  }
}

export function approvalCount(desk) {
  if (!Array.isArray(desk?.tickets)) return null;
  return desk.tickets.filter(row => !!row.attention || (Array.isArray(row.approvals) && row.approvals.length > 0)).length;
}
