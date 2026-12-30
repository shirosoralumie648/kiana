import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import { chromium } from 'playwright';

const media = new URL('../extension/media/', import.meta.url);

test(
  'the composer supports tags, candidates, images, steering and history',
  { skip: !process.env.KIANA_CHROME, timeout: 60000 },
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
    const base = 'http://127.0.0.1:' + server.address().port;
    const show = (changes) =>
      page.evaluate((state) => window.postMessage({ action: 'state', ...state }, '*'), {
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
        busy: false,
        turnId: undefined,
        queue: [],
        queuePaused: '',
        history: [],
        composerNotice: '',
        modelChoices: [],
        sessionModelProvider: '',
        sessionModelId: '',
        imageCapable: false,
        activeFile: '',
        ...changes,
      });
    const fresh = async (changes = {}) => {
      await page.goto(base);
      await show(changes);
    };
    const lastOutgoing = (action) =>
      page.evaluate((wanted) => [...window.outgoing].reverse().find((m) => m.action === wanted), action);

    await t.test('reference tags can be added and removed with an estimate', async () => {
      await fresh({});
      await page.evaluate(() =>
        window.postMessage(
          {
            action: 'addTag',
            scope: 'one',
            tag: {
              id: 't1',
              kind: 'selection',
              label: 'note.txt:2-3',
              path: 'note.txt',
              start: 2,
              end: 3,
              chars: 12,
            },
          },
          '*',
        ),
      );
      await page.locator('#tags .tag').waitFor();
      assert.equal(await page.locator('#tags .tag').count(), 1);
      assert.match(await page.locator('#tags .tag').innerText(), /note\.txt:2-3/);
      assert.equal(await page.locator('#estimate').innerText(), '本次带入：1 个引用，约 3 token');
      await page.locator('#tags .tag-remove').click();
      assert.equal(await page.locator('#tags .tag').count(), 0);
      assert.equal(await page.locator('#estimate').isHidden(), true);
    });

    await t.test('@ opens a candidate list, Enter picks a file and Escape closes it', async () => {
      await fresh({});
      const input = page.locator('#prompt');
      await input.fill('@note');
      await page.waitForFunction(() =>
        window.outgoing.some((m) => m.action === 'candidates' && m.query === 'note'),
      );
      const seq = await page.evaluate(
        () => window.outgoing.filter((m) => m.action === 'candidates').at(-1).seq,
      );
      await page.evaluate(
        (seq) =>
          window.postMessage(
            {
              action: 'candidates',
              scope: 'one',
              seq,
              items: [{ kind: 'file', label: 'note.txt', path: 'note.txt', token: '@note.txt' }],
            },
            '*',
          ),
        seq,
      );
      await page.locator('#candidates .candidate').waitFor();
      assert.equal(await page.locator('#candidates .candidate').count(), 1);
      await page.keyboard.press('Enter');
      await page.locator('#tags .tag').waitFor();
      assert.match(await page.locator('#tags .tag').innerText(), /@note\.txt/);
      assert.equal(await input.inputValue(), '');
      assert.equal(await page.locator('#candidates').isHidden(), true);

      await input.fill('@no');
      await page.waitForFunction(
        () => window.outgoing.filter((m) => m.action === 'candidates').length >= 2,
      );
      const again = await page.evaluate(
        () => window.outgoing.filter((m) => m.action === 'candidates').at(-1).seq,
      );
      await page.evaluate(
        (seq) =>
          window.postMessage(
            {
              action: 'candidates',
              scope: 'one',
              seq,
              items: [{ kind: 'file', label: 'note.txt', path: 'note.txt', token: '@note.txt' }],
            },
            '*',
          ),
        again,
      );
      await page.locator('#candidates .candidate').waitFor();
      await page.keyboard.press('Escape');
      assert.equal(await page.locator('#candidates').isHidden(), true);
    });

    await t.test('more @ results preserve the selected file until Enter', async () => {
      await fresh({ conversationId: 'session', queueRevision: 'revision' });
      const input = page.locator('#prompt');
      await input.fill('@');
      await page.waitForFunction(() => window.outgoing.some((m) => m.action === 'candidates'));
      const request = await lastOutgoing('candidates');
      assert.equal(request.mode, 'agent');
      assert.equal(request.conversationId, 'session');
      assert.equal(request.queueRevision, 'revision');
      const reply = (items) =>
        page.evaluate((data) => window.postMessage(data, '*'), {
          action: 'candidates',
          scope: 'one',
          seq: request.seq,
          items,
        });
      const files = ['a.txt', 'b.txt'].map((path) => ({
        kind: 'file',
        label: path,
        path,
        token: '@' + path,
      }));
      await reply(files);
      const rows = page.locator('#candidates .candidate');
      await rows.nth(1).waitFor();
      await page.keyboard.press('ArrowDown');
      await reply([...files, { kind: 'symbol', label: 'later', token: '@src.ts:3' }]);
      await rows.nth(2).waitFor();
      assert.equal(await rows.nth(1).getAttribute('aria-selected'), 'true');
      await page.keyboard.press('Enter');
      assert.match(await page.locator('#tags .tag').innerText(), /@b\.txt/);
      assert.equal((await lastOutgoing('cancelCandidates')).seq, request.seq);
      assert.equal(await page.locator('#candidates').isHidden(), true);
    });

    await t.test('Escape cancels @ while the first results are still pending', async () => {
      await fresh();
      await page.locator('#prompt').fill('@abc');
      await page.waitForFunction(() => window.outgoing.some((m) => m.action === 'candidates'));
      const { seq } = await lastOutgoing('candidates');
      await page.keyboard.press('Escape');
      assert.equal((await lastOutgoing('cancelCandidates')).seq, seq);
      await page.evaluate(
        (seq) =>
          window.dispatchEvent(
            new MessageEvent('message', {
              data: { action: 'candidates', scope: 'one', seq, items: [{ kind: 'file', label: 'abc' }] },
            }),
          ),
        seq,
      );
      assert.equal(await page.locator('#candidates').isHidden(), true);
    });

    await t.test('an IME composing Enter does not pick a candidate', async () => {
      await fresh({});
      const input = page.locator('#prompt');
      await input.fill('@note');
      await page.waitForFunction(() =>
        window.outgoing.some((m) => m.action === 'candidates' && m.query === 'note'),
      );
      const seq = await page.evaluate(
        () => window.outgoing.filter((m) => m.action === 'candidates').at(-1).seq,
      );
      await page.evaluate(
        (seq) =>
          window.postMessage(
            {
              action: 'candidates',
              scope: 'one',
              seq,
              items: [{ kind: 'file', label: 'note.txt', path: 'note.txt', token: '@note.txt' }],
            },
            '*',
          ),
        seq,
      );
      await page.locator('#candidates .candidate').waitFor();
      await page.evaluate(() => {
        document.querySelector('#prompt').dispatchEvent(
          new KeyboardEvent('keydown', {
            key: 'Enter',
            isComposing: true,
            bubbles: true,
            cancelable: true,
          }),
        );
      });
      assert.equal(await page.locator('#tags .tag').count(), 0);
      assert.equal(await input.inputValue(), '@note');
    });

    await t.test('a late candidates reply does not reopen a dismissed list', async () => {
      await fresh({});
      const input = page.locator('#prompt');
      await input.fill('@note');
      await page.waitForFunction(() =>
        window.outgoing.some((m) => m.action === 'candidates' && m.query === 'note'),
      );
      const seq = await page.evaluate(
        () => window.outgoing.filter((m) => m.action === 'candidates').at(-1).seq,
      );
      const reply = (value) =>
        page.evaluate(
          (value) =>
            window.postMessage(
              {
                action: 'candidates',
                scope: 'one',
                seq: value,
                items: [{ kind: 'file', label: 'note.txt', path: 'note.txt', token: '@note.txt' }],
              },
              '*',
            ),
          value,
        );
      await reply(seq);
      await page.locator('#candidates .candidate').waitFor();
      await page.keyboard.press('Escape');
      assert.equal(await page.locator('#candidates').isHidden(), true);
      await reply(seq);
      await page.evaluate(() => new Promise((resolve) => setTimeout(resolve, 100)));
      assert.equal(await page.locator('#candidates').isHidden(), true);
    });

    await t.test(
      'a reply for the previous candidates query is ignored after the query changes',
      async () => {
        await fresh({});
        const input = page.locator('#prompt');
        await input.fill('@note');
        await page.waitForFunction(() =>
          window.outgoing.some((m) => m.action === 'candidates' && m.query === 'note'),
        );
        const first = await page.evaluate(
          () => window.outgoing.filter((m) => m.action === 'candidates').at(-1).seq,
        );
        await input.fill('@note2');
        await page.evaluate(
          (seq) =>
            window.postMessage(
              {
                action: 'candidates',
                scope: 'one',
                seq,
                items: [{ kind: 'file', label: 'note.txt', path: 'note.txt', token: '@note.txt' }],
              },
              '*',
            ),
          first,
        );
        await page.evaluate(() => new Promise((resolve) => setTimeout(resolve, 30)));
        assert.equal(await page.locator('#candidates').isHidden(), true);
        await page.waitForFunction(
          () => window.outgoing.filter((m) => m.action === 'candidates').length >= 2,
        );
        const second = await page.evaluate(
          () => window.outgoing.filter((m) => m.action === 'candidates').at(-1).seq,
        );
        assert.ok(second > first);
        await page.evaluate(
          (seq) =>
            window.postMessage(
              {
                action: 'candidates',
                scope: 'one',
                seq,
                items: [{ kind: 'file', label: 'note.txt', path: 'note.txt', token: '@note.txt' }],
              },
              '*',
            ),
          second,
        );
        await page.locator('#candidates .candidate').waitFor();
      },
    );

    await t.test('a pasted or dropped image becomes a tag', async () => {
      await fresh({});
      await page.evaluate(() => {
        const data = new DataTransfer();
        data.items.add(new File([new Uint8Array([137, 80, 78, 71])], 'pic.png', { type: 'image/png' }));
        document
          .querySelector('#prompt')
          .dispatchEvent(
            new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }),
          );
      });
      await page.locator('#tags .tag.image').waitFor();
      assert.equal(await page.locator('#tags .tag.image').count(), 1);
      assert.match(await page.locator('#tags .tag.image').innerText(), /pic\.png/);
      assert.match(await page.locator('#estimate').innerText(), /1 张图片/);

      await page.evaluate(() => {
        const data = new DataTransfer();
        data.items.add(new File([new Uint8Array([1, 2, 3])], 'drop.png', { type: 'image/png' }));
        document
          .querySelector('#composer')
          .dispatchEvent(new DragEvent('drop', { dataTransfer: data, bubbles: true, cancelable: true }));
      });
      await page.waitForFunction(() => document.querySelectorAll('#tags .tag.image').length === 2);
    });

    await t.test('an image notice depends on whether a vision model is configured', async () => {
      const pasteImage = () =>
        page.evaluate(() => {
          const data = new DataTransfer();
          data.items.add(new File([new Uint8Array([137, 80, 78, 71])], 'pic.png', { type: 'image/png' }));
          document
            .querySelector('#prompt')
            .dispatchEvent(
              new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }),
            );
        });

      await fresh({ imageCapable: false, hasVisionModels: false });
      await pasteImage();
      await page.locator('#tags .tag.image').waitFor();
      assert.match(await page.locator('#composerNotice').innerText(), /没有可用的图片模型/);

      await fresh({ imageCapable: false, hasVisionModels: true });
      await pasteImage();
      await page.locator('#tags .tag.image').waitFor();
      assert.match(await page.locator('#composerNotice').innerText(), /换一个能看图的模型/);

      await fresh({ imageCapable: true, hasVisionModels: false });
      await pasteImage();
      await page.locator('#tags .tag.image').waitFor();
      assert.equal(await page.locator('#composerNotice').isHidden(), true);
    });

    await t.test('a ninth image is refused with a notice', async () => {
      await fresh({ imageCapable: true });
      await page.evaluate(() => {
        const data = new DataTransfer();
        for (let i = 0; i < 8; i += 1)
          data.items.add(
            new File([new Uint8Array([137, 80, 78, 71])], 'p' + i + '.png', { type: 'image/png' }),
          );
        document
          .querySelector('#prompt')
          .dispatchEvent(
            new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }),
          );
      });
      await page.waitForFunction(() => document.querySelectorAll('#tags .tag.image').length === 8);
      await page.evaluate(() => {
        const data = new DataTransfer();
        data.items.add(new File([new Uint8Array([137, 80, 78, 71])], 'p8.png', { type: 'image/png' }));
        document
          .querySelector('#prompt')
          .dispatchEvent(
            new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }),
          );
      });
      assert.equal(await page.locator('#tags .tag.image').count(), 8);
      assert.match(await page.locator('#composerNotice').innerText(), /一条消息最多附带 8 张图片/);
    });

    await t.test('Work drafts wait for a confirmed desk and survive a temporary read failure', async () => {
      const desk = { mode: 'work', workDraft: 1, workEpoch: 1 };
      await fresh(desk);
      await page.locator('#prompt').fill('first desk draft');
      await show({ mode: 'work', ready: false });
      await page.waitForFunction(() => document.querySelector('#prompt').disabled);
      assert.equal(await page.locator('#prompt').inputValue(), '');
      await show({ ...desk, workEpoch: 2 });
      await page.waitForFunction(() => document.querySelector('#prompt').value === 'first desk draft');
      await show({ scope: 'two' });
      await page.waitForFunction(() => document.querySelector('#prompt').value === '');
      await show({ mode: 'work', ready: false });
      await page.waitForFunction(() => document.querySelector('#prompt').disabled);
      assert.equal(await page.locator('#prompt').inputValue(), '');
      await show({ mode: 'work', workEpoch: 3, workDraft: 3 });
      await page.waitForFunction(() => !document.querySelector('#prompt').disabled);
      assert.equal(await page.locator('#prompt').inputValue(), '');
    });

    await t.test('Work mode refuses a pasted image with a notice', async () => {
      await fresh({ mode: 'work' });
      await page.evaluate(() => {
        const data = new DataTransfer();
        data.items.add(new File([new Uint8Array([137, 80, 78, 71])], 'pic.png', { type: 'image/png' }));
        document
          .querySelector('#prompt')
          .dispatchEvent(
            new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }),
          );
      });
      assert.equal(await page.locator('#tags .tag').count(), 0);
      assert.match(await page.locator('#composerNotice').innerText(), /Work 模式暂不支持引用和图片/);
    });

    await t.test('Enter steers a busy turn and Ctrl+Enter queues instead of sending', async () => {
      await fresh({ busy: true, turnId: 't1', conversationId: 's1', queueRevision: 'v1' });
      const input = page.locator('#prompt');
      await input.fill('顺带看下');
      await input.press('Enter');
      const steer = await lastOutgoing('steer');
      assert.equal(steer.text, '顺带看下');
      assert.deepEqual(steer.tags, []);
      assert.equal(await input.inputValue(), '');

      await input.fill('排队这个');
      await input.press('Control+Enter');
      const queued = await lastOutgoing('queue');
      assert.equal(queued.text, '排队这个');
      assert.equal(queued.mode, 'agent');
      assert.equal(queued.conversationId, 's1');
      assert.equal(queued.queueRevision, 'v1');
      const actions = await page.evaluate(() => window.outgoing.map((m) => m.action));
      assert.equal(actions.includes('send'), false);
    });

    await t.test('#send stays 发送 ↑ and #stop appears beside it without swapping', async () => {
      await fresh({});
      assert.equal(await page.locator('#send').innerText(), '发送 ↑');
      assert.equal(await page.locator('#stop').isHidden(), true);
      await show({ busy: true, turnId: 't1' });
      assert.equal(await page.locator('#send').innerText(), '发送 ↑');
      assert.equal(await page.locator('#stop').isHidden(), false);
      assert.equal(await page.locator('#stop').innerText(), '停止');
      assert.equal(
        await page.evaluate(
          () =>
            (document.querySelector('#stop').compareDocumentPosition(document.querySelector('#send')) &
              Node.DOCUMENT_POSITION_FOLLOWING) !==
            0,
        ),
        true,
      );
      await page.locator('#stop').click();
      const stop = await lastOutgoing('stop');
      assert.equal(stop.id, 't1');

      await show({ busy: true, turnId: undefined });
      assert.equal(await page.locator('#send').isDisabled(), true);
    });

    await t.test('ArrowUp recalls an earlier message and ArrowDown returns the draft', async () => {
      await fresh({ history: ['older message', 'newer message'] });
      const input = page.locator('#prompt');
      await input.focus();
      await page.keyboard.press('ArrowUp');
      assert.equal(await input.inputValue(), 'newer message');
      await page.keyboard.press('ArrowDown');
      assert.equal(await input.inputValue(), '');

      await fresh({ history: ['old'], queue: [{ id: 1, text: 'queued one' }] });
      await page.locator('#prompt').focus();
      await page.keyboard.press('ArrowUp');
      assert.equal(await page.locator('#prompt').inputValue(), 'queued one');
    });

    await t.test('queue buttons follow the current subscription and late edits stay in Agent', async () => {
      const queue = [{ id: 17, text: 'edit this' }];
      const unsent = { id: 44, text: 'old draft' };
      const agent = { unsent, conversationId: 's1', queueRevision: 'r1', queue, queuePaused: 'paused' };
      await fresh(agent);
      const input = page.locator('#prompt');
      await page.waitForFunction(() => document.querySelector('#prompt').value === 'old draft');
      await input.fill('agent draft');
      await show({ ...agent, queueRevision: 'r2' });
      await page.waitForFunction(() => document.querySelector('#queue').dataset.sig.includes('r2'));
      await page.locator('#queue').getByText('编辑', { exact: true }).click();
      await page.locator('#queue').getByText('继续排队', { exact: true }).click();
      for (const action of ['queueEdit', 'queueResume']) {
        const request = await lastOutgoing(action);
        assert.equal(request.scope, 'one');
        assert.equal(request.mode, 'agent');
        assert.equal(request.conversationId, 's1');
        assert.equal(request.queueRevision, 'r2');
        assert.equal(request.id, 17);
      }
      await show({ mode: 'work', conversationId: 's1', queueRevision: 'r3' });
      await page.waitForFunction(
        () => document.querySelector('#work').getAttribute('aria-pressed') === 'true',
      );
      await input.fill('work draft');
      await page.evaluate(() =>
        window.postMessage(
          {
            action: 'queueEdit',
            id: 45,
            mode: 'agent',
            scope: 'one',
            conversationId: 's1',
            queueRevision: 'r2',
            text: 'edit this',
            tags: [{ id: 'old-tag', kind: 'file', label: 'source.txt', path: 'source.txt' }],
          },
          '*',
        ),
      );
      await show({ mode: 'work', conversationId: 's1', queueRevision: 'r3', location: 'cloud' });
      await page.waitForFunction(() => document.querySelector('#connection').textContent === '云端管家');
      assert.equal(await input.inputValue(), 'work draft');
      assert.equal(await page.locator('#tags .tag').count(), 0);
      await show({ unsent, conversationId: 's1', queueRevision: 'r4' });
      await page.waitForFunction(
        () => document.querySelector('#prompt').value === 'edit this\n\nagent draft',
      );
      assert.match(await page.locator('#tags').innerText(), /source.txt/);
    });

    await t.test('queueEdit keeps the draft tags and clears the history cursor', async () => {
      await fresh({});
      const input = page.locator('#prompt');
      await page.evaluate(() =>
        window.postMessage(
          {
            action: 'addTag',
            scope: 'one',
            tag: { id: 'd1', kind: 'file', label: 'note.txt', path: 'note.txt' },
          },
          '*',
        ),
      );
      await page.locator('#tags .tag').waitFor();
      await input.fill('draft one');
      await page.evaluate(() =>
        window.postMessage({ action: 'queueEdit', scope: 'one', text: 'queued one', tags: [] }, '*'),
      );
      await page.waitForFunction(
        () => document.querySelector('#prompt').value === 'queued one\n\ndraft one',
      );
      assert.equal(await input.inputValue(), 'queued one\n\ndraft one');
      assert.equal(await page.locator('#tags .tag').count(), 1);

      await fresh({ history: ['older message'] });
      await input.focus();
      await page.keyboard.press('ArrowUp');
      assert.equal(await input.inputValue(), 'older message');
      await page.evaluate(() =>
        window.postMessage({ action: 'queueEdit', scope: 'one', text: 'queued one', tags: [] }, '*'),
      );
      await page.waitForFunction(
        () => document.querySelector('#prompt').value === 'queued one\n\nolder message',
      );
      assert.match(await input.inputValue(), /^queued one/);
      await page.keyboard.press('ArrowDown');
      assert.match(await input.inputValue(), /^queued one/);
    });

    await t.test(
      'the model select keeps the current model even when it is not in the catalog',
      async () => {
        await fresh({
          modelChoices: [{ provider: 'fixture', id: 'local-chat', label: 'Local Chat' }],
          sessionModelProvider: 'fixture',
          sessionModelId: 'other-model',
        });
        const select = page.locator('#inlineModel');
        assert.equal(await select.locator('option').count(), 2);
        assert.equal(await select.inputValue(), '["fixture","other-model"]');
        assert.match(await select.innerText(), /fixture · other-model/);
      },
    );

    await t.test('picking the same @ file twice keeps a single tag', async () => {
      await fresh({});
      const input = page.locator('#prompt');
      for (let i = 0; i < 2; i += 1) {
        await input.fill('@note');
        await page.waitForFunction(
          (n) => window.outgoing.filter((m) => m.action === 'candidates').length >= n,
          i + 1,
        );
        const seq = await page.evaluate(
          () => window.outgoing.filter((m) => m.action === 'candidates').at(-1).seq,
        );
        await page.evaluate(
          (seq) =>
            window.postMessage(
              {
                action: 'candidates',
                scope: 'one',
                seq,
                items: [{ kind: 'file', label: 'note.txt', path: 'note.txt', token: '@note.txt' }],
              },
              '*',
            ),
          seq,
        );
        await page.locator('#candidates .candidate').waitFor();
        await page.keyboard.press('Enter');
      }
      assert.equal(await page.locator('#tags .tag').count(), 1);
    });

    await t.test('the panel and the composer agree on sensitive file names', async () => {
      await fresh({});
      const results = await page.evaluate(() =>
        [
          '.env',
          'config/.env.local',
          'keys/server.pem',
          'id_rsa',
          '.ssh/config',
          'aws/credentials',
          'src/main.ts',
          'docs/notes.md',
          '.env.example',
          'README.md',
        ].map((path) => isSensitive(path)),
      );
      assert.deepEqual(results, [true, true, true, true, true, true, false, false, false, false]);
    });
  },
);
