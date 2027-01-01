import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {mkdir,readFile,writeFile} from 'node:fs/promises';
import {test} from 'node:test';
import {createRequire} from 'node:module';
import {PNG} from 'pngjs';
import {loginHref} from '../web/console-api.js';

const require = createRequire(import.meta.url);
const axeBundle = await readFile(require.resolve('axe-core/axe.min.js'));
const baselineRoot = new URL('./console-visual/',import.meta.url);

async function screenshot(page, name, engine) {
  const target = process.env.KIANA_CONSOLE_SCREENSHOTS;
  const snapshot = await page.screenshot({animations:'disabled', caret:'hide'});
  if (target) await writeFile(target + '/' + name,snapshot);
  if (engine !== 'chromium') return;
  const baselinePath = new URL(name,baselineRoot);
  if (process.env.KIANA_UPDATE_CONSOLE_VISUAL === '1') {
    await mkdir(baselineRoot,{recursive:true});
    await writeFile(baselinePath,snapshot);
    return;
  }
  const baseline = PNG.sync.read(await readFile(baselinePath));
  const actual = PNG.sync.read(snapshot);
  assert.equal(actual.width,baseline.width);
  assert.equal(actual.height,baseline.height);
  let mismatches = 0;
  for (let i = 0; i < actual.data.length; i += 4) {
    if (Math.max(...[0,1,2].map(offset => Math.abs(actual.data[i + offset] - baseline.data[i + offset]))) > 40) {
      mismatches++;
    }
  }
  assert.ok(mismatches / (actual.width * actual.height) < .05,
    name + ' has ' + mismatches + ' visibly changed pixels');
}

async function audit(page) {
  await page.addScriptTag({url:'/__axe-test.js'});
  const violations = await page.evaluate(async () => (await axe.run({
    runOnly:{type:'tag', values:['wcag2a','wcag2aa','wcag21a','wcag21aa','wcag22aa']}
  })).violations.filter(row => ['critical','serious'].includes(row.impact)));
  assert.deepEqual(violations.map(row => ({id:row.id, targets:row.nodes.map(node => node.target)})),[]);
}

test('login keeps a bookmarked view and preserves a pairing code', () => {
  const usage = new URL('https://local.invalid/usage?period=7d#chart');
  assert.equal(new URL(loginHref(usage), usage).searchParams.get('return'), '/usage?period=7d#chart');
  const pair = new URL('https://local.invalid/pair?user_code=KIAN-000001');
  assert.equal(new URL(loginHref(pair), pair).searchParams.get('user_code'), 'KIAN-000001');
});

