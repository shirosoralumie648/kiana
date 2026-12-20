const el = id => document.getElementById(id);
const records = el('backups');
async function reload(append = false) {
  el('refresh').disabled = el('more').disabled = true;
  el('login').hidden = true;
  if (!append) {
    records.replaceChildren();
    el('records').hidden = el('more').hidden = true;
  }
  try {
    const result = await fetch('/api/backups?after=' + records.children.length, {cache:'no-store'});
    if (result.status === 401) {
      el('status').textContent = '登录后可查看这个账号保存的备份。';
      el('login').hidden = false;
      records.replaceChildren();
      el('records').hidden = el('more').hidden = true;
      return;
    }
    if (!result.ok) throw new Error();
    const {items, more} = await result.json();
    for (const row of items) {
      const li = document.createElement('li');
      const time = document.createElement('time');
      const stamp = new Date(row.updatedAt);
      time.dateTime = stamp.toISOString();
      time.textContent = stamp.toLocaleString('zh-CN', {hour12:false});
      li.append(time);
      records.append(li);
    }
    const count = records.children.length;
    el('more').hidden = !more;
    el('records').hidden = !count;
    el('status').textContent = count ? '已显示 ' + count + ' 份完整备份。' :
      '暂时没有完整备份。可在终端使用 kiana backup status 检查进度。';
  } catch {
    el('status').textContent = '暂时无法读取备份时间，请稍后重试。';
  } finally {
    el('refresh').disabled = el('more').disabled = false;
  }
}
el('refresh').addEventListener('click', () => reload());
el('more').addEventListener('click', () => reload(true));
reload();
