import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { test } from 'node:test';

const {
  DEFAULT_TITLE,
  addTab,
  autoTitle,
  closeTab,
  emptyStore,
  ensureConversation,
  filterConversations,
  findConversation,
  mergeHostSessions,
  parseStore,
  removeConversation,
  renameConversation,
  serializeStore,
  setArchived,
} = createRequire(import.meta.url)('../extension/out/conversations.js');

test('自动标题压缩空白、截断到 40 个字符并保留自定义标题', () => {
  assert.equal(autoTitle('  帮我   修一下\nIDE 的标签页  '), '帮我 修一下 IDE 的标签页');
  assert.equal(autoTitle(''), DEFAULT_TITLE);
  const long = autoTitle('一'.repeat(80));
  assert.equal(long.length, 40);
  assert.ok(long.endsWith('…'));
  const store = emptyStore();
  ensureConversation(store, 's1', 10);
  assert.equal(renameConversation(store, 's1', '  自定义   标题 ', 20), true);
  const record = findConversation(store, 's1');
  assert.equal(record.title, '自定义 标题');
  assert.equal(record.customTitle, true);
  assert.equal(renameConversation(store, 's1', '   ', 30), false);
  assert.equal(record.title, '自定义 标题');
});

test('持久化解析容错：坏数据忽略、重复去重、活动标签回退', () => {
  assert.deepEqual(parseStore(undefined), emptyStore());
  assert.deepEqual(parseStore('broken'), emptyStore());
  const parsed = parseStore({
    version: 1,
    items: [
      { id: 'a', title: 'A', updatedAt: 5, customTitle: true },
      { id: 'a', title: '重复' },
      { id: '' },
      null,
      { id: 'b', title: '', archived: true },
    ],
    tabs: ['b', 'missing', 'a', 'b'],
    active: 'missing',
  });
  assert.deepEqual(
    parsed.items.map((item) => item.id),
    ['a', 'b'],
  );
  assert.equal(parsed.items[0].title, 'A');
  assert.equal(parsed.items[1].title, DEFAULT_TITLE);
  assert.equal(parsed.items[1].status, 'archived');
  assert.deepEqual(parsed.tabs, ['b', 'a']);
  assert.equal(parsed.active, 'b');
  const round = parseStore(serializeStore(parsed));
  assert.deepEqual(round, parsed);
});

test('标签最多 8 个，关闭当前标签切到相邻标签，归档移出标签', () => {
  const store = emptyStore();
  for (let i = 0; i < 10; i++) {
    ensureConversation(store, 's' + i, i + 1);
    addTab(store, 's' + i);
  }
  assert.equal(store.tabs.length, 8);
  assert.equal(store.active, 's9');
  assert.ok(!store.tabs.includes('s0'));
  assert.ok(!store.tabs.includes('s1'));
  closeTab(store, 's9');
  assert.equal(store.active, 's8');
  assert.ok(!store.tabs.includes('s9'));
  setArchived(store, 's8', true, 100);
  assert.equal(findConversation(store, 's8').archived, true);
  assert.ok(!store.tabs.includes('s8'));
  assert.notEqual(store.active, 's8');
  removeConversation(store, 's8');
  assert.equal(findConversation(store, 's8'), undefined);
});

test('合并 Host 会话列表保留自定义标题，并把终端会话标出来', () => {
  const store = emptyStore();
  ensureConversation(store, 's1', 1);
  renameConversation(store, 's1', '我的标题', 2);
  ensureConversation(store, 's2', 3);
  const added = mergeHostSessions(
    store,
    [
      { session_id: 's1', name: 'Host 标题', created_at_ms: 1, updated_at_ms: 50 },
      { session_id: 's2', name: '终端起的', created_at_ms: 2, updated_at_ms: 40 },
      { session_id: 's3', name: '', created_at_ms: 5, updated_at_ms: 60 },
    ],
    100,
  );
  assert.equal(findConversation(store, 's1').title, '我的标题');
  assert.equal(findConversation(store, 's2').title, '终端起的');
  assert.equal(findConversation(store, 's2').customTitle, true);
  assert.equal(findConversation(store, 's3').source, 'terminal');
  assert.equal(findConversation(store, 's3').title, DEFAULT_TITLE);
  assert.equal(added.length, 1);
  assert.deepEqual(
    added.map((item) => item.id),
    ['s3'],
  );
});

test('1000 条历史搜索不卡顿，默认隐藏归档并按更新时间倒序', () => {
  const items = [];
  for (let i = 0; i < 1000; i++) {
    items.push({
      id: 's' + i,
      title: (i % 10 === 0 ? '修复登录 ' : '重构模块 ') + i,
      customTitle: false,
      createdAt: i,
      updatedAt: 1000 - i,
      changedFiles: i % 4,
      status: i % 50 === 0 ? 'archived' : 'idle',
      archived: i % 50 === 0,
      source: i % 7 === 0 ? 'terminal' : 'ide',
      sessionPath: undefined,
      parentId: undefined,
      contextTokens: undefined,
    });
  }
  const started = performance.now();
  const all = filterConversations(items, '', false);
  const matched = filterConversations(items, '登录', false);
  const byId = filterConversations(items, 'S99', true);
  const elapsed = performance.now() - started;
  assert.equal(all.length, 1000 - 20);
  assert.ok(all.every((item) => !item.archived));
  assert.equal(all[0].id, 's1');
  assert.equal(all.at(-1).id, 's999');
  assert.ok(matched.length > 0 && matched.every((item) => item.title.includes('登录')));
  assert.ok(byId.some((item) => item.id === 's990'));
  assert.ok(elapsed < 100, '1000 条过滤耗时过长：' + elapsed.toFixed(1) + 'ms');
});