test('console budget and static CSP are bounded', async () => {
  const files = ['console-api.js','console-components.js','console.css','console-shell.js',
    'console-theme.js','overview.js','overview.html','settings.html','console-settings.js'];
  const content = await Promise.all(files.map(name => readFile(new URL('../web/' + name, import.meta.url))));
  assert.ok(content.reduce((sum, value) => sum + value.length, 0) <= 45000);
  const headers = await readFile(new URL('../web/_headers', import.meta.url),'utf8');
  assert.match(headers, /default-src 'self'; script-src 'self'; style-src 'self'/u);
  for (const file of content) assert.doesNotMatch(file.toString(), /https?:\/\//u);
});

test('console browser shell, overview, preferences and expiry', {
  skip: !process.env.KIANA_CONSOLE_BROWSER, timeout: 60000
}, async t => {
  const pw = await import('playwright');
  let loggedIn = true;
  let preferenceWrites = 0;
  let publicRequests = 0;
  let transportUnavailable = false;
  const unreachable = new Set();
  const requestFilters = [];
  const data = new Map([
    ['/api/auth/status',{accountId:'synthetic',deviceId:null,expiresAt:4102444800000}],
    ['/api/devices',{devices:[{online:true,ceiling:{projects:['gallery'],capabilities:['filesystem']}},{online:false,ceiling:{projects:[],capabilities:[]}}]}],
    ['/api/pm',{tickets:[{attention:true,approvals:[]},{approvals:[]}]}],
    ['/api/usage',{limit:100,today:{requests:3}}],
    ['/api/backups/manage',{latestSuccessAt:null}],
    ['/api/account/security',{sessions:[],events:[]}],
    ['/api/notices/settings',{categories:[],preferences:[],delivery:[],emails:[],mailEnabled:false}],
    ['/api/notices',{items:[],before:null}],
    ['/api/account/preferences',{theme:null,language:null,setupHidden:0}],
    ['/api/requests',{rows:[],latency:[],nextCursor:null}]
  ]);
  const server = createServer(async (req,res) => {
    const path = new URL(req.url,'http://127.0.0.1').pathname;
    if (transportUnavailable) {
      unreachable.add(path);
      res.destroy();
      return;
    }
    res.setHeader('Cache-Control','no-cache');
    res.setHeader('Content-Security-Policy',"default-src 'self'; script-src 'self'; style-src 'self'; object-src 'none'; base-uri 'none'");
    if (path === '/__axe-test.js') {
      res.writeHead(200,{'Content-Type':'text/javascript'}).end(axeBundle);
      return;
    }
    if (path.startsWith('/api/')) {
      publicRequests++;
      if (path === '/api/requests') requestFilters.push(new URL(req.url,'http://127.0.0.1').searchParams);
      if (path === '/api/account/preferences' && req.method === 'PUT') preferenceWrites++;
      res.writeHead(loggedIn ? 200 : 401,{'Content-Type':'application/json'});
      res.end(JSON.stringify(data.get(path) ?? {}));
      return;
    }
    const name = path.includes('.') ? path : path + '.html';
    try {
      const asset = await readFile(new URL('../web' + name, import.meta.url));
      res.setHeader('Content-Type', name.endsWith('.js') ? 'text/javascript' : name.endsWith('.css') ? 'text/css' : 'text/html');
      res.end(asset);
    } catch { res.writeHead(404).end(); }
  });
  await new Promise(resolve => server.listen(0,'127.0.0.1',resolve));
  t.after(() => server.close());
  const base = 'http://127.0.0.1:' + server.address().port;
  const engine = process.env.KIANA_CONSOLE_BROWSER;
  // This fixture binds to loopback. Keep a developer or CI proxy from
  // intercepting the intentional connection-failure branch below.
  const loopbackNoProxy = ['localhost','127.0.0.1','::1'];
  for (const key of ['NO_PROXY','no_proxy']) {
    const existing = process.env[key]?.split(',').filter(Boolean) ?? [];
    process.env[key] = [...new Set([...existing,...loopbackNoProxy])].join(',');
  }
  const browser = await pw[engine].launch({
    executablePath:process.env.KIANA_CHROME, headless:true,
    // The fixture is loopback-only. A system proxy can convert a dropped
    // connection into its own HTTP response before the worker sees it.
    firefoxUserPrefs: engine === 'firefox' ? {'network.proxy.type':0} : undefined
  });
  t.after(() => browser.close());
  const page = await browser.newPage({viewport:{width:360,height:780},locale:'en-US'});
  page.setDefaultTimeout(8000);
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.goto(base + '/welcome');
  await page.getByRole('heading',{name:'Kiana'}).waitFor();
  assert.equal(publicRequests,0);
  assert.match(await page.locator('#platform').inputValue(),/linux|macos|windows|unsupported/u);
  await page.goto(base + '/overview');
  await page.getByText('3 / 100',{exact:true}).waitFor();
  await page.getByRole('link',{name:'Approvals · 1'}).waitFor();
  assert.equal(await page.locator('.console-status').textContent(),'Connected');
  assert.equal(await page.locator('#overview-expiry').isVisible(),false);
  const failureCard = page.locator('.console-card').filter({hasText:'Recent failed requests'});
  const failedLink = new URL(await failureCard.locator('a').getAttribute('href'),base);
  const dateStart = failedLink.searchParams.get('from');
  const dateEnd = failedLink.searchParams.get('to');
  assert.equal(failedLink.pathname,'/requests');
  assert.equal(failedLink.searchParams.get('finish'),'failed');
  assert.match(dateStart,/^\d{4}-\d{2}-\d{2}$/u);
  assert.match(dateEnd,/^\d{4}-\d{2}-\d{2}$/u);
  assert.equal(requestFilters.at(-1).get('from'),String(Date.parse(dateStart)));
  assert.equal(requestFilters.at(-1).get('to'),String(Date.parse(dateEnd)+86400000));
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth),360);
  await audit(page);
  await screenshot(page,'overview-mobile-light.png',engine);
  const launcher = page.getByRole('button',{name:'Jump to page'});
  await launcher.focus();
  await page.keyboard.press('Control+k');
  const palette = page.getByRole('dialog',{name:'Jump to page'});
  await palette.waitFor();
  await palette.getByRole('searchbox').fill('settings');
  assert.equal(await palette.getByRole('link').count(),1);
  await page.keyboard.press('Escape');
  await page.waitForFunction(() => document.activeElement?.getAttribute('aria-label') === 'Jump to page');
  for (const width of [320,390,768,1024,1440,2560]) {
    await page.setViewportSize({width,height:780});
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth),width);
  }
  await page.setViewportSize({width:360,height:780});
  await page.getByText('More',{exact:true}).click();
  await page.locator('.console-side').getByRole('link',{name:'Settings'}).click();
  await audit(page);
  await page.getByLabel('Theme').focus();
  await page.keyboard.press('End');
  await page.keyboard.press('Enter');
  await page.getByLabel('Theme').selectOption('dark');
  await page.getByLabel('Language').selectOption('zh-CN');
  await page.goto(base + '/overview');
  await page.getByRole('heading',{name:'总览',exact:true}).waitFor();
  assert.equal(await page.locator('html').getAttribute('data-theme'),'dark');
  await page.setViewportSize({width:1440,height:900});
  await audit(page);
  await screenshot(page,'overview-desktop-dark.png',engine);
  const originalDevices = data.get('/api/devices');
  data.set('/api/devices',{devices:[{online:true,status:'active',expiresSoon:true,
    ceiling:{projects:['gallery'],capabilities:['filesystem']}}]});
  await page.locator('#overview-refresh').click();
  await page.locator('#overview-expiry').waitFor();
  const expiryText = await page.locator('#overview-expiry').textContent();
  assert.match(expiryText, /1 台设备将在 14 天内到期/u);
  assert.match(expiryText, /kiana login/u);
  assert.match(expiryText, /重新登录/u);
  assert.equal(await page.locator('#overview-expiry a').getAttribute('href'),'/devices');
  await page.setViewportSize({width:360,height:780});
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth),360);
  await audit(page);
  data.set('/api/devices',originalDevices);
  await page.setViewportSize({width:1440,height:900});
  const log = {id:'a'.repeat(43),model:'local model+v2',deviceId:'test-device',startedAt:Date.now(),
    api:'openai-responses',finish:'timeout',status:504,source:'device'};
  data.set('/api/requests',{rows:[log],latency:[],nextCursor:null});
  data.set('/api/requests/'+log.id,log);
  const day = offset => new Date(Date.now()-offset*86400000).toISOString().slice(0,10);
  const filters = {model:log.model,api:log.api,device:log.deviceId,key:'6c6a54c1-d59b-4407-8d4d-8f30d986ea39',
    finish:'failed',status:'504',from:day(3),to:day(1)};
  const verify = async () => {
    await page.locator('#results a').first().waitFor();
    const applied = requestFilters.at(-1);
    for (const name of ['model','api','device','key','finish','status']) {
      assert.equal(await page.locator('#'+name).inputValue(),filters[name]);
      assert.equal(applied.get(name),filters[name]);
    }
    assert.equal(applied.get('from'),String(Date.parse(filters.from)));
    assert.equal(applied.get('to'),String(Date.parse(filters.to)+86400000));
    assert.equal(applied.has('extra'),false);
  };
  await page.goto(base + '/requests?' + new URLSearchParams({...filters,extra:'not-a-filter'}));
  await verify();
  await page.locator('#model').fill('draft only');
  await page.locator('#results a').first().click();
  await page.locator('#detail h2').waitFor();
  assert.equal(new URL(page.url()).searchParams.get('model'),filters.model);
  assert.equal(new URL(page.url()).searchParams.has('extra'),false);
  await page.reload();
  await verify();
  await page.locator('#detail h2').waitFor();
  await page.goBack();
  await page.locator('#detail h2').waitFor({state:'detached'});
  await verify();
  await page.locator('#model').fill('changed');
  await page.locator('#filters button').click();
  assert.equal(new URL(page.url()).searchParams.get('model'),'changed');
  assert.equal(new URL(page.url()).searchParams.get('key'),filters.key);
  await page.goBack();
  await verify();
  await page.goto(base + '/requests?key=invalid&status=abc&api=other&from=invalid&to=invalid');
  await page.locator('#results a').first().waitFor();
  assert.equal(await page.locator('#key').inputValue(),'');
  assert.equal(await page.locator('#api').inputValue(),'');
  assert.equal(await page.locator('#status').inputValue(),'');
  assert.equal(await page.locator('#dates input').last().inputValue(),day(0));
  for (const [route,label] of [['account','账号与安全'],['notices','通知中心']]) {
    await page.goto(base + '/' + route);
    const nav = page.getByRole('navigation',{name:'控制台'});
    await nav.locator('summary').click();
    assert.equal(await nav.getByRole('link',{name:label,exact:true}).getAttribute('aria-current'),'page');
    assert.equal(await page.getByRole('link',{name:'审批 · 1'}).getAttribute('href'),'/pm#needs');
  }
  assert.ok(preferenceWrites >= 1);
  await page.goto(base + '/setup');
  await page.getByText('已完成 · 配对设备',{exact:true}).waitFor();
  await page.getByText('已完成 · 启动只读执行者',{exact:true}).waitFor();
  await page.waitForFunction(() =>
    navigator.serviceWorker.controller?.scriptURL.endsWith('/console-offline.js'));
  const cachedUrls = () => page.evaluate(async () => {
    const cache = await caches.open('console-offline-v1');
    return (await cache.keys()).map(req => new URL(req.url).pathname);
  });
  assert.deepEqual(await cachedUrls(),['/offline.html']);
  // Inject a transport failure at the origin. Browser offline emulation can
  // leave the service worker's own fetch online in some engines.
  transportUnavailable = true;
  for (const path of ['/overview','/models','/ticket','/notices']) {
    await page.goto(base + path + '?check=unreachable');
    await page.getByText('You’re offline.', {exact:false}).waitFor();
    assert.ok(unreachable.has(path), path + ' was fetched before falling back');
  }
  assert.equal(await page.evaluate(async () => {
    try { await fetch('/api/auth/status',{cache:'no-store'}); return false; }
    catch { return true; }
  }),true);
  assert.ok(unreachable.has('/api/auth/status'));
  assert.deepEqual(await cachedUrls(),['/offline.html']);
  transportUnavailable = false;
  await page.getByRole('link',{name:'打开工作台 · Reopen console'}).click();
  await page.getByRole('link',{name:'审批 · 1'}).waitFor();
  assert.equal(await page.locator('.console-status').textContent(),'已连接');
  assert.deepEqual(await cachedUrls(),['/offline.html']);
  loggedIn = false;
  await page.goto(base + '/overview?period=7d#retain');
  const login = page.getByRole('link',{name:'登录 Kiana'});
  await login.waitFor();
  await page.locator('.console-status').filter({hasText:/^登录已过期，请重新登录。$/u}).waitFor();
  assert.equal(new URL(await login.getAttribute('href'),base).searchParams.get('return'),'/overview?period=7d#retain');
  assert.deepEqual(errors,[]);
});

