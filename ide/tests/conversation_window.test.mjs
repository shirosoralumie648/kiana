import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { test } from 'node:test';
import { chromium } from 'playwright';

const { asMessage, withTurnUsage } = createRequire(import.meta.url)('../extension/out/host.js');
const reply =
  '## Plan\n1. First\n2. Second\n\n```rust\n\tlet x = 1;\n```\n<script onclick="evil()">hidden</script> [click](javascript:evil())';
test('host history retains exact multi-line text, structured activity, and usage', () => {
  const message = (entry_id, body) => ({ entry_id, message: body });
  const [answer, call, result] = [
    message('m1', {
      role: 'assistant',
      content: [
        { type: 'text', text: reply },
        { type: 'toolCall', name: 'read', id: 'c1', arguments: { path: 'src/lib.rs' } },
      ],
      usage: { input: 9, output: 4, cost: { total: 0.01 } },
    }),
    message('m2', { role: 'toolResult', content: 'one\n\ttwo', toolName: 'read', isError: true }),
  ].flatMap(asMessage);
  assert.equal(answer.text, reply);
  assert.equal(answer.usage.input, 9);
  assert.equal(call.text, 'src/lib.rs');
  assert.deepEqual(result, { id: 'm2', role: 'tool', purpose: 'read', text: 'one\n\ttwo', failed: true });
});

test('one completed turn aggregates only observed metrics without borrowing adjacent turns', () => {
  const metrics = (input, output, cost) => ({ input, output, cost, context: 88, elapsed: 99 });
  const row = (role, timestamp, usage) => ({ role, text: 'demo', timestamp, usage });
  const observed = withTurnUsage([
    row('user', 10),
    row('assistant', 20, metrics(1, 2, 0.1)),
    row('assistant', 40, metrics(10, 20, 0.2)),
    row('user', 60),
    row('assistant', 70, metrics(7, 8, undefined)),
  ]);
  assert.equal(observed[2].usage.input, 11);
  assert.equal(observed[2].usage.output, 22);
  assert.ok(Math.abs(observed[2].usage.cost - 0.3) < 1e-10);
  assert.equal(observed[2].usage.elapsed, 30);
  assert.equal(observed[2].usage.context, 88);
  assert.equal(observed[4].usage.cost, undefined);
});

test(
  'browser window renders multiline Markdown safely and keeps unchanged messages',
  {
    skip: !process.env.KIANA_CHROME,
    timeout: 30000,
  },
  async (t) => {
    const assets = new Map();
    for (const name of ['conversation.js', 'panel.css']) {
      assets.set('/' + name, await readFile(new URL('../extension/media/' + name, import.meta.url)));
    }
    const server = createServer((req, res) => {
      res.setHeader('Content-Security-Policy', "default-src 'none'; script-src 'self'; style-src 'self'");
      if (assets.has(req.url)) {
        res.setHeader('Content-Type', req.url.endsWith('.js') ? 'text/javascript' : 'text/css');
        return res.end(assets.get(req.url));
      }
      res.setHeader('Content-Type', 'text/html');
      res.end(
        '<!doctype html><html lang="en"><title>IDE conversation</title><link rel="stylesheet" href="/panel.css"><main id="messages"></main><script src="/conversation.js"></script>',
      );
    });
    await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
    t.after(() => server.close());
    const browser = await chromium.launch({ executablePath: process.env.KIANA_CHROME, headless: true });
    t.after(() => browser.close());
    const page = await browser.newPage();
    page.setDefaultTimeout(5000);
    await page.goto('http://127.0.0.1:' + server.address().port);
    await page.evaluate((reply) => {
      window.sent = [];
      window.update = conversationView(document.querySelector('#messages'), (action, extra) =>
        sent.push({ action, ...extra }),
      );
      update(
        [
          { id: 'a', role: 'assistant', text: reply },
          { id: 'b', role: 'user', text: 'line one\n\tline two' },
        ],
        'scope',
      );
      window.previous = document.getElementById('message-a');
    }, reply);
    assert.equal(await page.getByRole('heading', { name: 'Plan' }).count(), 1);
    assert.equal(await page.locator('ol li').count(), 2);
    await page.evaluate(() => {
      const block = document.createElement('div');
      block.id = 'math-fixture';
      conversationMarkdown(
        block,
        '$\\frac{1}{2}$ `calculate()`',
        () => {},
        (kind, value) => sent.push({ kind, value }),
      );
      document.body.append(block);
      block.querySelector('button').click();
    });
    assert.equal(await page.locator('#math-fixture math mfrac').count(), 1);
    assert.equal(await page.evaluate(() => sent.at(-1).kind), 'symbol');
    await page.evaluate(() => (sent.length = 0));
    assert.equal(await page.locator('pre code').textContent(), '\tlet x = 1;');
    assert.equal(await page.locator('article.user .user-message').textContent(), 'line one\n\tline two');
    assert.equal(await page.locator('#messages script,#messages [onclick],#messages a').count(), 0);
    await page
      .locator('figcaption button')
      .first()
      .evaluate((button) => button.click());
    assert.equal(await page.evaluate(() => sent[0].value), '\tlet x = 1;');
    await page.locator('article.user button').evaluate((button) => button.click());
    assert.deepEqual(await page.evaluate(() => sent.at(-1)), {
      action: 'returnToCheckpoint',
      entry: 'b',
    });
    assert.equal(
      await page.evaluate((reply) => {
        update(
          [
            { id: 'a', role: 'assistant', text: reply },
            { id: 'b', role: 'user', text: 'line one\n\tline two' },
            { id: 'c', role: 'assistant', text: 'end'.repeat(33000) },
          ],
          'scope',
        );
        return previous === document.getElementById('message-a');
      }, reply),
      true,
    );
  },
);
