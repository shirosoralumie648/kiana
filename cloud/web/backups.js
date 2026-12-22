import {accountStatus,describe,loginHref,request} from './console-api.js';
import {confirmAction,showState} from './console-components.js';

const id = key => document.getElementById(key);
const text = (zh,en) => document.documentElement.lang === 'en' ? en : zh;
const status = id('status');
let account;
let items = [];
let snapshot;
let inFlight = false;

const format = value => new Intl.NumberFormat(document.documentElement.lang).format(value);
const bytes = value => value < 1024 ? format(value) + ' B'
  : new Intl.NumberFormat(document.documentElement.lang,{maximumFractionDigits:1}).format(value/1024/1024)
    + ' MiB';
const displayedTime = stamp => new Intl.DateTimeFormat(document.documentElement.lang,
  {dateStyle:'medium',timeStyle:'short'}).format(new Date(stamp));

function render() {
  const labels = [
    ['backup-title','加密备份','Encrypted backups'],['capacity-title','备份容量','Backup storage'],
    ['records-title','备份记录','Backups'],['refresh','刷新记录','Refresh'],['more','加载更多','Load more'],
    ['reset-vault','清空备份','Erase all backups'],['recovery-title','更换设备或丢失密钥','Moving devices or lost your recovery key?']
  ];
  for (const [key,zh,en] of labels) id(key).textContent = text(zh,en);
  id('recovery').textContent = text(
    '从原设备导出恢复密钥并离线保管。丢失密钥后，云端无法恢复旧数据。确认清空后，请在设备上运行 kiana backup key rotate <旧密钥归档文件> --confirm-empty-cloud，再运行 kiana backup now。默认保留所有备份，支持手动删除。',
    'Export the recovery key from the original device and keep it offline. If the key is lost, the cloud cannot recover old backups. To start over, erase existing backups, run kiana backup key rotate <old-key-archive> --confirm-empty-cloud, then run kiana backup now. Backups are retained until you remove them.');
  for (const key of ['capacity','reset-vault','records','more','retention']) id(key).hidden = !snapshot;
  if (!snapshot) return;
  id('retention-label').textContent = text('每个会话保留的完整版本','Complete versions retained per session');
  id('keep-versions').options[0].textContent = text('保留全部','Keep all');
  id('keep-versions').value = snapshot.maxVersions;
  id('save-retention').textContent = text('保存','Save');
  id('records').hidden = !items.length;
  id('more').hidden = !snapshot.more;
  id('reset-vault').hidden = !items.length;
  const capacity = id('capacity-meter');
  capacity.max = snapshot.limitBytes;
  capacity.value = snapshot.usedBytes;
  id('capacity-text').textContent = bytes(snapshot.usedBytes) + ' / ' + bytes(snapshot.limitBytes);
  const completed = text('完整 ', 'Complete ') + format(snapshot.completed);
  const incomplete = text('未完成 ', 'Incomplete ') + format(snapshot.incomplete);
  const latest = snapshot.latestSuccessAt ? displayedTime(snapshot.latestSuccessAt) : text('无记录','None');
  id('backup-count').textContent = completed + ' · ' + incomplete + ' · ' + text('最近成功 ', 'Last successful ') + latest;
  const warning = id('capacity-warning');
  warning.hidden = snapshot.usedBytes < snapshot.limitBytes * .8;
  warning.textContent = text('已使用至少 80% 的容量，可删除旧备份释放空间。','At least 80% full. Remove old backups to free space.');
  id('backups').replaceChildren(...items.map(item => {
    const li = document.createElement('li');
    const time = document.createElement('time');
    const stamp = new Date(item.updatedAt);
    time.dateTime = stamp.toISOString();
    time.textContent = displayedTime(stamp);
    const remove = document.createElement('button');
    remove.type = 'button';
    remove.textContent = text('删除','Delete');
    remove.setAttribute('aria-label',text('删除备份 ','Delete backup ') + time.textContent);
    remove.addEventListener('click', () => erase(item.id));
    li.append(time,' · ' + (item.complete ? text('完整','Complete') : text('未完成','Incomplete'))
      + ' · ' + bytes(item.bytes) + ' ', remove);
    return li;
  }));
}

function signIn() {
  const link = document.createElement('a');
  link.href = loginHref();
  link.textContent = text('重新登录','Sign in again');
  status.append(link);
}

async function load(append=false) {
  if (inFlight) return;
  inFlight = true;
  showState(status,'loading');
  try {
    account = (await accountStatus()).accountId;
    snapshot = await request('/api/backups/manage',{query:{after:append ? items.length : 0}});
    items = [...(append ? items : []), ...snapshot.items];
    if (items.length) status.replaceChildren();
    else showState(status,'empty',text('还没有备份，可以从终端运行备份。','No backups yet. Start a backup from your terminal.'));
  } catch (error) {
    items = [];
    snapshot = null;
    showState(status,error.status === 401 ? 'expired' : error.code === 'offline' ? 'offline' : 'error',describe(error),()=>load());
    if (error.status === 401) signIn();
  } finally {
    inFlight = false;
    render();
  }
}

async function erase(key) {
  if (!snapshot.recentLogin) {
    showState(status,'expired',text('请重新登录后再删除。','Sign in again before deleting backups.'));
    signIn();
    return;
  }
  const all = key === 'all';
  const confirmed = await confirmAction({
    title:all ? text('清空所有备份？','Erase all backups?') : text('删除这份备份？','Delete this backup?'),
    message:all ? text('旧备份将永久删除。之后可用新密钥上传，新密钥无法恢复旧数据。','All backups will be permanently erased. You can upload with a new key, but it cannot recover old data.')
      : text('删除后无法找回此备份。','This backup cannot be recovered after deletion.'),
    confirmLabel:all ? text('永久清空','Erase permanently') : text('永久删除','Delete permanently')
  });
  if (!confirmed) return;
  try {
    await request('/api/backups/manage/'+key,{method:'DELETE',
      headers:{'X-Kiana-Account':account},body:{confirm:all ? 'reset' : 'delete'}});
    await load();
  } catch (error) {
    showState(status,'error',error.code === 'backup_fresh_login_required'
      ? text('请重新登录后再删除。','Sign in again before deleting backups.') : describe(error));
    if (error.code === 'backup_fresh_login_required') signIn();
  }
}

id('refresh').addEventListener('click',()=>load());
id('more').addEventListener('click',()=>load(true));
id('reset-vault').addEventListener('click',()=>erase('all'));
window.addEventListener('online',()=>load());
document.addEventListener('console-preferences',render);
render();
load();

id('save-retention').addEventListener('click',async () => {
  const maxVersions = Number(id('keep-versions').value);
  if (maxVersions > 0 && !await confirmAction({
    title:text('启用自动清理？','Enable automatic retention?'),
    message:text('超过保留数量的完整旧版本会永久删除。未标记的旧格式版本仍保留。',
      'Complete versions beyond this limit are permanently removed. Untagged backups remain.'),
    confirmLabel:text('应用保留策略','Apply retention')
  })) return;
  try {
    await request('/api/backups/manage/retention',{method:'PUT',
      headers:{'X-Kiana-Account':account},body:{maxVersions}});
    await load();
  } catch (error) {
    showState(status,'error',error.code === 'backup_fresh_login_required'
      ? text('请重新登录后再保存。','Sign in again before saving.') : describe(error));
    if (error.code === 'backup_fresh_login_required') signIn();
  }
});
