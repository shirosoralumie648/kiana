import {accountStatus,request} from './console-api.js';
const id = key => document.getElementById(key);
const root = document.documentElement;
const theme = /** @type {HTMLSelectElement} */ (id('theme'));
const lang = /** @type {HTMLSelectElement} */ (id('language'));
function render() {
  const english = root.lang === 'en';
  id('settings-heading').textContent = english ? 'Settings' : '设置';
  id('resume-setup').textContent = english ? 'Reopen setup guide' : '重新打开引导';
  id('manage-keys').textContent = english ? 'API keys' : 'API 密钥';
  id('appearance').textContent = english ? 'Appearance' : '外观';
  id('theme-label').textContent = english ? 'Theme' : '主题';
  id('language-label').textContent = english ? 'Language' : '语言';
  id('web-search-legend').textContent = english ? 'Web search' : '联网搜索';
  id('web-search-label').textContent = english ? 'Allow hosted models to search the web' : '允许托管模型联网搜索';
  id('web-search-note').textContent = english
    ? 'When off, requests that use web search are rejected. Search terms are sent to the selected model provider; Kiana records only search counts and cost, not search terms, URLs or results.'
    : '关闭后，带联网搜索的请求会被拒绝。搜索词会发给所选模型服务商，Kiana 只记录搜索次数和费用，不保存搜索词、网址和结果。';
  const labels = english ? ['System','Light','Dark'] : ['跟随系统','浅色','深色'];
  labels.forEach((label,index) => {theme.options[index].textContent = label;});
  theme.value = root.dataset.themeChoice;
  lang.value = root.lang;
}
const change = detail => document.dispatchEvent(new CustomEvent('console-set-preferences',{detail}));
theme.addEventListener('change', () => change({theme:theme.value}));
lang.addEventListener('change', () => change({lang:lang.value}));
document.addEventListener('console-preferences', render);
render();

const webSearch = /** @type {HTMLInputElement} */ (id('web-search'));
const webSearchStatus = id('web-search-status');
async function loadWebSearch() {
  try {
    const account = await accountStatus();
    const preference = await request('/api/account/preferences',{headers:{'X-Kiana-Account':account.accountId}});
    webSearch.checked = !preference.webSearchDisabled;
  } catch { /* Unauthenticated pages keep the default on state. */ }
}
webSearch.addEventListener('change', async () => {
  webSearchStatus.textContent = '';
  try {
    const account = await accountStatus();
    await request('/api/account/preferences',{method:'PUT',headers:{'X-Kiana-Account':account.accountId},
      body:{webSearchDisabled:!webSearch.checked}});
    webSearchStatus.textContent = root.lang === 'en' ? 'Saved.' : '已保存。';
  } catch (error) {
    webSearch.checked = !webSearch.checked;
    webSearchStatus.textContent = root.lang === 'en' ? 'Could not save. Sign in and try again.' : '保存失败，请登录后重试。';
  }
});
void loadWebSearch();

id('resume-setup').addEventListener('click',async event => {
  event.preventDefault();
  try {
    const account = await accountStatus();
    await request('/api/account/preferences',{method:'PUT',headers:{'X-Kiana-Account':account.accountId},body:{setupHidden:false}});
  } catch { /* Setup remains directly reachable. */ }
  location.href = '/setup';
});
