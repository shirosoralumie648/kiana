import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import Module, { createRequire } from 'node:module';
import { after, test } from 'node:test';

const require = createRequire(import.meta.url);
const ts = require('typescript');
const originalLoad = Module._load;
const originalTs = Module._extensions['.ts'];
class Foreground {
  install(view) {
    this.view = view;
  }
  receive() {}
  snapshot() {
    return this.view;
  }
}
class Sidecar {
  async endpoint() {
    return JSON.stringify({ base_url: 'http://127.0.0.1:1234', token: 'test' });
  }
  async stop() {}
}
Module._load = function (name, ...args) {
  if (String(name).endsWith('desktop.node')) return { Foreground, DesktopHost: Sidecar };
  return originalLoad.call(this, name, ...args);
};
Module._extensions['.ts'] = (module, filename) => {
  const source = readFileSync(filename, 'utf8');
  module._compile(
    ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS } }).outputText,
    filename,
  );
};
const { Host } = require(process.env.KIANA_TEST_HOST ?? '../extension/src/host.ts');
Module._extensions['.ts'] = originalTs;
after(() => {
  Module._load = originalLoad;
});

const flush = async () => {
  for (let i = 0; i < 5; i++) await new Promise(setImmediate);
};

test('silent stream is checked once and only stream activity restores health', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now: 1000 });
  const oldFetch = globalThis.fetch;
  const streams = [];
  let snapshots = 0;
  let sequence = 1;
  let holdAbortedStream = false;
  let frames = 0;
  let snapshotGate;
  globalThis.fetch = async (url, options) => {
    if (url.endsWith('/api/v1/spaces')) return Response.json([{ space_id: 'p', root_path: '/project' }]);
    const method = JSON.parse(options.body).method;
    if (method === 'sessions.subscribe') {
      let controller;
      const body = new ReadableStream({
        start(c) {
          controller = c;
        },
      });
      options.signal.addEventListener(
        'abort',
        () => {
          try {
            if (!holdAbortedStream) controller.close();
          } catch {}
        },
        { once: true },
      );
      streams.push(controller);
      return new Response(body);
    }
    let result;
    if (method === 'hello') result = { protocol: 1, effective_limits: { heartbeat_ms: 100 } };
    else if (method === 'foreground.snapshot') {
      snapshots++;
      if (snapshotGate) await snapshotGate;
      result = { session_id: 's', watermark_seq: sequence };
    } else if (method === 'detail.read') result = { view: { data: { status: 'Approved' } } };
    else result = null;
    return Response.json({ result });
  };
  t.after(() => {
    globalThis.fetch = oldFetch;
  });
  const host = new Host('/fake', '/project');
  const states = [];
  let connections = 0;
  let lost = 0;
  const watch = host.watch(
    undefined,
    async () => {
      connections++;
    },
    () => {
      frames++;
    },
    () => {
      lost++;
    },
    (checking, lastSync) => states.push({ checking, lastSync }),
  );
  await flush();
  assert.equal(connections, 1);
  assert.equal(host.ready, false);
  assert.equal(states.length, 0);
  const send = () =>
    streams
      .at(-1)
      .enqueue(new TextEncoder().encode('data: {"kind":"event","type":"server.heartbeat","seq":1}\n\n'));
  t.mock.timers.tick(200);
  send();
  await flush();
  t.mock.timers.tick(299);
  await flush();
  assert.equal(lost, 0);
  assert.equal(states.at(-1).checking, false);
  t.mock.timers.tick(1);
  await flush();
  assert.equal(states.at(-1).checking, true);
  assert.equal(host.ready, false);
  assert.equal(snapshots, 2);
  t.mock.timers.tick(99);
  await flush();
  assert.equal(lost, 0);
  send();
  await flush();
  assert.equal(host.ready, true);
  // Simulate waking after a long suspended interval.
  t.mock.timers.tick(5000);
  await flush();
  assert.equal(states.at(-1).checking, true);
  t.mock.timers.tick(100);
  await flush();
  assert.equal(lost, 1);
  t.mock.timers.tick(250);
  await flush();
  assert.equal(connections, 2);
  assert.equal(streams.length, 2);
  send();
  await flush();
  // A heartbeat cannot certify a stream that has not caught up to the snapshot.
  sequence = 2;
  t.mock.timers.tick(300);
  await flush();
  send();
  await flush();
  assert.equal(host.ready, false);
  holdAbortedStream = true;
  t.mock.timers.tick(100);
  await flush();
  // A late frame from the aborted stream must not reach the panel.
  streams
    .at(-1)
    .enqueue(new TextEncoder().encode('data: {"kind":"event","type":"message.delta","seq":9}\n\n'));
  await flush();
  assert.equal(frames, 0);
  assert.equal(lost, 2);
  holdAbortedStream = false;
  t.mock.timers.tick(250);
  await flush();
  assert.equal(connections, 3);
  send();
  await flush();
  const pending = { status: 'Pending', binding: { approval_id: 'a' } };
  assert.deepEqual(await host.approvals({ approvals: [pending] }), []);
  let releaseSnapshot;
  snapshotGate = new Promise((resolve) => {
    releaseSnapshot = resolve;
  });
  t.mock.timers.tick(300);
  await flush();
  sequence = 3;
  streams
    .at(-1)
    .enqueue(
      new TextEncoder().encode(
        'data: {"kind":"event","type":"approval.updated","seq":3,"watermark":3}\n\n',
      ),
    );
  await flush();
  assert.equal(host.ready, false);
  assert.equal(frames, 0);
  releaseSnapshot();
  snapshotGate = undefined;
  await flush();
  assert.equal(lost, 3);
  t.mock.timers.tick(250);
  await flush();
  assert.equal(connections, 4);
  streams.at(-1).close();
  await flush();
  assert.equal(lost, 4);

  // A replacement stream for the same session still needs its own first event.
  t.mock.timers.tick(250);
  await flush();
  send();
  await flush();
  assert.equal(host.ready, true);
  holdAbortedStream = true;
  const old = streams.at(-1);
  const replacing = host.resync((id) => id === 's');
  assert.equal(host.ready, false);
  old.enqueue(new TextEncoder().encode('data: {"kind":"event","type":"message.delta","seq":9}\n\n'));
  await flush();
  assert.equal(frames, 0);
  assert.notEqual(streams.at(-1), old);
  assert.equal(host.ready, false);
  holdAbortedStream = false;
  send();
  await flush();
  assert.equal(await replacing, true);
  assert.equal(host.ready, true);

  const silent = host.resync((id) => id === 's');
  await flush();
  assert.equal(host.ready, false);
  t.mock.timers.tick(300);
  await flush();
  assert.equal(await silent, false);
  assert.equal(host.ready, false);
  assert.equal(lost, 5);
  await host.stop();
  t.mock.timers.tick(250);
  await flush();
  await watch;
});

