import { _electron as electron } from 'playwright';
import { fixture, waitFor, before, after, terminal } from './fixture.mjs';
import { resolve, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { readdirSync, readFileSync, existsSync, mkdirSync, writeFileSync } from 'node:fs';
import assert from 'node:assert/strict';
import { setTimeout as delay } from 'node:timers/promises';
const f = await fixture();
const install = resolve(process.argv[2] || fileURLToPath(new URL('../.build/installed', import.meta.url)));
const exe = join(install, 'usr/share/kiana-ide/kiana-ide');
const art = process.env.KIANA_DESK_SCREENSHOTS;
let app;
const open = (trusted = true) =>
  electron.launch({
    executablePath: exe,
    timeout: 30000,
    env: f.env,
    args: [
      '--no-sandbox',
      '--disable-gpu',
      '--disable-dev-shm-usage',
      ...(trusted ? ['--disable-workspace-trust'] : []),
      '--skip-welcome',
      '--skip-release-notes',
      '--password-store=basic',
      '--user-data-dir=' + join(f.home, trusted ? 'user' : 'restricted'),
      '--extensions-dir=' + join(f.home, 'extensions'),
      f.cwd,
    ],
  });
async function findPanel(page, selector) {
  return waitFor(
    async () => {
      for (const frame of page.frames()) {
        if (
          await frame
            .locator(selector)
            .count()
            .catch(() => 0)
        )
          return frame;
      }
    },
    'Kiana view did not become ready',
    40000,
  );
}
// 像人一样先点输入框。对话面板跑在另一个进程里，只用 fill 时，焦点还没切过去字就写丢了。
async function say(view, text) {
  await view.locator('#prompt').click();
  await view.locator('#prompt').fill(text);
  try {
    await view.locator('#send').click({ timeout: 5000 });
  } catch (error) {
    const state = await view
      .evaluate(() => ({
        ready: !!current.ready,
        busy: !!current.busy,
        conversationId: current.conversationId || '',
        prompt: document.getElementById('prompt').value,
        connection: document.getElementById('connection').textContent,
        focus: document.hasFocus() && document.activeElement?.id,
      }))
      .catch(() => null);
    console.log('Kiana send failed', state);
    throw error;
  }
}
try {
  const product = JSON.parse(
    readFileSync(join(install, 'usr/share/kiana-ide/resources/app/product.json'), 'utf8'),
  );
  assert.equal(product.enableTelemetry, false);
  assert.equal(product.enableCrashReporter, false);
  assert.equal(product.extensionsGallery.serviceUrl, 'https://open-vsx.org/vscode/gallery');
  const assets = join(install, 'usr/share/kiana-ide/resources/app/out/media');
  assert.deepEqual(
    readFileSync(join(assets, 'code-icon.svg')),
    readFileSync(new URL('../../cloud/web/kiana.svg', import.meta.url)),
  );
  assert.deepEqual(
    readFileSync(join(install, 'usr/share/icons/hicolor/512x512/apps/kiana-ide.png')),
    readFileSync(new URL('../../cloud/web/kiana-512.png', import.meta.url)),
  );
  const restricted = join(f.home, 'restricted/User');
  mkdirSync(restricted, { recursive: true });
  writeFileSync(
    join(restricted, 'settings.json'),
    JSON.stringify({ 'security.workspace.trust.startupPrompt': 'never' }),
  );
  app = await open(false);
  const restrictedPage = await app.firstWindow({ timeout: 30000 });
  const locked = await findPanel(restrictedPage, '#start');
  await locked.getByText('管理工作区信任', { exact: true }).waitFor({ timeout: 12000 });
  assert.equal(f.hosts().length, 0);
  assert.equal(await locked.locator('#prompt').isEnabled(), false);
  await app.close();
  app = undefined;
  console.log('Untrusted workspace did not start Host');
  app = await open();
  const page = await app.firstWindow({ timeout: 18000 });
  page.on('pageerror', (e) => console.log('renderer', e.message.slice(0, 155)));
  const chat = await findPanel(page, '#connection.ready');
  const shot = async (name) => {
    if (art) await page.screenshot({ path: join(art, 'ide-' + name + '.png') });
  };
  console.log('title', await page.title(), 'hosts', f.hosts().length, 'frames', page.frames().length);
  assert.equal(f.hosts().length, 1);
  assert.match(await page.title(), /Kiana IDE/);
  await shot('ready');
  await chat.locator('#activity').click();
  const panel = page.locator('.part.panel');
  await panel.getByText('进行中', { exact: true }).first().waitFor({ timeout: 4500 });
  // 打开活动面板会把焦点带走，等它到了再去打字。
  await page.waitForFunction(() => document.activeElement?.closest('.part.panel'), undefined, {
    timeout: 8500,
  });
  const send = (text) => say(chat, text);
  await send('Update the first and last lines of note.txt');
  const approve = chat.getByRole('button', { name: '允许一次', exact: true });
  await approve.waitFor({ timeout: 15000 }).catch(async (e) => {
    console.log(
      await chat
        .locator('body')
        .innerText()
        .then((s) => s.slice(-180)),
    );
    throw e;
  });
  await chat
    .locator('#approvals pre')
    .first()
    .evaluate((el) => (el.scrollTop = el.scrollHeight));
  await shot('approval');
  const sibling = terminal(
    f,
    join(install, 'usr/share/kiana-ide/resources/app/extensions/kiana/bin'),
    'race',
  );
  await sibling.open();
  await approve.click({ timeout: 6000 });
  await sibling.done();
  await chat.locator('#reviews .card').first().waitFor({ timeout: 18000 });
  assert.equal(await page.locator('.monaco-diff-editor').count(), 0);
  assert.equal(await chat.locator('#messages b').count(), 0);
  await chat.locator('#messages').getByRole('heading', { name: 'Example' }).waitFor();
  assert.equal(await chat.locator('#messages ol li').count(), 2);
  assert.equal(await chat.locator('#messages pre code').textContent(), '\tlet hello = 1;');
  await panel.getByText('待审查', { exact: true }).first().waitFor({ timeout: 6000 });
  await shot('activity');
  await chat.getByRole('button', { name: '查看差异' }).click();
  await page.locator('.monaco-diff-editor').waitFor();
  await shot('diff');
  await chat.getByRole('button', { name: '拒绝文件', exact: true }).click();
  await waitFor(() => f.read('note.txt') === before, 'File rejection did not preserve the baseline');
  await chat.getByRole('button', { name: '撤销上次还原', exact: true }).click();
  await waitFor(() => f.read('note.txt') === after, 'Undo did not restore the reviewed disk bytes');
  await chat.getByRole('button', { name: '接受文件', exact: true }).click();
  assert.equal(f.git('show', ':note.txt'), before);
  assert.equal(f.read('note.txt'), after);
  f.assertMine();
  await send('Also write a new note');
  await approve.waitFor({ timeout: 15000 });
  await chat.locator('#terminal').click();
  await page
    .locator('.part.panel .xterm-helper-textarea')
    .first()
    .waitFor({ state: 'attached', timeout: 8500 });
  await page.waitForFunction(
    () => document.activeElement?.classList.contains('xterm-helper-textarea'),
    undefined,
    { timeout: 8500 },
  );
  await shot('term');
  // 审批终端刚显示卡片时会忽略按键，等过冷却再按拒绝。
  await delay(600);
  await page.keyboard.press('n');
  await chat
    .locator('#messages')
    .getByText('Terminal decision recorded', { exact: true })
    .waitFor({ timeout: 8000 });
  assert.equal(existsSync(f.file('other.txt')), false);
  assert.equal(await chat.locator('#approvals .card').count(), 0);
  console.log('Decision from terminal');
  await chat.locator('#work').click();
  await chat.locator('#prompt[placeholder="告诉管家要做什么"]').waitFor();
  await send('Review my tasks');
  await chat
    .locator('#messages')
    .getByText('Local Work complete', { exact: true })
    .waitFor({ timeout: 20000 });
  await shot('work');
  await chat.locator('#agent').click();
  await chat.locator('#messages').getByText('Terminal decision recorded', { exact: true }).waitFor();
  await chat.locator('#settings').click();
  await chat.getByLabel('默认权限').waitFor();
  await shot('settings');
  assert.equal(await chat.locator('#model').innerText(), 'local-chat');
  assert.equal(await chat.getByLabel('默认权限').inputValue(), 'default');
  const prev = f.hosts()[0];
  await app.evaluate(({ dialog }) => {
    const old = dialog.showMessageBox;
    dialog.showMessageBox = async (...args) => {
      const options = args[args.length - 1];
      if (options.message?.includes('自动重试')) {
        const index = options.buttons.findIndex((s) => s.includes('保存'));
        if (index >= 0) return { response: index, checkboxChecked: false };
      }
      return old.call(dialog, ...args);
    };
  });
  await chat.getByLabel('自动重试').selectOption({ label: '关闭' });
  await delay(400);
  const save = page.getByRole('button', { name: '保存', exact: true });
  if (await save.isVisible()) await save.click();
  await waitFor(
    () => JSON.parse(readFileSync(f.settings, 'utf8')).retry?.enabled === false,
    'Setting did not persist',
    6500,
  );
  await waitFor(() => f.hosts().length === 1 && f.hosts()[0] !== prev, 'Host did not restart', 18000);
  await chat.locator('#fields select').first().waitFor();
  console.log('Host default setting and restart');

  await chat.locator('#close').click();
  console.log('Modes and settings');
  await delay(500);
  app.process().kill('SIGKILL');
  app = undefined;
  await waitFor(() => f.hosts().length === 0, 'Host leaked after crash', 16000);
  console.log('Crash clean');
  app = await open();
  const fresh = await app.firstWindow({ timeout: 18000 });
  await waitFor(
    async () => {
      for (const candidate of fresh.frames())
        if (
          await candidate
            .locator('#messages')
            .getByText('Terminal decision recorded', { exact: true })
            .count()
            .catch(() => 0)
        )
          return true;
    },
    'No history after crash',
    30000,
  );
  assert.equal(f.hosts().length, 1);
  assert.equal(f.calls.length, 6);
  console.log('History restored');
  const recovered = await findPanel(fresh, '#connection.ready');
  const pid = f.hosts()[0];
  process.kill(pid, 'SIGKILL');
  await waitFor(
    () => f.hosts().length === 1 && f.hosts()[0] !== pid,
    'Native supervisor did not restart the Host',
  );
  await recovered.locator('#connection.ready').waitFor({ timeout: 16000 });
  await say(recovered, 'Confirm the resumed conversation');
  await recovered
    .locator('#messages')
    .getByText('Local Work complete', { exact: true })
    .waitFor({ timeout: 16000 });
  assert.equal(f.calls.length, 7);
  console.log('New messages after Host recovery');
} finally {
  if (app && art)
    await app
      .windows()[0]
      ?.screenshot({ path: join(art, 'ide-last.png') })
      .catch(() => {});
  if (app) await app.close().catch(() => {});
  await delay(700);
  const leaked = f.hosts().length;
  console.log('hosts after', leaked);
  const logs = join(f.home, 'user/logs');
  if (existsSync(logs))
    for (const name of readdirSync(logs, { recursive: true })) {
      if (!name.endsWith('.log')) continue;
      const errors = readFileSync(join(logs, name), 'utf8')
        .split('\n')
        .filter((s) => /error|kiana\.kiana/i.test(s));
      if (errors.length)
        console.log(
          name,
          errors.slice(-2).map((s) => s.replace(/https?:\/\/\S+/g, 'url').slice(0, 146)),
        );
    }
  f.close();
  assert.equal(leaked, 0);
}