test('setup page derives project alias and read-only eligibility from real candidates', {
  skip: !(process.env.KIANA_PLAYWRIGHT || process.env.KIANA_CONSOLE_BROWSER), timeout: 60000
}, async t => {
  const driver = process.env.KIANA_PLAYWRIGHT || 'playwright';
  const engine = process.env.KIANA_PLAYWRIGHT ? 'chromium' : process.env.KIANA_CONSOLE_BROWSER;
  const pw = await import(driver);
  const state = {
    tickets: [],
    devices: [{id:'dev-1',name:'Laptop',online:true,ceiling:{projects:['thesis'],capabilities:['filesystem'],allowWrite:false,allowNetwork:false}}]
  };
  const server = createServer((req,res) => {
    const path = new URL(req.url,'http://127.0.0.1').pathname;
    if (path.startsWith('/api/')) {
      res.writeHead(200,{'Content-Type':'application/json'});
      const body = path === '/api/auth/status' ? {accountId:'synthetic',deviceId:null,expiresAt:4102444800000}
        : path === '/api/devices' ? {devices:state.devices}
        : path === '/api/pm' ? {tickets:state.tickets}
        : path === '/api/account/preferences' ? {theme:null,language:'en',setupHidden:0} : {};
      res.end(JSON.stringify(body));
      return;
    }
    const name = path.includes('.') ? path : path + '.html';
    readFile(new URL('../web' + name,import.meta.url)).then(asset => {
      res.setHeader('Content-Type', name.endsWith('.js') ? 'text/javascript' : name.endsWith('.css') ? 'text/css' : 'text/html');
      res.end(asset);
    }, () => res.writeHead(404).end());
  });
  await new Promise(resolve => server.listen(0,'127.0.0.1',resolve));
  t.after(() => server.close());
  const base = 'http://127.0.0.1:' + server.address().port;
  const browser = await pw[engine].launch(process.env.KIANA_CHROME
    ? {executablePath:process.env.KIANA_CHROME,headless:true} : {headless:true});
  t.after(() => browser.close());
  const context = await browser.newContext({locale:'en-US',serviceWorkers:'block'});
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.goto(base + '/setup');
  const refreshNow = () => page.evaluate(() => window.dispatchEvent(new Event('online')));
  const expectCommand = async expected => {
    await page.waitForFunction(want => {
      const value = document.getElementById('setup-command')?.textContent
        ?? document.querySelectorAll('#steps li')[3]?.textContent ?? '';
      return value.includes(want);
    }, expected);
  };
  const expectNotReady = async () => {
    await page.waitForFunction(() => /^(Not ready for a read-only first task|No project can accept)/u
      .test(document.getElementById('setup-availability')?.textContent ?? ''));
    const headings = await page.locator('#steps h2').allTextContents();
    assert.ok(!headings.some(text => text.startsWith('Done · Start a read-only executor')), headings.join(' | '));
  };
  const expectReady = async alias => {
    await page.waitForFunction(value => document.getElementById('setup-availability')?.textContent
      .startsWith('Ready for a read-only first task: ' + value), alias);
  };

  // Issue's three input groups (each one online device, no accepted read history).
  for (const [projects,capabilities] of [
    [['gallery'],['filesystem']],
    [['thesis'],['filesystem']],
    [['thesis'],['shell']]
  ]) {
    state.tickets = [];
    state.devices = [{id:'dev-1',name:'Laptop',online:true,ceiling:{projects,capabilities,allowWrite:false,allowNetwork:false}}];
    await refreshNow();
    await expectCommand('--project ' + projects[0]);
    if (capabilities.includes('filesystem')) await expectReady(projects[0]);
    else await expectNotReady();
  }

  // Disconnect drops current eligibility; reconnect restores it; history survives both.
  await refreshNow();
  state.devices = [{id:'dev-1',name:'Laptop',online:true,ceiling:{projects:['thesis'],capabilities:['filesystem']}}];
  await refreshNow();
  await expectReady('thesis');
  state.tickets = [{access:'read',network:false,state:'accepted'}];
  await refreshNow();
  await page.getByText('Done · Complete your first read-only task',{exact:true}).waitFor();
  state.devices = [{id:'dev-1',name:'Laptop',online:false,ceiling:{projects:['thesis'],capabilities:['filesystem']}}];
  await refreshNow();
  await expectNotReady();
  await page.getByText('Done · Complete your first read-only task',{exact:true}).waitFor();
  state.devices = [{id:'dev-1',name:'Laptop',online:true,ceiling:{projects:['thesis'],capabilities:['filesystem']}}];
  await refreshNow();
  await expectReady('thesis');
  // Accepted read history does not make a shell-only current device look ready.
  state.devices = [{id:'dev-1',name:'Laptop',online:true,ceiling:{projects:['thesis'],capabilities:['shell']}}];
  await refreshNow();
  await expectNotReady();
  await page.getByText('Done · Complete your first read-only task',{exact:true}).waitFor();

  // No project: gallery is labelled as an example, never claimed to be registered.
  state.tickets = [];
  state.devices = [{id:'dev-1',name:'Laptop',online:true,ceiling:{projects:[],capabilities:['filesystem']}}];
  await refreshNow();
  await expectCommand('--project gallery');
  await page.getByText('gallery is an example alias',{exact:false}).first().waitFor();
  await expectNotReady();

  // Multiple projects (or across devices): ask instead of guessing, then update command and hint together.
  state.devices = [
    {id:'dev-1',name:'Laptop',online:true,ceiling:{projects:['thesis'],capabilities:['filesystem']}},
    {id:'dev-2',name:'Tower',online:true,ceiling:{projects:['billing'],capabilities:['filesystem']}},
    {id:'dev-3',name:'Old',online:true,ceiling:{projects:['billing'],capabilities:['shell']}}
  ];
  await refreshNow();
  const select = page.locator('#setup-project');
  await select.waitFor();
  assert.equal(await select.inputValue(),'');
  await page.getByText('Choose a project to see whether',{exact:false}).waitFor();
  await select.selectOption('thesis');
  await expectCommand('--project thesis');
  await page.waitForFunction(() => !document.getElementById('setup-command')?.textContent.includes('gallery'));
  await expectReady('thesis');
  await select.selectOption('billing');
  await expectCommand('--project billing');
  await page.waitForFunction(() => !document.getElementById('setup-command')?.textContent.includes('thesis'));
  await page.waitForFunction(() => {
    const text = document.getElementById('setup-availability')?.textContent ?? '';
    return text.startsWith('Ready for a read-only first task: billing') && text.includes('Tower') && !text.includes('Old');
  });
  assert.deepEqual(errors,[]);
});