test('hung initial panel sync times out and a late completion cannot mark the stream healthy', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now: 1000 });
  const oldFetch = globalThis.fetch;
  t.after(() => {
    globalThis.fetch = oldFetch;
  });
  globalThis.fetch = async (url, options) => {
    if (url.endsWith('/api/v1/spaces')) return Response.json([{ space_id: 'p', root_path: '/project' }]);
    const method = JSON.parse(options.body).method;
    if (method === 'sessions.subscribe') {
      let controller;
      const body = new ReadableStream({
        start(c) {
          controller = c;
        },
      });
      options.signal.addEventListener('abort', () => controller.close(), { once: true });
      return new Response(body);
    }
    return Response.json({
      result:
        method === 'hello'
          ? { protocol: 1, effective_limits: { heartbeat_ms: 100 } }
          : method === 'foreground.snapshot'
            ? { session_id: 's', watermark_seq: 1 }
            : null,
    });
  };
  let finish;
  const pending = new Promise((resolve) => {
    finish = resolve;
  });
  const host = new Host('/fake', '/project');
  const states = [];
  let lost = 0;
  const watch = host.watch(
    undefined,
    () => pending,
    () => {},
    () => {
      lost++;
    },
    (...state) => states.push(state),
  );
  await flush();
  assert.equal(host.ready, false);
  assert.equal(host.readable, true);
  t.mock.timers.tick(300);
  await flush();
  assert.equal(lost, 1);
  assert.equal(host.ready, false);
  finish();
  await flush();
  assert.deepEqual(states, []);
  await host.stop();
  t.mock.timers.tick(250);
  await flush();
  await watch;
});

test('subscription headers without a first event never mark the stream healthy', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now: 1000 });
  const oldFetch = globalThis.fetch;
  t.after(() => {
    globalThis.fetch = oldFetch;
  });
  globalThis.fetch = async (url, options) => {
    if (url.endsWith('/api/v1/spaces')) return Response.json([{ space_id: 'p', root_path: '/project' }]);
    const method = JSON.parse(options.body).method;
    if (method === 'sessions.subscribe') {
      let controller;
      const body = new ReadableStream({
        start(c) {
          controller = c;
        },
      });
      options.signal.addEventListener('abort', () => controller.close(), { once: true });
      return new Response(body);
    }
    return Response.json({
      result:
        method === 'hello'
          ? { protocol: 1, effective_limits: { heartbeat_ms: 100 } }
          : method === 'foreground.snapshot'
            ? { session_id: 's', watermark_seq: 1 }
            : null,
    });
  };
  const host = new Host('/fake', '/project');
  let lost = 0;
  let healthy = 0;
  const watch = host.watch(
    undefined,
    async () => {},
    () => {},
    () => {
      lost++;
    },
    () => {
      healthy++;
    },
  );
  await flush();
  assert.equal(host.ready, false);
  assert.equal(healthy, 0);
  t.mock.timers.tick(300);
  await flush();
  assert.equal(lost, 1);
  assert.equal(healthy, 0);
  await host.stop();
  t.mock.timers.tick(250);
  await flush();
  await watch;
});
