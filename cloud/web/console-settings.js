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

id('resume-setup').addEventListener('click',async event => {
  event.preventDefault();
  try {
    const account = await accountStatus();
    await request('/api/account/preferences',{method:'PUT',headers:{'X-Kiana-Account':account.accountId},body:{setupHidden:false}});
  } catch { /* Setup remains directly reachable. */ }
  location.href = '/setup';
});
