import {accountStatus,describe,loginHref,request} from './console-api.js';

const id = name => document.getElementById(name);
const text = (zh,en) => document.documentElement.lang === 'en' ? en : zh;
let account;
let snapshot;
let loading = false;
let lastStatus = '';
let timer;
let chosenProject = '';

const validAlias = alias => typeof alias === 'string' && /^[A-Za-z0-9][A-Za-z0-9_-]{0,39}$/u.test(alias);
// Same read eligibility as Device::permits(Access::Read, false) in kiana-pm-core routing.rs.
const canRead = device => Boolean(device?.online) && device.ceiling?.capabilities?.includes('filesystem') === true;
const aliasesOf = device => Array.isArray(device?.ceiling?.projects) ? device.ceiling.projects.filter(validAlias) : [];

function step4State(devices, projects, selected) {
  const noReady = text('当前没有可接只读首单的设备：需要在线、具备文件读取（filesystem）能力并开放该项目的设备；只有 shell 能力或已离线都不行。',
    'Not ready for a read-only first task: need an online device with filesystem capability offering this project; shell-only or offline devices do not count.');
  if (!selected) {
    if (projects.length === 0) {
      return {
        command: 'kiana daemon --executor --allow-root . --project gallery',
        details: text('示例命令（尚无已登记项目，gallery 是示例别名）。先登记项目，再进入对应项目目录运行并保持在线。',
          'Example command (no project registered yet; gallery is an example alias). Register a project first, then run it from its directory and leave it online.'),
        availability: text('当前没有可接只读首单的项目。', 'No project can accept a read-only first task yet.')
      };
    }
    return {
      command: '',
      details: text('登记了多个项目，请选择要接单的项目。选定后命令需在对应别名登记时所在的项目目录运行。',
        'Multiple projects are registered. Choose the project for your first task, then run the command in that alias’s registered directory.'),
      availability: text('尚未选择项目，暂不显示当前可接单提示。', 'Choose a project to see whether it can accept a read-only task now.')
    };
  }
  const ready = devices.filter(device => canRead(device) && aliasesOf(device).includes(selected));
  const names = [...new Set(ready.map(device => device.name || device.id).filter(Boolean))];
  return {
    command: 'kiana daemon --executor --allow-root . --project ' + selected,
    details: text('进入登记别名 ' + selected + ' 时所在的项目目录运行（网页只知道别名、不知道目录路径），并保持在线。',
      'Run from the project directory where you registered alias ' + selected + ' (the page only knows the alias, not its path) and leave it online.'),
    availability: ready.length
      ? text('当前可接只读首单：' + selected + '（设备：' + names.join('、') + '）。',
        'Ready for a read-only first task: ' + selected + ' (devices: ' + names.join(', ') + ').')
      : noReady
  };
}

function list(desk, deviceList) {
  const devices = Array.isArray(deviceList?.devices) ? deviceList.devices : [];
  const tickets = desk?.tickets;
  const paired = devices.length > 0;
  const projects = [...new Set(devices.flatMap(aliasesOf))].sort();
  const linked = devices.some(device => aliasesOf(device).length > 0 || device.ceiling?.projects?.length > 0);
  const selected = projects.length === 1 ? projects[0] : projects.includes(chosenProject) ? chosenProject : '';
  const finished = Array.isArray(tickets) && tickets.some(ticket =>
    ticket.access === 'read' && !ticket.network && ['accepted','accepted_manual'].includes(ticket.state));
  const online = devices.some(device => canRead(device) && aliasesOf(device).length > 0);
  const step4 = step4State(devices, projects, selected);
  return {
    projects,
    selected,
    step4,
    rows: [
      [paired,text('安装终端','Install the terminal'),text('安装后可在终端打开登录流程。','Open the sign-in flow after installing the terminal.'),'/welcome#install'],
      [paired,text('配对设备','Pair a device'),text('在终端运行 kiana login --device-code，再核对验证码。','Run kiana login --device-code and review the pairing code.'),'/pair'],
      [linked,text('登记项目','Register a project'),projects.length
        ? text('已登记项目：' + projects.join('、') + '。新项目目录里运行 kiana work link <别名>（如 kiana work link gallery）登记。',
          'Registered projects: ' + projects.join(', ') + '. Run kiana work link <alias> (for example kiana work link gallery) in a new project directory to register it.')
        : text('在项目目录运行 kiana work link gallery（gallery 为示例别名，请换成你的项目别名）。',
          'Run kiana work link gallery from the project directory (gallery is an example alias; use your own).')],
      [online,text('启动只读执行者','Start a read-only executor'),step4.details],
      [finished,text('完成第一个只读任务','Complete your first read-only task'),text('打开管家，请它在当前项目检查 README.md 是否存在，再在记录中查看验收。',
        'Ask the assistant to check whether README.md exists in the project, then review the result in the history.'),'/pm']
    ]
  };
}

function renderStep4(card, state) {
  card.querySelector('#setup-project-wrap')?.remove();
  card.querySelector('#setup-command')?.remove();
  card.querySelector('#setup-availability')?.remove();
  if (state.projects.length > 1) {
    const label = document.createElement('label');
    label.id = 'setup-project-wrap';
    label.textContent = text('选择项目：','Project: ');
    const select = document.createElement('select');
    select.id = 'setup-project';
    const placeholder = document.createElement('option');
    placeholder.value = '';
    placeholder.textContent = text('请选择项目','Choose a project');
    select.append(placeholder);
    for (const project of state.projects) {
      const option = document.createElement('option');
      option.value = project;
      option.textContent = project;
      select.append(option);
    }
    select.value = state.selected;
    select.addEventListener('change', () => {
      chosenProject = select.value;
      render();
      id('setup-project')?.focus();
    });
    label.append(select);
    card.append(label);
  }
  const command = document.createElement('code');
  command.id = 'setup-command';
  command.style.overflowWrap = 'anywhere';
  command.textContent = state.step4.command || text('请先选择项目','Choose a project above');
  const availability = document.createElement('div');
  availability.id = 'setup-availability';
  availability.textContent = state.step4.availability;
  card.append(command,availability);
}

function render() {
  id('heading').textContent = text('首次使用','Get started');
  id('signin').textContent = text('登录','Sign in');
  id('signin').href = loginHref();
  id('hide-setup').textContent = text('关闭引导','Hide setup');
  id('model-path').textContent = text('只想使用托管模型','Use hosted models only');
  if (!snapshot) return;
  const state = list(...snapshot);
  const rows = state.rows;
  const status = rows.every(row => row[0])
    ? text('首次任务已经验收。','Your first task is accepted.')
    : text('进度来自当前账号，每隔几秒更新。','Account progress updates every few seconds.');
  if (status !== lastStatus) id('setup-status').textContent = lastStatus = status;
  id('steps').replaceChildren(...rows.map(([done,title,details,link], index) => {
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
    if (index === 3) renderStep4(item, state);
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
    const changed = !snapshot || JSON.stringify(list(...snapshot)) !== JSON.stringify(list(...next));
    snapshot = next;
    if (changed) render();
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
