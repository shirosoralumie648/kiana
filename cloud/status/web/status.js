const labels = {gateway: '推理网关', assistant: '管家', relay: '中继', backups: '备份'};
const dependencies = {d1:'账号数据库', catalog:'模型目录', backups:'备份对象存储', relay:'中继存储', upstream:'上游模型'};
const states = {operational: '正常', degraded: '性能下降', unavailable: '不可用', unknown: '未知'};
const checked = document.querySelector('#checked');
const format = new Intl.DateTimeFormat('zh-CN', {dateStyle:'short', timeStyle:'short'});
const item = (tag, text, container) => {
  const node = document.createElement(tag);
  node.textContent = text;
  container.append(node);
};
try {
  const response = await fetch('./summary.json', {cache:'no-store'});
  if (!response.ok) throw Error('status unavailable');
  const summary = await response.json();
  checked.textContent = summary.checkedAt ? '最近检查 ' + format.format(summary.checkedAt) : '等待首次检查';
  for (const [container, names, values] of [
    ['#components', labels, summary.current], ['#dependencies', dependencies, summary.dependencies],
  ]) {
    for (const [name, label] of Object.entries(names)) {
      item('dt', label, document.querySelector(container));
      item('dd', states[values?.[name]] ?? states.unknown, document.querySelector(container));
    }
  }
  for (const event of summary.history) {
    if (!labels[event.component] || !states[event.state]) continue;
    item('li', format.format(event.at) + ' · ' + labels[event.component] + ' · ' + states[event.state],
      document.querySelector('#history'));
  }
} catch {
  checked.textContent = '暂时无法获取状态';
}
