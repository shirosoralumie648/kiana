// Run on the two local snapshots. Only the explicitly supplied Chrome and
// Playwright are used. Any outbound request during page use fails this check.
import assert from 'node:assert/strict';
import test from 'node:test';
import {pathToFileURL} from 'node:url';

const {KIANA_PLAYWRIGHT: driver, KIANA_CHROME: executablePath} = process.env;
const dir = new URL('../dist/kiana-desk-local/',import.meta.url);
const cases = [
  {file:'kiana-agent-papers-2026-12-14.html', count:'20,420', subset:'88', dblp:false},
  {file:'kiana-agent-publications-2026-12-01.html', count:'9,456', subset:'3,850', dblp:true},
];
for (const {file,count,subset,dblp} of cases) {
  test('offline catalog ' + file, {skip:!driver, timeout:60000}, async t => {
    const {chromium} = await import(pathToFileURL(driver).href);
    const browser = await chromium.launch({executablePath,headless:true});
    t.after(() => browser.close());
    for (const [width,height] of [[1360,900],[390,844]]) {
      const page = await browser.newPage({viewport:{width,height},locale:'zh-CN'});
      page.setDefaultTimeout(6000);
      const errors = [];
      page.on('pageerror',e => errors.push(e.message));
      page.on('request',req => { if (!req.url().startsWith('file:')) errors.push(req.url()); });
      page.on('console',m => { if (m.type() === 'error') errors.push(m.text()); });
      await page.goto(new URL(file,dir).href);
      const el = id => page.locator('#' + id);
      const rows = page.locator('#results li');
      const reset = () => el('reset').click();
      const fits = async () => {
        assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
      };
      assert.deepEqual(errors,[]);
      assert.equal(await rows.count(),25);
      assert.ok((await el('count').innerText()).includes('匹配 ' + count + ' '));
      await fits();
      await el('next').click();
      assert.match(await el('page').innerText(),/^2 /);
      await el('prev').click();
      assert.ok(await el('prev').isDisabled());
      const tags = page.locator('#topics button');
      assert.equal(await tags.count(),9);
      await tags.nth(3).click();
      await tags.nth(4).click();
      assert.ok((await rows.count()) > 0);
      assert.match(await rows.first().innerText(),/项目协调/);
      assert.match(await rows.first().innerText(),/多智能体/);
      await el('search').fill('no-such-title-anywhere-in-the-data');
      assert.ok(await el('empty').isVisible());
      await reset();
      await el('set').selectOption('yes');
      assert.ok((await el('count').innerText()).includes('匹配 ' + subset + ' '));
      const first = rows.first();
      const link = first.locator('a').first();
      assert.equal(await link.getAttribute('rel'),'noopener noreferrer');
      assert.equal(await el('kind').isVisible(),dblp);
      if (dblp) {
        assert.match(await link.getAttribute('href'),/^https:\/\/dblp\.org\/rec\//);
        const same = first.locator('a').filter({hasText:'同题名'}).first();
        const href = await same.getAttribute('href');
        assert.match(href,/^https:\/\/arxiv\.org\/abs\/\d{4}\.\d{4,5}v\d+$/);
        await el('search').fill(href.split('/').at(-1));
        assert.equal(await same.getAttribute('href'),href);
        await reset();
        await el('set').selectOption('no');
        await el('year').selectOption('2025');
        await el('kind').selectOption('inproceedings');
        await el('search').fill('DeMAC 10.18653/v1/2025.findings-emnlp.757');
        assert.equal(await rows.count(),1);
        assert.match(await first.innerText(),/EMNLP/);
        assert.equal(await first.locator('a').last().getAttribute('href'),
          'https://doi.org/10.18653/v1/2025.findings-emnlp.757');
        assert.equal(await same.count(),0);
        await el('kind').selectOption('article');
        assert.equal(await rows.count(),0);
        await reset();
        await el('kind').selectOption('article');
        assert.match(await first.innerText(),/期刊类/);
      } else {
        assert.match(await link.getAttribute('href'),/^https:\/\/arxiv\.org\/abs\/\d{4}\.\d{4,5}v\d+$/);
        await reset();
        await el('year').selectOption('2023');
        assert.match(await first.innerText(),/2023-\d\d-/);
        await el('search').fill(await first.locator('.meta span').innerText());
        assert.equal(await rows.count(),1);
      }
      await fits();
      await reset();
      assert.equal(await rows.count(),25);
      assert.deepEqual(errors,[]);
      await page.close();
    }
  });
}
