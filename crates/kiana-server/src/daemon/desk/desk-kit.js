// Shared by the loopback and signed-in Work clients. Keep credentials,
// networking and actions in their respective entry points.
'use strict';
const $ = selector => document.querySelector(selector);
const node = (tag, text, cls) => {
  const item = document.createElement(tag);
  if (text !== undefined) item.textContent = text;
  if (cls) item.className = cls;
  return item;
};
const states = {
  queued: '待接单', waiting: '等待前置', running: '执行中',
  accepted: '已验收', accepted_manual: '已验收（人工）', cancelled: '已取消', needs_review: '待核对', reworked: '已退回返工', failed: '派工失败', outdated: '已过期',
};
const checks = {passed: '通过', failed: '未通过', unverified: '尚未验证'};
function greet() {
  const now = new Date();
  const h = now.getHours();
  $('#greeting').textContent = h < 6 ? '夜深了' : h < 12 ? '早上好' : h < 18 ? '下午好' : '晚上好';
  $('#date').textContent = new Intl.DateTimeFormat('zh-CN', {month:'long', day:'numeric', weekday:'long'}).format(now);
}
function pair(question, answer, stopping = false) {
  const row = node('article');
  if (question != null) row.append(node('div', question, 'user'));
  row.append(node('div', 'Kiana', 'signature'));
  if (answer == null) {
    row.append(node('p', stopping ? '正在停止…' : '正在处理…', 'answer wait'));
  } else {
    row.append(node('div', answer, 'answer'));
  }
  return row;
}
