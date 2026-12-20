// Launch the installed product with no model or existing sessions. Two
// independent roots deliberately use the same relative path for approvals.
import { _electron as electron } from 'playwright';
import { fixture, waitFor, before } from './fixture.mjs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { existsSync, readFileSync } from 'node:fs';
import assert from 'node:assert/strict';
import { setTimeout as delay } from 'node:timers/promises';
const f = await fixture(true);
const exe = resolve(
  process.argv[2] ||
    fileURLToPath(new URL('../.build/installed/usr/share/kiana-ide/kiana-ide', import.meta.url)),
);
const art = process.env.KIANA_DESK_SCREENSHOTS;
const options = { timeout: 30000 };
let app, page, chat;
const shot = async (name) => {
  if (page && art)
    await page.screenshot({ timeout: 7500, path: join(art, 'workspace-' + name + '.png') }).catch(() => {});
};
try {
  assert(!existsSync(join(f.agent, 'models.json')));
  app = await electron.launch({
    executablePath: exe,
    timeout: 60000,
    env: f.env,
    args: [
      '--no-sandbox',
      '--disable-gpu',
      '--disable-dev-shm-usage',
      '--disable-workspace-trust',
      '--skip-welcome',
      '--skip-release-notes',
      '--password-store=basic',
      '--disable-updates',
      '--user-data-dir=' + join(f.home, 'user'),
      '--extensions-dir=' + join(f.home, 'extensions'),
      f.workspace,
    ],
  });
  console.log('Electron process started');
  page = await app.firstWindow({ timeout: 45000 });
  // A missing native window, modal sheet or hidden webview must fail the
  // fixture with a screenshot instead of waiting for the whole CI job.
  page.setDefaultTimeout(options.timeout);
  console.log('First window opened');
  await waitFor(async () => (await page.title()).includes('Kiana'), 'Missing Kiana title', 30000);
  chat = await waitFor(
    async () => {
      for (const frame of page.frames()) {
        if (
          await frame
            .locator('#projectPicker:not([hidden])')
            .count()
            .catch(() => 0)
        )
          return frame;
      }
    },
    'Missing workspace picker',
    45000,
  );
  console.log('Project picker loaded');
  const byId = (id) => chat.locator('#' + id);
  const status = async (name) => chat.locator('#connection.ready').getByText(name, { exact: true }).count();
  const ready = async (name) =>
    waitFor(
      async () =>
        (await status(name)) ||
        (await chat
          .locator('#connection.ready')
          .innerText({ timeout: 1000 })
          .catch(() => '')) === name,
      'No Host for ' + name,
      45000,
    );
  const notice = async (pattern) =>
    waitFor(
      async () => pattern.test(await byId('catalogStatus').innerText()),
      'No response matching ' + pattern,
      22000,
    );
  await ready('Alpha');
  console.log('Window opened; root Alpha ready');
  await byId('settings').click();
  await chat.locator('#upstream summary').click();
  await byId('providerId').fill(f.endpoint, options);
  await byId('baseUrl').fill(f.baseUrl);
  await byId('secret').fill(f.key);
  await byId('saveProvider').click();
  await notice(/上游已保存/);
  assert.equal(await byId('secret').inputValue(), '');
  assert(!(await chat.content()).includes(f.key));
  await byId('providerName').fill('Local test');
  await byId('saveProvider').click();
  await waitFor(
    async () => (await byId('providerList').locator('option:checked').innerText()).includes('Local test'),
    'Name was not updated',
  );
  await byId('discover').click();
  await notice(/已刷新可用模型/);
  assert(f.listings.some(Boolean));
  await waitFor(
    async () => (await byId('modelId').inputValue()) === 'local-chat',
    'Missing discovered model',
  );
  await byId('contextWindow').fill('31744');
  await byId('maxOutputTokens').fill('1536');
  await byId('useModel').click();
  await notice(/已保存并设为默认/);
  assert.equal(await byId('model').innerText(), 'local-chat');
  assert.equal(await byId('contextWindow').inputValue(), '31744');
  assert.equal(await byId('maxOutputTokens').inputValue(), '1536');
  await shot('upstream');
  await byId('close').click();
  console.log('Saved and edited upstream, discovered and selected model');
  const send = async (name) => {
    await byId('prompt').fill('Write a note for ' + name);
    await byId('send').click();
    await chat.locator('#approvals .card').first().waitFor(options);
    assert(
      await byId('approvals')
        .innerText()
        .then((t) => t.includes('from ' + name)),
    );
  };
  const select = async (index) => {
    await byId('project').selectOption({ index });
    await ready(index ? 'Beta' : 'Alpha');
  };
  await send('Alpha');
  await byId('prompt').fill('Draft for Alpha');
  await select(1);
  assert.equal(await byId('prompt').inputValue(), '');
  assert.equal(await chat.locator('#approvals .card').count(), 0);
  assert(!(await byId('messages').innerText()).includes('Alpha'));
  await send('Beta');
  await shot('beta');
  await select(0);
  assert.equal(await byId('prompt').inputValue(), 'Draft for Alpha');
  assert(!(await byId('approvals').innerText()).includes('from Beta'));
  await select(1);
  await byId('approvals').getByRole('button', { name: '拒绝', exact: true }).click();
  await chat.getByText('Beta finished', { exact: true }).waitFor(options);
  assert.equal(readFileSync(join(f.second, 'note.txt'), 'utf8'), before);
  await select(0);
  assert(!(await byId('messages').innerText()).includes('Beta'));
  assert.equal(f.read('note.txt'), before);
  await chat
    .locator('#approvals pre')
    .first()
    .evaluate((el) => (el.scrollTop = el.scrollHeight));
  await byId('approvals').getByRole('button', { name: '允许一次', exact: true }).click(options);
  await chat.getByText('Alpha finished', { exact: true }).waitFor(options);
  assert.equal(f.read('note.txt').trim(), 'from Alpha');
  assert.equal(readFileSync(join(f.second, 'note.txt'), 'utf8'), before);
  assert.equal(f.calls.length, 6);
  assert(f.calls.every((c) => c.authenticated && c.model === 'local-chat'));
  if (process.platform === 'linux') assert.equal(f.hosts().length, 2);
  await shot('alpha');
  console.log('Both Hosts handled independent histories, drafts, approvals and writes');
} catch (error) {
  await shot('failure');
  if (chat)
    console.log(
      'UI state',
      await chat
        .locator('#connection,#catalogStatus,#error')
        .allInnerTexts()
        .catch(() => []),
    );
  throw error;
} finally {
  if (app) {
    const child = app.process();
    // Some macOS workbenches keep their application alive after closing
    // the last window. Limit shutdown to the exact launched child.
    const stop = setTimeout(() => {
      if (child.exitCode === null && child.signalCode === null) {
        console.warn('Closing the isolated Electron process after 12s');
        child.kill('SIGKILL');
      }
    }, 12000);
    try {
      await app.close().catch(() => {});
    } finally {
      clearTimeout(stop);
    }
  }
  await delay(650);
  try {
    if (process.platform === 'linux') await waitFor(() => !f.hosts().length, 'Leaked a project Host');
  } finally {
    f.close();
  }
}
