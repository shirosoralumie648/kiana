import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import { chromium } from 'playwright';

const media = new URL('../extension/media/', import.meta.url);

test(
  'multi-conversation controls keep drafts per conversation and handle 1000 history items',
  {
    skip: !process.env.KIANA_CHROME,
    timeout: 30000,
  },
  async (t) => {
    const server = createServer(async (request, response) => {
      const name = request.url.slice(1) || 'index.html';
      const body = await readFile(new URL(name, media), 'utf8').catch(() => '');
      const type = { js: 'text/javascript', css: 'text/css', html: 'text/html' }[name.split('.').pop()];
      response.setHeader('Content-Type', (type ?? 'text/plain') + '; charset=utf-8');
      response.end(
        name === 'index.html'
          ? body.replaceAll('$CSP', "'self'").replaceAll('$NONCE', 'test').replaceAll('$MEDIA/', '/')
          : body,
      );
    });
    await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
    t.after(() => server.close());
    const browser = await chromium.launch({ executablePath: process.env.KIANA_CHROME, headless: true });
    t.after(() => browser.close());
    const page = await browser.newPage({ viewport: { width: 380, height: 620 } });
    page.setDefaultTimeout(5000);
    await page.addInitScript(() => {
      window.outgoing = [];
      window.acquireVsCodeApi = () => ({ postMessage: (message) => outgoing.push(message) });
    });
    await page.goto('http://127.0.0.1:' + server.address().port);
    // postMessage 是异步派发：发完 state 再发一条哨兵，等哨兵到达才 resolve，
    // 保证 evaluate 返回时 panel 的 message 监听器已经把 state 处理完。
    const show = (changes) =>
      page.evaluate(
        (state) =>
          new Promise((resolve) => {
            window.addEventListener('message', function done(event) {
              if (event.data?.action === '__state_applied__') {
                window.removeEventListener('message', done);
                resolve();
              }
            });
            window.postMessage({ action: 'state', ...state }, '*');
            window.postMessage({ action: '__state_applied__' }, '*');
          }),
        {
          mode: 'agent',
          scope: 'one',
          ready: true,
          folder: 'Alpha',
          projects: [],
          model: 'local-chat',
          settings: [],
          messages: [],
          approvals: [],
          changes: [],
          tickets: [],
          dialogs: [],
          partial: '',
          reviewTurns: [],
          ...changes,
        },
      );
    const outgoing = () => page.evaluate(() => window.outgoing.splice(0));
    const conversation = (id, extra = {}) => ({
      id,
      title: '对话 ' + id,
      customTitle: false,
      createdAt: 1000,
      updatedAt: 1000,
      changedFiles: 0,
      status: 'idle',
      archived: false,
      source: 'ide',
      ...extra,
    });
    const tabs = [
      { id: 's1', title: '对话 s1', status: 'idle' },
      { id: 's2', title: '对话 s2', status: 'idle' },
    ];
    const history = (items) => ({
      conversations: items,
      conversationTabs: tabs,
    });

    // 验收②：切换对话时草稿留在各自的对话里。
    await show({
      conversationId: 's1',
      activeConversation: 's1',
      ...history([conversation('s1'), conversation('s2')]),
    });
    await page.locator('#prompt').fill('草稿一');
    await show({
      conversationId: 's2',
      activeConversation: 's2',
      ...history([conversation('s1'), conversation('s2')]),
    });
    assert.equal(await page.locator('#prompt').inputValue(), '');
    await page.locator('#prompt').fill('草稿二');
    await show({
      conversationId: 's1',
      activeConversation: 's1',
      ...history([conversation('s1'), conversation('s2')]),
    });
    assert.equal(await page.locator('#prompt').inputValue(), '草稿一');
    await show({
      conversationId: 's2',
      activeConversation: 's2',
      ...history([conversation('s1'), conversation('s2')]),
    });
    assert.equal(await page.locator('#prompt').inputValue(), '草稿二');

    // 验收③：1000 条历史分页渲染，搜索只留下匹配项，打开与搜索不卡顿。
    const many = [];
    for (let i = 0; i < 1000; i++)
      many.push(
        conversation('h' + i, {
          title: '对话 ' + i + ([5, 50, 500].includes(i) ? ' needle' : ''),
          updatedAt: 1000 + i,
          archived: i === 900,
        }),
      );
    await show({
      conversationId: 's1',
      activeConversation: 's1',
      ...history(many),
    });
    const opened = await page.evaluate(() => {
      const start = performance.now();
      document.querySelector('#history').click();
      return performance.now() - start;
    });
    assert.ok(opened < 500, '打开 1000 条历史耗时 ' + opened + 'ms');
    assert.equal(await page.locator('.history-item').count(), 100);
    assert.equal(await page.locator('#historyMore').isVisible(), true);
    assert.match(await page.locator('#historyMore').innerText(), /还有 899 个/);
    await page.locator('#historyMore').click();
    assert.equal(await page.locator('.history-item').count(), 200);
    const searched = await page.evaluate(() => {
      const input = document.querySelector('#historySearch');
      const start = performance.now();
      input.value = 'needle';
      input.dispatchEvent(new Event('input', { bubbles: true }));
      return performance.now() - start;
    });
    assert.ok(searched < 500, '搜索 1000 条历史耗时 ' + searched + 'ms');
    assert.equal(await page.locator('.history-item').count(), 3);
    assert.equal(await page.locator('#historyMore').isVisible(), false);
    // 已归档的对话默认隐藏，勾选后出现。
    await page.locator('#historySearch').fill('');
    await page.locator('#historyArchived').check();
    await page.locator('#historyMore').click();
    await page.locator('#historyMore').click();
    await page.locator('#historyMore').click();
    await page.locator('#historyMore').click();
    await page.locator('#historyMore').click();
    await page.locator('#historyMore').click();
    await page.locator('#historyMore').click();
    await page.locator('#historyMore').click();
    await page.locator('#historyMore').click();
    assert.equal(await page.locator('.history-item').count(), 1000);
    assert.equal(await page.locator('.history-item[data-id="h900"]').count(), 1);
    await page.locator('#historyArchived').uncheck();
    assert.equal(await page.locator('.history-item').count(), 999);
    await page.locator('#historyClose').click();
    assert.equal(await page.locator('#conversations').isVisible(), false);
    await outgoing();

    // 新对话按钮、快捷键和标签切换。
    await page.locator('#newConversation').click();
    assert.deepEqual(await outgoing(), [{ action: 'newConversation', scope: 'one' }]);
    await page.keyboard.press('Control+Alt+N');
    assert.deepEqual(await outgoing(), [{ action: 'newConversation', scope: 'one' }]);
    await page.locator('.tab-select').nth(1).click();
    assert.deepEqual(await outgoing(), [{ action: 'selectConversation', id: 's2', scope: 'one' }]);
    await page.locator('.tab-close').first().click();
    assert.deepEqual(await outgoing(), [{ action: 'closeConversation', id: 's1', scope: 'one' }]);
    assert.equal(await page.locator('.tab.active .tab-select').innerText(), '对话 s1');

    // 历史列表：重命名、归档、删除二次确认。
    await page.locator('#history').click();
    const row = page.locator('.history-item[data-id="h999"]');
    await row.getByText('重命名', { exact: true }).click();
    const rename = page.locator('.history-item input[aria-label="对话标题"]');
    await rename.fill('改过的标题');
    await rename.press('Enter');
    assert.deepEqual(await outgoing(), [
      { action: 'renameConversation', id: 'h999', name: '改过的标题', scope: 'one' },
    ]);
    await row.getByText('归档', { exact: true }).click();
    assert.deepEqual(await outgoing(), [
      { action: 'archiveConversation', id: 'h999', archived: true, scope: 'one' },
    ]);
    await row.getByText('删除', { exact: true }).click();
    assert.deepEqual(await outgoing(), []);
    await row.getByText('确认删除', { exact: true }).click();
    assert.deepEqual(await outgoing(), [{ action: 'deleteConversation', id: 'h999', scope: 'one' }]);
    await page.locator('#historyClose').click();

    // 上下文快满时提示，压缩与带摘要开新对话。
    await show({
      conversationId: 's1',
      activeConversation: 's1',
      ...history([conversation('s1')]),
      contextUsage: { tokens: 8500, contextWindow: 10000, percent: 85 },
    });
    assert.equal(await page.locator('#contextNotice').isVisible(), true);
    assert.match(await page.locator('#contextText').innerText(), /上下文已用 85%/);
    await page.locator('#compact').click();
    await page.locator('#newWithSummary').click();
    assert.deepEqual(await outgoing(), [
      { action: 'compactConversation', scope: 'one' },
      { action: 'newConversationWithSummary', scope: 'one' },
    ]);
    await show({
      conversationId: 's1',
      activeConversation: 's1',
      ...history([conversation('s1')]),
      contextUsage: { tokens: 8500, contextWindow: 10000, percent: 85 },
      compacting: true,
    });
    assert.equal(await page.locator('#compact').isDisabled(), true);
    assert.equal(await page.locator('#compact').innerText(), '压缩中…');
    assert.equal(await page.locator('#newWithSummary').isDisabled(), true);
    await show({
      conversationId: 's1',
      activeConversation: 's1',
      ...history([conversation('s1')]),
      contextUsage: { tokens: 1000, contextWindow: 10000, percent: 10 },
    });
    assert.equal(await page.locator('#contextNotice').isVisible(), false);

    // 消息上的「从这里分支」发送 forkConversation。
    await show({
      conversationId: 's1',
      activeConversation: 's1',
      ...history([conversation('s1')]),
      messages: [
        { id: 'u1', role: 'user', text: '第一个问题' },
        { id: 'a1', role: 'assistant', text: '回答' },
      ],
    });
    await page.locator('article.assistant .message-actions').getByText('从这里分支').click();
    assert.deepEqual(await outgoing(), [{ action: 'forkConversation', entry: 'a1', scope: 'one' }]);
    await page.locator('article.user .message-action').click();
    assert.deepEqual(await outgoing(), [{ action: 'forkConversation', entry: 'u1', scope: 'one' }]);

    // 首屏相同，只有第 101 条已归档。搜索后切换归档范围，保留当前行和滚动位置。
    const recent = Array.from({ length: 100 }, (_, i) =>
      conversation('s' + (i + 1), { updatedAt: 2000 - i }),
    );
    await show({
      conversationId: 's1',
      activeConversation: 's1',
      ...history([...recent, conversation('older', { archived: true })]),
    });
    await page.locator('#history').click();
    await page.locator('#historySearch').fill('对话');
    const more = page.locator('#historyMore');
    const archived = page.locator('#historyArchived');
    const panel = page.locator('#conversations');
    assert.equal(await page.locator('.history-item').count(), 100);
    assert.equal(await more.isVisible(), false);
    const active = await page.locator('.history-item.active[data-id="s1"]').elementHandle();
    await panel.evaluate((box) => (box.scrollTop = 12));
    await archived.check();
    assert.equal(await more.isVisible(), true);
    assert.equal(await more.innerText(), '显示更多（还有 1 个）');
    await archived.uncheck();
    assert.equal(await more.isVisible(), false);
    assert.equal(await active.evaluate((row) => row.isConnected && row.matches('.active')), true);
    assert.equal(await panel.evaluate((box) => box.scrollTop), 12);
    await archived.check();
    await more.click();
    assert.equal(await page.locator('.history-item').count(), 101);
    assert.equal(await page.locator('.history-item.archived[data-id="older"]').count(), 1);
    assert.equal(await more.isVisible(), false);
  },
);
