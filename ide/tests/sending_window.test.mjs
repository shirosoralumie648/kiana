import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import { chromium } from 'playwright';

const media = new URL('../extension/media/', import.meta.url);

test(
  'a message that did not run returns to the input box once, without replacing new text',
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
          ...changes,
        },
      );
    const input = page.locator('#prompt');
    const inputIs = (text) =>
      page.waitForFunction((want) => document.querySelector('#prompt').value === want, text);
    const why = '这条消息没有开始处理。当前上游没有可用的凭据，请检查上游设置。';
    const failed = (id, text) => ({ error: why, unsent: { id, text } });

    await show({});
    await input.fill('Write a note');
    await page.locator('#send').click();
    assert.equal(await input.inputValue(), '');
    await show(failed(1, 'Write a note'));
    await inputIs('Write a note');
    assert.equal(await page.locator('#error').innerText(), why);
    assert(await page.locator('#send').isEnabled());
    if (process.env.KIANA_DESK_SCREENSHOTS)
      await page.screenshot({ path: process.env.KIANA_DESK_SCREENSHOTS + '/unsent.png' });

    // The same notice arrives with every later state. It must not undo edits.
    await input.fill('Write a better note');
    await show({ ...failed(1, 'Write a note'), folder: 'Alpha again' });
    await page.getByText('Alpha again', { exact: true }).waitFor();
    assert.equal(await input.inputValue(), 'Write a better note');

    await show(failed(2, 'Second'));
    await inputIs('Second\n\nWrite a better note');

    // Another project's message never lands in this one.
    await show({ scope: 'two' });
    await inputIs('');
    await show(failed(2, 'Second'));
    await inputIs('Second\n\nWrite a better note');
  },
);
