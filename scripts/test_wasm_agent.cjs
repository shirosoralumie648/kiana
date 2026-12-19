// Node provides fetch and ReadableStream. Intercept only the remote endpoint,
// leaving the compiled Rust turn, cancellation, HTTP and SSE parser intact.
const assert = require('node:assert/strict');
const path = require('node:path');
let calls = 0;
const aborted = new Set();
globalThis.fetch = async request => {
  const endpoint = new URL(request.url).pathname;
  request.signal.addEventListener('abort', () => aborted.add(endpoint));
  switch (endpoint) {
    case '/abort': throw Error('cancelled request reached the host');
    case '/hang': return new Promise(() => {});
    case '/cancel-body': case '/body-hang': return new Response(new ReadableStream());
    case '/backpressure': return new Response(new ReadableStream({
      pull(controller) { controller.enqueue(new Uint8Array([1])); }
    }));
    case '/denied': return new Response('denied', { status: 403 });
    case '/redirect':
      assert.equal(request.redirect, 'manual');
      return new Response('blocked', {status:302, headers:{location:'https://elsewhere.invalid'}});
    case '/failed': throw Error('secret=fixture');
  }
  calls++;
  assert.equal(request.url, 'https://model.invalid/v1/chat/completions');
  assert.equal(request.headers.get('authorization'), 'Bearer local-fixture');
  const { messages, stream } = await request.json();
  assert.equal(stream, true);
  assert.equal(messages.at(-1).content, 'hello');
  const emit = (delta, finish_reason = null) => 'data: ' + JSON.stringify({
    id: 'turn1', object: 'chat.completion.chunk', created: 1, model: 'example',
    choices: [{index: 0, delta, finish_reason}],
  }) + '\n\n';
  const bytes = new TextEncoder().encode(emit({role: 'assistant',content:'测试'}) +
    emit({content: ' passed'}, 'stop') + 'data: [DONE]\n\n');
  return new Response(new ReadableStream({
    start(controller) {
      for (let i = 0; i < bytes.length; i += 5) controller.enqueue(bytes.slice(i, i + 5));
      controller.close();
    }
  }), { headers: {'Content-Type':'text/event-stream'} });
};
const { turn, probe } = require(path.resolve(process.argv[2]));
const timer = setTimeout(() => { throw Error('agent did not finish'); }, 15000);
turn('https://model.invalid/v1').then(async answer => {
  assert.equal(answer, '测试 passed');
  assert.equal(calls, 1);
  assert.equal(await probe('abort'), 'aborted');
  assert.equal(await probe('hang'), 'timeout');
  assert.equal(await probe('cancel-body'), 'body-aborted');
  assert.equal(await probe('body-hang'), 'body-timeout');
  assert.equal(await probe('backpressure'), 'body-timeout');
  assert.equal(await probe('denied'), '403 denied');
  assert.equal(await probe('redirect'), '302 blocked');
  await assert.rejects(probe('failed'), e => !String(e).includes('secret=fixture'));
  for (const path of ['/hang', '/cancel-body', '/body-hang', '/backpressure']) {
    assert.ok(aborted.has(path), 'expected host abort for ' + path);
  }
  console.log('PASS wasm32 agent, Unicode SSE, HTTP errors, redaction, abort and deadlines');
}).catch(error => {
  console.error(error);
  process.exitCode = 1;
}).finally(() => clearTimeout(timer));
