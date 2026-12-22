import {accountStatus,describe,loginHref,request} from './console-api.js';

const id = name => document.getElementById(name);
const text = (zh,en) => document.documentElement.lang === 'en' ? en : zh;
let account;
let snapshot;
let loading = false;
let lastStatus = '';
let timer;

function list(desk, deviceList) {
  const devices = deviceList?.devices;
  const tickets = desk?.tickets;
  const paired = Array.isArray(devices) && devices.length > 0;
  const linked = paired && devices.some(device => device.ceiling.projects.length > 0);
  const online = paired && devices.some(device => device.online && device.ceiling.projects.length && device.ceiling.capabilities.length);
  const finished = Array.isArray(tickets) && tickets.some(ticket =>
    ticket.access === 'read' && !ticket.network && ticket.state === 'accepted');
  return [
    [paired,text('安装终端','Install the terminal'),text('安装后可在终端打开登录流程。','Open the sign-in flow after installing the terminal.'),'/welcome#install'],
    [paired,text('配对设备','Pair a device'),text('在终端运行 kiana login --device-code，再核对验证码。','Run kiana login --device-code and review the pairing code.'),'/pair'],
    [linked,text('登记项目','Register a project'),text('在项目目录运行 kiana work link gallery。','Run kiana work link gallery from the project directory.')],
    [online,text('启动只读执行者','Start a read-only executor'),text('在已登记目录运行 kiana daemon --executor --allow-root . --project gallery，并保持在线。',
      'From the registered directory run kiana daemon --executor --allow-root . --project gallery and leave it online.')],
    [finished,text('完成第一个只读任务','Complete your first read-only task'),text('打开管家，请它在当前项目检查 README.md 是否存在，再在记录中查看验收。',
      'Ask the assistant to check whether README.md exists in the project, then review the result in the history.'),'/pm']
  ];
}
function render() {
  id('heading').textContent = text('首次使用','Get started');
  id('signin').textContent = text('登录','Sign in');
  id('signin').href = loginHref();
  id('hide-setup').textContent = text('关闭引导','Hide setup');
  id('model-path').textContent = text('只想使用托管模型','Use hosted models only');
  if (!snapshot) return;
  const rows = list(...snapshot);
  const status = rows.every(row => row[0])
    ? text('首次任务已经验收。','Your first task is accepted.')
    : text('进度来自当前账号，每隔几秒更新。','Account progress updates every few seconds.');
  if (status !== lastStatus) id('setup-status').textContent = lastStatus = status;
  id('steps').replaceChildren(...rows.map(([done,title,details,link]) => {
    const item = document.createElement('li');
    item.className = 'console-card';
    const heading = document.createElement('h2');
    heading.textContent = (done ? text('已完成 · ','Done · ') : '') + title;
    const note = document.createElement('div');
    note.textContent = details;
    item.append(heading,note);
    if (link && !done) {
      const action = document.createElement('a');
      action.href = link;
      action.textContent = text('打开','Open') + ' ' + title;
      item.append(action);
    }
    return item;
  }));
}
async function refresh() {
  if (loading || document.hidden) return;
  loading = true;
  try {
    const auth = await accountStatus();
    account = auth.accountId;
    const [desk,devices] = await Promise.all([request('/api/pm'),request('/api/devices')]);
    const next = [desk,devices];
    id('signin').hidden = true;
    id('hide-setup').hidden = false;
    if (!snapshot || JSON.stringify(list(...snapshot)) !== JSON.stringify(list(...next))) {
      snapshot = next;
      render();
    }
  } catch (error) {
    snapshot = null;
    id('steps').replaceChildren();
    id('setup-status').textContent = lastStatus = describe(error);
    id('signin').hidden = error.status !== 401;
    id('hide-setup').hidden = true;
  } finally {
    loading = false;
    clearTimeout(timer);
    timer = setTimeout(refresh, 5000);
  }
}
id('hide-setup').addEventListener('click',async () => {
  try {
    await request('/api/account/preferences',{method:'PUT',headers:{'X-Kiana-Account':account},body:{setupHidden:true}});
    location.href = '/overview';
  } catch (error) { id('setup-status').textContent = describe(error); }
});
document.addEventListener('console-preferences',render);
window.addEventListener('online',refresh);
document.addEventListener('visibilitychange',refresh);
render();
refresh();
