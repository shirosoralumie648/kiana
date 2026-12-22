import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import { chromium } from 'playwright';

test(
  'planning UI restores questions, preserves drafts and submits explicit decisions',
  {
    skip: !process.env.KIANA_CHROME,
    timeout: 30000,
  },
  async (t) => {
    const script = await readFile(new URL('../extension/media/planning.js', import.meta.url));
    const server = createServer((request, response) => {
      response.setHeader('Content-Security-Policy', "default-src 'none'; script-src 'self'");
      if (request.url === '/planning.js') {
        response.setHeader('Content-Type', 'text/javascript; charset=utf-8');
        return response.end(script);
      }
      response.setHeader('Content-Type', 'text/html; charset=utf-8');
      response.end(
        '<section id="planning"></section><section id="todo"></section><section id="planning-dialogs"></section><script src="/planning.js"></script>',
      );
    });
    await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
    t.after(() => server.close());
    const browser = await chromium.launch({ executablePath: process.env.KIANA_CHROME, headless: true });
    t.after(() => browser.close());
    const page = await browser.newPage({ viewport: { width: 360, height: 720 } });
    await page.goto('http://127.0.0.1:' + server.address().port);
    await page.evaluate(() => {
      window.outgoing = [];
      window.fixture = {
        ready: true,
        scope: 'one',
        mode: 'agent',
        busy: true,
        planning: {
          mode: 'plan',
          revision: 3,
          permission: 'read-only',
          can_leave_plan: true,
          document: { text: 'First\nSecond' },
          steps: [{ text: 'Compile', status: 'completed' }],
        },
        dialogs: [
          { request_id: 'plan', method: 'plan_approval', strict: true },
          {
            request_id: 'ask',
            method: 'ask_user',
            request: {
              questions: [
                { question: 'Which target?', options: [{ label: 'Unit' }, { label: 'Integration' }] },
                {
                  question: 'What else?',
                  multiSelect: true,
                  options: [{ label: 'Docs' }, { label: 'Review' }],
                },
              ],
            },
          },
        ],
      };
      window.refresh = () =>
        renderPlanning(fixture, (action, values) => outgoing.push({ action, ...values }));
      refresh();
    });
    assert.match(await page.locator('#planning').textContent(), /只读/);
    assert.match(await page.locator('#todo').textContent(), /完成 · Compile/);
    await page.getByText('计划文档').click();
    await page
      .getByRole('textbox', { name: '计划 Markdown' })
      .evaluate((editor) => editor.setSelectionRange(0, 0));
    await page.getByRole('button', { name: '为当前行留意见' }).click();
    await page.getByRole('textbox', { name: '行意见' }).fill('Prefer integration coverage');
    await page.getByRole('button', { name: '保留意见' }).click();
    await page.getByRole('button', { name: '继续修改' }).click();
    assert.deepEqual(await page.evaluate(() => outgoing.at(-1)), {
      action: 'planningReply',
      id: 'plan',
      choice: 'keep_planning',
      feedback: '第 1 行：Prefer integration coverage',
    });
    await page.getByRole('radio', { name: 'Unit' }).check();
    await page.getByRole('checkbox', { name: 'Docs' }).check();
    await page.getByRole('group', { name: 'What else?' }).getByRole('textbox').fill('Smoke');
    await page.evaluate(() => refresh());
    await page.getByRole('button', { name: '提交回答' }).click();
    assert.deepEqual(await page.evaluate(() => outgoing.at(-1)), {
      action: 'planningReply',
      id: 'ask',
      answers: [
        { selectedIndices: [0], other: null },
        { selectedIndices: [0], other: 'Smoke' },
      ],
    });
    await page.evaluate(() => {
      fixture.dialogs = [];
      fixture.busy = false;
      refresh();
    });
    assert.equal(await page.getByRole('button', { name: '退出计划模式' }).isEnabled(), true);
    assert.equal(await page.getByRole('button', { name: '批准并开始' }).count(), 0);
  },
);
