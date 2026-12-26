import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import test from 'node:test';
import vm from 'node:vm';

function element(tag) {
  const listeners = new Map();
  const el = {
    tagName: tag.toUpperCase(),
    id: '',
    textContent: '',
    className: '',
    href: '',
    hidden: false,
    value: '',
    style: {},
    children: [],
    replaceCount: 0,
    append(...nodes) { this.children.push(...nodes); },
    replaceChildren(...nodes) { this.children = [...nodes]; this.replaceCount++; },
    remove() {},
    focus() {},
    querySelector(selector) {
      if (!selector.startsWith('#')) return null;
      const wanted = selector.slice(1);
      const walk = node => {
        for (const child of node.children) {
          if (child.id === wanted) return child;
          const found = walk(child);
          if (found) return found;
        }
        return null;
      };
      return walk(this);
    },
    addEventListener(type, handler) {
      if (!listeners.has(type)) listeners.set(type, []);
      listeners.get(type).push(handler);
    },
    async dispatch(type) {
      for (const handler of listeners.get(type) ?? []) await handler({target:this});
    }
  };
  return el;
}

function device(name, projects, online, capabilities = ['filesystem']) {
  return {id:name,name,online,ceiling:{projects,capabilities,allowWrite:false,allowNetwork:false}};
}

async function boot({devices,tickets = []}) {
  const roots = ['heading','signin','hide-setup','model-path','setup-status','steps'].map(id => {
    const el = element(id === 'steps' ? 'ol' : 'div');
    el.id = id;
    return el;
  });
  const docListeners = new Map();
  const winListeners = new Map();
  let nextTimer = 0;
  const timers = new Map();
  const state = {devices,tickets,requests:[]};

  const document = {
    hidden: false,
    documentElement: {lang:'en'},
    createElement: tag => element(tag),
    getElementById(id) {
      const walk = node => {
        if (node.id === id) return node;
        for (const child of node.children) {
          const found = walk(child);
          if (found) return found;
        }
        return null;
      };
      for (const root of roots) {
        const found = walk(root);
        if (found) return found;
      }
      return null;
    },
    addEventListener(type, handler) {
      if (!docListeners.has(type)) docListeners.set(type, []);
      docListeners.get(type).push(handler);
    }
  };
  const api = {
    accountStatus: async () => ({accountId:'synthetic'}),
    describe: error => String(error?.message ?? error),
    loginHref: () => '/api/auth/github',
    request: async path => {
      state.requests.push(path);
      if (path === '/api/pm') return structuredClone({tickets:state.tickets});
      if (path === '/api/devices') return structuredClone({devices:state.devices});
      return {};
    }
  };
  const sandbox = {
    document,
    window: {addEventListener(type, handler) { winListeners.set(type, handler); }},
    location: {origin:'https://console.invalid',href:'https://console.invalid/setup'},
    setTimeout(fn) { const id = ++nextTimer; timers.set(id,fn); return id; },
    clearTimeout(id) { timers.delete(id); },
    __consoleApi: api
  };
  const raw = await readFile(new URL('../web/setup.js',import.meta.url),'utf8');
  const importLine = "import {accountStatus,describe,loginHref,request} from './console-api.js';";
  assert.ok(raw.includes(importLine), 'setup.js import line changed; update this harness');
  vm.runInNewContext(raw.replace(importLine,'const {accountStatus,describe,loginHref,request} = __consoleApi;'),
    sandbox, {filename:'setup.js'});
  const settle = () => new Promise(resolve => setImmediate(resolve));
  await settle();
  return {
    state,
    byId: id => document.getElementById(id),
    steps: roots.find(el => el.id === 'steps'),
    async selectProject(alias) {
      const select = document.getElementById('setup-project');
      assert.ok(select, 'project selector is rendered');
      select.value = alias;
      await select.dispatch('change');
      await settle();
    },
    async poll(nextDevices, nextTickets = state.tickets) {
      state.devices = nextDevices;
      state.tickets = nextTickets;
      const pending = [...timers.values()];
      assert.ok(pending.length > 0, 'a background poll timer is scheduled');
      timers.clear();
      for (const fn of pending) await fn();
      await settle();
    }
  };
}

test('setup keeps fresh snapshots for unselected projects without rerendering the selected one', async () => {
  const app = await boot({devices:[
    device('AlphaNode',['alpha'],true),
    device('BetaNode',['beta'],false)
  ]});
  await app.selectProject('alpha');
  assert.match(app.byId('setup-availability').textContent,/^Ready for a read-only first task: alpha/u);
  const select = app.byId('setup-project');
  const renders = app.steps.replaceCount;

  // Beta comes online while alpha is selected: alpha's view does not change, so no full render.
  await app.poll([
    device('AlphaNode',['alpha'],true),
    device('BetaNode',['beta'],true)
  ]);
  assert.equal(app.steps.replaceCount,renders,'poll with unchanged selected view must not rerender');
  assert.equal(app.byId('setup-project'),select,'poll must not replace the select element in place');
  const requests = app.state.requests.length;

  // Switching to beta immediately uses the snapshot from that last poll, without another fetch.
  await app.selectProject('beta');
  assert.equal(app.state.requests.length,requests,'switching projects renders locally without fetching');
  assert.equal(app.byId('setup-project').value,'beta');
  assert.match(app.byId('setup-command').textContent,/--project beta/u);
  assert.match(app.byId('setup-availability').textContent,/^Ready for a read-only first task: beta \(devices: BetaNode\)\./u);
});

test('setup switching projects reflects a disconnect learned by a background poll', async () => {
  const app = await boot({devices:[
    device('AlphaNode',['alpha'],true),
    device('BetaNode',['beta'],true)
  ]});
  await app.selectProject('alpha');
  const renders = app.steps.replaceCount;

  await app.poll([
    device('AlphaNode',['alpha'],true),
    device('BetaNode',['beta'],false)
  ]);
  assert.equal(app.steps.replaceCount,renders,'beta disconnect must not rerender alpha view');

  await app.selectProject('beta');
  assert.match(app.byId('setup-command').textContent,/--project beta/u);
  assert.match(app.byId('setup-availability').textContent,/^Not ready for a read-only first task:/u);
});
