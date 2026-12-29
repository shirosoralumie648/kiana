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
// A renderer that never creates a script context can stall title() and
// count() even when the page has a default action timeout.
async function bounded(work, ms, message) {
  let timeout;
  try {
    return await Promise.race([
      work,
      new Promise((_, reject) => {
        timeout = setTimeout(() => reject(Error(message)), ms);
      }),
    ]);
  } finally {
    clearTimeout(timeout);
  }
}
const windowNames = () =>
  app
    ?.windows()
    .map((w) => w.frames().map((frame) => frame.url().split(/[?#]/)[0].split('/').at(-1)?.slice(0, 60)));
const errorText = (error) =>
  String(error)
    .replaceAll(f.key, '[redacted]')
    .replace(/https?:\/\/\S+/g, '[url]')
    .slice(0, 300);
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
      // Test profiles must never wait on a native keychain unlock dialog.
      ...(process.platform === 'darwin' ? ['--use-mock-keychain'] : []),
      '--disable-renderer-backgrounding',
      '--disable-backgrounding-occluded-windows',
      '--disable-telemetry',
      '--disable-experiments',
      '--disable-updates',
      '--user-data-dir=' + join(f.home, 'user'),
      '--extensions-dir=' + join(f.home, 'extensions'),
      f.workspace,
    ],
  });
  console.log('Electron process started');
  const child = app.process();
  child.once('exit', (code, signal) => console.log('Electron exit', code, signal));
  let warnings = 0;
  child.stderr?.on('data', (data) => {
    if (process.platform === 'linux' && /dbus\/bus\.cc/.test(String(data))) return;
    if (/error|fatal|crash|failed to launch/i.test(String(data)) && warnings++ < 6)
      console.log('Electron diagnostic', errorText(data));
  });
  // macOS can open a hidden window before the requested workspace. A URL
  // check is synchronous and doesn't wait on a background JS context.
  page = await waitFor(
    () => app.windows().find((w) => /\/workbench\/workbench\.html(?:[?#]|$)/.test(w.url())),
    'No editor window loaded',
    45000,
  );
  page.setDefaultTimeout(options.timeout);
  page.on('crash', () => console.error('Workbench renderer crashed'));
  page.on('pageerror', (error) => console.warn('Workbench error', errorText(error)));
  console.log('Workbench window loaded', windowNames());
  await bounded(page.bringToFront(), 10000, 'Workbench did not accept focus');
  await waitFor(
    async () => (await bounded(page.title(), 6000, 'Unresponsive workbench title')).includes('Kiana'),
    'Missing Kiana title',
    30000,
  );
  console.log('Kiana title ready');
  // A webview first loads an intermediary page, then swaps in the real
  // document. Inspect all frames without letting a stale one block the picker.
  chat = await waitFor(
    () =>
      Promise.any(
        page.frames().map(async (frame) => {
          await frame.locator('#projectPicker:not([hidden])').waitFor({ timeout: 1000 });
          return frame;
        }),
      ).catch(() => undefined),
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
  await waitFor(
    async () => (await byId('model').innerText()) === '选择或配置模型',
    'Unconfigured session did not show model setup',
  );
  assert(!(await byId('inlineModel').innerText()).includes('unknown'));
  await byId('settings').click();
  // The details toggle is asynchronous. Even in the first frame, typing
  // must be impossible until this project's catalog has populated the form.
  const editableOnOpen = () =>
    byId('upstream').evaluate((node) => {
      node.open = true;
      return node.querySelector('#providerId').matches(':enabled');
    });
  assert.equal(await editableOnOpen(), false, 'The first catalog response could erase the provider ID');
  await byId('providerId').fill('discard-on-close', options);
  await byId('close').click();
  await byId('settings').click();
  assert.equal(await editableOnOpen(), false, 'The old project form was editable on reopen');
  await byId('providerId').waitFor(options);
  assert.equal(await byId('providerId').inputValue(), '');
  // The normal click path must support immediately entering a new provider.
  await byId('close').click();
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
  // Reopen the editor while the extension is still handling the old request.
  // A stale reply must neither overwrite the new form nor strand it disabled.
  const release = f.holdDiscovery();
  const prior = f.listings.length;
  try {
    await byId('discover').click();
    await waitFor(() => f.listings.length > prior, 'Discovery never reached the local provider');
    await byId('close').click();
    await byId('settings').click();
    await chat.locator('#upstream summary').click();
    await notice(/正在读取或保存配置/);
    assert(await byId('providerId').isDisabled());
  } finally {
    release();
  }
  assert(f.listings[prior]);
  await byId('providerList').selectOption(f.endpoint, options);
  await waitFor(
    async () => (await byId('providerId').inputValue()) === f.endpoint,
    'Provider not restored after discovery',
  );
  await waitFor(
    async () => (await byId('modelId').inputValue()) === 'local-chat',
    'Missing discovered model',
  );
  assert.equal(await byId('secret').inputValue(), '');
  await byId('discover').click();
  await notice(/已刷新可用模型/);
  await byId('contextWindow').fill('31744');
  await byId('maxOutputTokens').fill('1536');
  await byId('useModel').click();
  await notice(/已保存并设为默认/);
  await waitFor(
    async () => (await byId('model').innerText()) === 'local-chat',
    'The active session model did not update',
  );
  assert.equal(await byId('model').innerText(), 'local-chat');
  assert.equal(await byId('contextWindow').inputValue(), '31744');
  assert.equal(await byId('maxOutputTokens').inputValue(), '1536');
  await shot('upstream');
  await byId('close').click();
  console.log('Saved and edited upstream, discovered and selected model');
  const completed = async (name) => {
    // Require one persisted reply. A matching live preview alone is not a receipt.
    const answer = byId('messages').getByText(name + ' finished', { exact: true });
    await answer.waitFor(options);
    await byId('stream').waitFor({ ...options, state: 'hidden' });
    assert.equal(await answer.count(), 1);
    assert.equal(await byId('stream').textContent(), '');
  };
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
  await completed('Beta');
  assert.equal(readFileSync(join(f.second, 'note.txt'), 'utf8'), before);
  await select(0);
  assert(!(await byId('messages').innerText()).includes('Beta'));
  assert.equal(f.read('note.txt'), before);
  await chat
    .locator('#approvals pre')
    .first()
    .evaluate((el) => (el.scrollTop = el.scrollHeight));
  await byId('approvals').getByRole('button', { name: '允许一次', exact: true }).click(options);
  await completed('Alpha');
  assert.equal(f.read('note.txt').trim(), 'from Alpha');
  assert.equal(readFileSync(join(f.second, 'note.txt'), 'utf8'), before);
  assert.deepEqual(
    f.calls.map((call) => call.project),
    ['Alpha', 'Alpha', 'Beta', 'Beta', 'Beta', 'Alpha'],
  );
  assert(f.calls.every((c) => c.authenticated && c.model === 'local-chat'));
  if (process.platform === 'linux') assert.equal(f.hosts().length, 2);
  await shot('alpha');
  console.log('Both Hosts handled independent histories, drafts, approvals and writes');
} catch (error) {
  console.error('Window test failed', errorText(error), windowNames());
  page ??= app?.windows()[0];
  await bounded(shot('failure'), 9000, 'No screenshot').catch(() => {});
  if (chat)
    await bounded(
      chat.locator('body').evaluate((body) =>
        Object.fromEntries(
          ['connection', 'catalogStatus', 'error', 'pending', 'messages', 'approvals', 'prompt'].map(
            (id) => {
              const node = body.querySelector('#' + id);
              return [id, node.value ?? node.innerText];
            },
          ),
        ),
      ),
      3000,
      'No UI state',
    )
      .then((state) => {
        for (const [id, text] of Object.entries(state)) console.log('UI', id + ':', errorText(text));
      })
      .catch(() => {});
  console.log('Model requests', f.calls.length);
  throw error;
} finally {
  if (app) {
    const child = app.process();
    try {
      await bounded(app.close(), 12000, 'Electron did not close');
    } catch (error) {
      console.warn(errorText(error));
      if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
    }
  }
  await delay(650);
  try {
    if (process.platform === 'linux') await waitFor(() => !f.hosts().length, 'Leaked a project Host');
  } finally {
    f.close();
  }
}
