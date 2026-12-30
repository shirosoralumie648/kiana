import assert from 'node:assert/strict';
import { randomBytes } from 'node:crypto';
import { once } from 'node:events';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import WebSocket from 'ws';
import { startCloud, waitFor } from './fixture.mjs';
import { ALGORITHM, DESKTOP_TO_PHONE, PHONE_TO_DESKTOP, b64urlEncode, generateKeyPair, open, seal } from '../web/phone-e2ee.mjs';

const version = 2;
const pub = () => randomBytes(32).toString('base64url');
const envelope = (seq) => ({
  algorithm: ALGORITHM,
  ephemeral_pub_b64: pub(),
  nonce_b64: randomBytes(12).toString('base64url'),
  ciphertext_b64: randomBytes(40).toString('base64url'),
  aad_seq: seq,
});

function socket(t, url, headers) {
  const ws = new WebSocket(url, { headers, handshakeTimeout: 8000 });
  t.after(() => ws.terminate());
  const messages = [];
  const raws = [];
  ws.on('message', (raw) => {
    raws.push(raw.toString());
    messages.push(JSON.parse(raw.toString()));
  });
  const closed = new Promise((resolve) => ws.once('close', (code, reason) => resolve({ code, reason: reason.toString() })));
  const next = (type) =>
    waitFor(() => {
      const index = messages.findIndex((m) => !type || m.t === type);
      return index < 0 ? undefined : messages.splice(index, 1)[0];
    }, 8000);
  return { ws, messages, raws, next, closed, open: once(ws, 'open') };
}

function rejected(url, headers) {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(url, { headers, handshakeTimeout: 8000 });
    ws.once('unexpected-response', (_request, response) => {
      response.resume();
      ws.terminate();
      if (response.headers['cache-control'] !== 'no-store') {
        reject(new Error('websocket rejection must not be cached'));
        return;
      }
      resolve(response.statusCode);
    });
    ws.once('open', () => {
      ws.terminate();
      reject(new Error('websocket unexpectedly opened: ' + url));
    });
    ws.once('error', reject);
  });
}

function filesUnder(root) {
  return readdirSync(root, { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile())
    .map((entry) => join(entry.parentPath, entry.name));
}

test('phone pair is one-time, relays opaque encrypted frames, and revokes', { timeout: 240000 }, async (t) => {
  const fixture = await startCloud(t);
  const { send, browser, enroll, origin } = fixture;
  const owner = await browser(301, '/phone');
  assert.equal(owner.location, '/phone');
  const stranger = await browser(302, '/phone');
  const device = await enroll(owner.cookie, 'phone-desktop');

  // Origin validation runs before session lookup for browser writes.
  assert.equal((await send('/api/phone/send', { data: {} })).status, 403);
  assert.equal((await send('/api/phone/send', { headers: { origin }, data: {} })).status, 401);

  const desktopPub = pub();
  const previousDesktop = await send('/api/phone/pair/start', {
    token: device.token,
    data: { desktop_pub_b64: desktopPub, ttl_s: 120 },
  });
  assert.equal(previousDesktop.status, 410);
  assert.equal((await previousDesktop.json()).error, 'phone_pair_update');

  const start = await send('/api/phone/pair/start', {
    token: device.token,
    data: { version, desktop_pub_b64: desktopPub, ttl_s: 120 },
  });
  assert.equal(start.status, 200);
  const pairing = await start.json();
  assert.equal(pairing.version, version);
  assert.match(pairing.pair_id, /^[A-Za-z0-9_-]{43}$/);
  assert.match(pairing.token, /^[A-Za-z0-9_-]{43}$/);
  assert.ok(pairing.expires_at > Date.now(), 'expires_at is an absolute millisecond time');
  assert.ok(pairing.expires_at <= Date.now() + 121_000, 'pairing ttl is capped at two minutes');

  const base = origin.replace('http:', 'ws:');
  const relayUrl = base + '/api/phone/relay/' + pairing.pair_id;
  const desktopHeaders = { authorization: 'Bearer ' + device.token };
  assert.equal(await rejected(relayUrl, desktopHeaders), 409);
  assert.equal(await rejected(base + '/api/phone/watch/' + pairing.pair_id, { cookie: owner.cookie, origin }), 403);

  assert.equal(
    (await send('/api/phone/pair/claim', { headers: { origin }, data: { version, token: pairing.token, phone_pub_b64: pub() } })).status,
    401,
  );
  const stolen = await send('/api/phone/pair/claim', {
    cookie: stranger.cookie,
    data: { version, token: pairing.token, phone_pub_b64: pub() },
  });
  assert.equal(stolen.status, 410);
  assert.equal((await stolen.json()).error, 'phone_pair_expired');

  const phonePub = pub();
  const previousPhone = await send('/api/phone/pair/claim', {
    cookie: owner.cookie,
    data: { token: pairing.token, phone_pub_b64: phonePub },
  });
  assert.equal(previousPhone.status, 410);
  assert.equal((await previousPhone.json()).error, 'phone_pair_update');

  const claim = await send('/api/phone/pair/claim', {
    cookie: owner.cookie,
    data: { version, token: pairing.token, phone_pub_b64: phonePub },
  });
  assert.equal(claim.status, 200);
  const claimed = await claim.json();
  assert.equal(claimed.pair_id, pairing.pair_id);
  assert.equal(claimed.desktop_pub, desktopPub);
  assert.equal(claimed.version, version);
  assert.ok(claimed.expires_at > Date.now() + 7 * 3600 * 1000, 'claimed session lasts about eight hours');
  const again = await send('/api/phone/pair/claim', {
    cookie: owner.cookie,
    data: { version, token: pairing.token, phone_pub_b64: pub() },
  });
  assert.equal(again.status, 410);
  assert.equal((await again.json()).error, 'phone_pair_used');

  const desktop = socket(t, relayUrl, desktopHeaders);
  await desktop.open;
  assert.equal((await desktop.next('claimed')).phone_pub_b64, phonePub);

  const watch = socket(t, base + '/api/phone/watch/' + pairing.pair_id, {
    cookie: owner.cookie,
    origin,
  });
  await watch.open;

  const first = envelope(1);
  desktop.ws.send(JSON.stringify({ t: 'event', pair_id: pairing.pair_id, seq: 1, kind: 'snapshot', envelope: first }));
  const event1 = await watch.next('event');
  assert.equal(event1.seq, 1);
  assert.equal(event1.kind, 'snapshot');
  assert.deepEqual(event1.envelope, first);
  watch.ws.send(JSON.stringify({ t: 'ack', seq: 1 }));

  const command = envelope(1);
  const sent = await send('/api/phone/send', {
    cookie: owner.cookie,
    data: { pair_id: pairing.pair_id, client_id: 'client-1', seq: 1, kind: 'send', envelope: command },
  });
  assert.equal(sent.status, 200);
  assert.deepEqual(await sent.json(), { ok: true, offline: false, seq: 1 });
  const cmd = await desktop.next('cmd');
  assert.equal(cmd.seq, 1);
  assert.equal(cmd.client_id, 'client-1');
  assert.equal(cmd.kind, 'send');
  assert.deepEqual(cmd.envelope, command);
  desktop.ws.send(JSON.stringify({ t: 'ack', seq: 1 }));

  const duplicate = await send('/api/phone/send', {
    cookie: owner.cookie,
    data: { pair_id: pairing.pair_id, client_id: 'client-1', seq: 1, kind: 'send', envelope: command },
  });
  assert.deepEqual(await duplicate.json(), { ok: true, duplicate: true, seq: 1 });
  const sent2 = await send('/api/phone/send', {
    cookie: owner.cookie,
    data: { pair_id: pairing.pair_id, client_id: 'client-2', seq: 2, kind: 'send', envelope: envelope(2) },
  });
  assert.deepEqual(await sent2.json(), { ok: true, offline: false, seq: 2 });
  const cmd2 = await desktop.next('cmd');
  assert.equal(cmd2.seq, 2, 'the duplicate was not delivered again');
  assert.equal(cmd2.client_id, 'client-2');
  assert.equal(desktop.messages.filter((m) => m.t === 'cmd' && m.seq === 1).length, 0);
  desktop.ws.send(JSON.stringify({ t: 'ack', seq: 2 }));

  const stale = await send('/api/phone/send', {
    cookie: owner.cookie,
    data: { pair_id: pairing.pair_id, client_id: 'client-3', seq: 1, kind: 'send', envelope: envelope(1) },
  });
  assert.equal(stale.status, 409);
  assert.equal((await stale.json()).error, 'phone_seq');

  desktop.ws.send(JSON.stringify({ t: 'event', pair_id: pairing.pair_id, seq: 2, kind: 'delta', envelope: envelope(2) }));
  assert.equal((await watch.next('event')).seq, 2);
  watch.ws.close();
  await watch.closed;

  const again2 = socket(t, base + '/api/phone/watch/' + pairing.pair_id, { cookie: owner.cookie, origin });
  await again2.open;
  assert.equal((await again2.next('event')).seq, 2, 'watch connect replays the unacked outbox');
  again2.ws.send(JSON.stringify({ t: 'resume', after_seq: 1 }));
  assert.equal((await again2.next('event')).seq, 2);
  again2.ws.send(JSON.stringify({ t: 'ack', seq: 2 }));

  again2.ws.send(JSON.stringify({ t: 'resync', after_seq: 5 }));
  assert.equal((await desktop.next('resync')).after_seq, 5);

  desktop.ws.close();
  await desktop.closed;
  assert.equal((await again2.next('offline')).t, 'offline');

  const queued = await send('/api/phone/send', {
    cookie: owner.cookie,
    data: { pair_id: pairing.pair_id, client_id: 'client-4', seq: 3, kind: 'stop', envelope: envelope(3) },
  });
  assert.deepEqual(await queued.json(), { ok: true, offline: true, seq: 3 });

  const desktop2 = socket(t, base + '/api/phone/relay/' + pairing.pair_id, {
    authorization: 'Bearer ' + device.token,
  });
  await desktop2.open;
  await desktop2.next('claimed');
  const replay = await desktop2.next('cmd');
  assert.equal(replay.seq, 3);
  assert.equal(replay.client_id, 'client-4');
  assert.equal(replay.kind, 'stop');
  desktop2.ws.send(JSON.stringify({ t: 'ack', seq: 3 }));

  const revoked = await send('/api/phone/pair/revoke', {
    cookie: owner.cookie,
    data: { pair_id: pairing.pair_id },
  });
  assert.equal(revoked.status, 204);
  assert.equal((await again2.next('revoked')).t, 'revoked');
  assert.equal((await again2.closed).code, 4003);
  assert.equal((await desktop2.next('revoked')).t, 'revoked');
  assert.equal((await desktop2.closed).code, 4003);
  assert.equal(
    (await send('/api/phone/send', {
      cookie: owner.cookie,
      data: { pair_id: pairing.pair_id, client_id: 'client-5', seq: 4, kind: 'send', envelope: envelope(4) },
    })).status,
    404,
  );
  const afterRevokeClaim = await send('/api/phone/pair/claim', {
    cookie: owner.cookie,
    data: { version, token: pairing.token, phone_pub_b64: pub() },
  });
  assert.equal(afterRevokeClaim.status, 410);
  assert.equal((await afterRevokeClaim.json()).error, 'phone_pair_expired');
  assert.equal(await rejected(base + '/api/phone/watch/' + pairing.pair_id, { cookie: owner.cookie, origin }), 404);
  assert.equal(
    await rejected(base + '/api/phone/relay/' + pairing.pair_id, { authorization: 'Bearer ' + device.token }),
    404,
  );
});

test('phone pairing expires quickly and enforces the frame shape', { timeout: 120000 }, async (t) => {
  const fixture = await startCloud(t);
  const { send, browser, enroll } = fixture;
  const owner = await browser(311, '/phone');
  const device = await enroll(owner.cookie, 'phone-desktop-2');

  const start = await send('/api/phone/pair/start', {
    token: device.token,
    data: { version, desktop_pub_b64: pub(), ttl_s: 9999 },
  });
  assert.equal(start.status, 200);
  const pairing = await start.json();
  assert.ok(pairing.expires_at <= Date.now() + 121_000, 'ttl is capped at two minutes');

  const badShape = await send('/api/phone/pair/start', {
    token: device.token,
    data: { version, desktop_pub_b64: 'too-short', ttl_s: 30 },
  });
  assert.equal(badShape.status, 400);

  const short = await send('/api/phone/pair/start', {
    token: device.token,
    data: { version, desktop_pub_b64: pub(), ttl_s: 1 },
  });
  assert.equal(short.status, 200);
  const shortPair = await short.json();
  await waitFor(() => Date.now() >= shortPair.expires_at, 5000);
  const late = await send('/api/phone/pair/claim', {
    cookie: owner.cookie,
    data: { version, token: shortPair.token, phone_pub_b64: pub() },
  });
  assert.equal(late.status, 410);
  assert.equal((await late.json()).error, 'phone_pair_expired');

  const live = await send('/api/phone/pair/claim', {
    cookie: owner.cookie,
    data: { version, token: pairing.token, phone_pub_b64: pub() },
  });
  assert.equal(live.status, 200);
  const { pair_id } = await live.json();

  const badEnvelope = await send('/api/phone/send', {
    cookie: owner.cookie,
    data: { pair_id, client_id: 'c1', seq: 1, kind: 'send', envelope: { algorithm: 'plain', aad_seq: 1 } },
  });
  assert.equal(badEnvelope.status, 400);

  const wrongSeq = envelope(1);
  wrongSeq.aad_seq = 2;
  assert.equal(
    (await send('/api/phone/send', {
      cookie: owner.cookie,
      data: { pair_id, client_id: 'c2', seq: 1, kind: 'send', envelope: wrongSeq },
    })).status,
    400,
  );
  assert.equal(
    (await send('/api/phone/send', {
      cookie: owner.cookie,
      data: { pair_id, client_id: 'c3', seq: 1, kind: 'send', envelope: { ...envelope(1), extra: true } },
    })).status,
    400,
  );
  const padded = envelope(1);
  padded.ciphertext_b64 = randomBytes(40).toString('base64') + '=';
  assert.equal(
    (await send('/api/phone/send', {
      cookie: owner.cookie,
      data: { pair_id, client_id: 'c4', seq: 1, kind: 'send', envelope: padded },
    })).status,
    400,
  );

  const tooBig = envelope(1);
  tooBig.ciphertext_b64 = randomBytes(49153).toString('base64url');
  assert.equal(
    (await send('/api/phone/send', {
      cookie: owner.cookie,
      data: { pair_id, client_id: 'big-1', seq: 1, kind: 'send', envelope: tooBig },
    })).status,
    400,
  );
  const afterBig = await send('/api/phone/send', {
    cookie: owner.cookie,
    data: { pair_id, client_id: 'big-1', seq: 1, kind: 'send', envelope: envelope(1) },
  });
  assert.equal(afterBig.status, 200, 'a rejected frame consumes neither seq nor client_id');
  assert.deepEqual(await afterBig.json(), { ok: true, offline: true, seq: 1 });

  const atLimit = envelope(2);
  atLimit.ciphertext_b64 = randomBytes(49152).toString('base64url');
  const atLimitResp = await send('/api/phone/send', {
    cookie: owner.cookie,
    data: { pair_id, client_id: 'limit-1', seq: 2, kind: 'send', envelope: atLimit },
  });
  assert.equal(atLimitResp.status, 200);
  assert.deepEqual(await atLimitResp.json(), { ok: true, offline: true, seq: 2 });
});

test('phone pairing rejects other accounts, cross-origin sockets and non-atomic claims', { timeout: 240000 }, async (t) => {
  const fixture = await startCloud(t);
  const { send, browser, enroll, origin } = fixture;
  const owner = await browser(401, '/phone');
  const stranger = await browser(402, '/phone');
  const device = await enroll(owner.cookie, 'phone-owner');
  const strangerDevice = await enroll(stranger.cookie, 'phone-stranger');

  const start = await send('/api/phone/pair/start', {
    token: device.token,
    data: { version, desktop_pub_b64: pub(), ttl_s: 120 },
  });
  const pairing = await start.json();
  const claim = await send('/api/phone/pair/claim', {
    cookie: owner.cookie,
    data: { version, token: pairing.token, phone_pub_b64: pub() },
  });
  assert.equal(claim.status, 200);

  const base = origin.replace('http:', 'ws:');
  const relayUrl = base + '/api/phone/relay/' + pairing.pair_id;
  const watchUrl = base + '/api/phone/watch/' + pairing.pair_id;

  // A different account has its own Durable Object: the pair looks absent.
  assert.equal(
    (await send('/api/phone/send', {
      cookie: stranger.cookie,
      data: { pair_id: pairing.pair_id, client_id: 'x1', seq: 1, kind: 'send', envelope: envelope(1) },
    })).status,
    404,
  );
  assert.equal(
    (await send('/api/phone/pair/revoke', { cookie: stranger.cookie, data: { pair_id: pairing.pair_id } })).status,
    204,
  );
  assert.equal(
    (await send('/api/phone/pair/revoke', { token: strangerDevice.token, data: { pair_id: pairing.pair_id } })).status,
    204,
  );
  assert.equal(await rejected(watchUrl, { cookie: stranger.cookie, origin }), 404);
  assert.equal(await rejected(relayUrl, { authorization: 'Bearer ' + strangerDevice.token }), 404);
  // Neither idempotent revoke can affect the owner's pair.
  assert.equal(
    (await send('/api/phone/send', {
      cookie: owner.cookie,
      data: { pair_id: pairing.pair_id, client_id: 'owner-1', seq: 1, kind: 'send', envelope: envelope(1) },
    })).status,
    200,
  );

  assert.equal(
    (await send('/api/phone/pair/start', {
      cookie: owner.cookie,
      data: { version, desktop_pub_b64: pub(), ttl_s: 30 },
    })).status,
    403,
  );
  assert.equal(
    (await send('/api/phone/pair/claim', {
      token: device.token,
      data: { version, token: pairing.token, phone_pub_b64: pub() },
    })).status,
    403,
  );

  assert.equal(await rejected(relayUrl, { authorization: 'Bearer ' + device.token, origin }), 403);
  assert.equal(await rejected(relayUrl + '?x=1', { authorization: 'Bearer ' + device.token }), 403);
  assert.equal(await rejected(watchUrl, { cookie: owner.cookie, origin: 'http://evil.test' }), 403);
  assert.equal(await rejected(watchUrl + '?x=1', { cookie: owner.cookie, origin }), 403);
  assert.equal((await send('/api/phone/relay/' + pairing.pair_id, { token: device.token })).status, 403);
  assert.equal(
    (await send('/api/phone/watch/' + pairing.pair_id, { cookie: owner.cookie, headers: { origin } })).status,
    403,
  );
  assert.equal(
    (await send('/api/phone/pair/start', {
      token: device.token,
      headers: { origin },
      data: { version, desktop_pub_b64: pub(), ttl_s: 30 },
    })).status,
    403,
  );
  assert.equal(
    (await send('/api/phone/pair/revoke', {
      token: device.token,
      headers: { origin },
      data: { pair_id: pairing.pair_id },
    })).status,
    403,
  );

  const unknown = randomBytes(32).toString('base64url');
  assert.equal(await rejected(base + '/api/phone/watch/' + unknown, { cookie: owner.cookie, origin }), 404);
  assert.equal(await rejected(base + '/api/phone/relay/' + unknown, { authorization: 'Bearer ' + device.token }), 404);
  assert.equal(
    (await send('/api/phone/send', {
      cookie: owner.cookie,
      data: { pair_id: unknown, client_id: 'u1', seq: 1, kind: 'send', envelope: envelope(1) },
    })).status,
    404,
  );

  const race = await send('/api/phone/pair/start', {
    token: device.token,
    data: { version, desktop_pub_b64: pub(), ttl_s: 120 },
  });
  const racePair = await race.json();
  const [first, second] = await Promise.all([
    send('/api/phone/pair/claim', { cookie: owner.cookie, data: { version, token: racePair.token, phone_pub_b64: pub() } }),
    send('/api/phone/pair/claim', { cookie: owner.cookie, data: { version, token: racePair.token, phone_pub_b64: pub() } }),
  ]);
  assert.deepEqual([first.status, second.status].sort(), [200, 410]);
  const loser = first.status === 410 ? first : second;
  assert.equal((await loser.json()).error, 'phone_pair_used');

  const [race1, race2] = await Promise.all([
    send('/api/phone/send', {
      cookie: owner.cookie,
      data: { pair_id: racePair.pair_id, client_id: 'race-a', seq: 1, kind: 'send', envelope: envelope(1) },
    }),
    send('/api/phone/send', {
      cookie: owner.cookie,
      data: { pair_id: racePair.pair_id, client_id: 'race-b', seq: 1, kind: 'send', envelope: envelope(1) },
    }),
  ]);
  assert.deepEqual([race1.status, race2.status].sort(), [200, 409]);

  const beforeClaim = await send('/api/phone/pair/start', {
    token: device.token,
    data: { version, desktop_pub_b64: pub(), ttl_s: 120 },
  });
  const beforePair = await beforeClaim.json();
  assert.equal(
    (await send('/api/phone/pair/revoke', { token: device.token, data: { pair_id: beforePair.pair_id } })).status,
    204,
  );
  const late = await send('/api/phone/pair/claim', {
    cookie: owner.cookie,
    data: { version, token: beforePair.token, phone_pub_b64: pub() },
  });
  assert.equal(late.status, 410);
  assert.equal((await late.json()).error, 'phone_pair_expired');
});

test('phone outbox is bounded and acked, and the relay never stores plaintext', { timeout: 240000 }, async (t) => {
  const fixture = await startCloud(t);
  const { send, browser, enroll, origin } = fixture;
  const owner = await browser(411, '/phone');
  const device = await enroll(owner.cookie, 'phone-desktop-3');

  const desktopKeys = generateKeyPair();
  const phoneKeys = generateKeyPair();
  const desktopPub = b64urlEncode(desktopKeys.publicKey);
  const phonePub = b64urlEncode(phoneKeys.publicKey);

  const start = await send('/api/phone/pair/start', {
    token: device.token,
    data: { version, desktop_pub_b64: desktopPub, ttl_s: 120 },
  });
  assert.equal(start.status, 200);
  const pairing = await start.json();
  const claim = await send('/api/phone/pair/claim', {
    cookie: owner.cookie,
    data: { version, token: pairing.token, phone_pub_b64: phonePub },
  });
  assert.equal(claim.status, 200);
  const pairId = pairing.pair_id;

  const base = origin.replace('http:', 'ws:');
  const desktop = socket(t, base + '/api/phone/relay/' + pairId, { authorization: 'Bearer ' + device.token });
  await desktop.open;
  await desktop.next('claimed');

  const watch = socket(t, base + '/api/phone/watch/' + pairId, { cookie: owner.cookie, origin });
  await watch.open;

  const secret = 'PHONE-PLAINTEXT-' + randomBytes(8).toString('hex');
  const pairingKey = new Uint8Array(32).fill(6);
  const first = await seal(pairingKey, phoneKeys.publicKey, DESKTOP_TO_PHONE, pairId, 1, new TextEncoder().encode(secret));
  desktop.ws.send(JSON.stringify({ t: 'event', pair_id: pairId, seq: 1, kind: 'snapshot', envelope: first }));
  const event1 = await watch.next('event');
  assert.equal(JSON.stringify(event1).includes(secret), false);
  assert.equal(watch.raws.some((raw) => raw.includes(secret)), false);
  assert.equal(
    new TextDecoder().decode(await open(phoneKeys.privateKey, phoneKeys.publicKey, pairingKey, DESKTOP_TO_PHONE, pairId, event1.envelope, 1)),
    secret,
  );
  const wrong = generateKeyPair();
  await assert.rejects(() => open(wrong.privateKey, wrong.publicKey, pairingKey, DESKTOP_TO_PHONE, pairId, event1.envelope, 1));
  await assert.rejects(() => open(phoneKeys.privateKey, phoneKeys.publicKey, pairingKey, DESKTOP_TO_PHONE, pairId, event1.envelope, 2), /seq mismatch/);

  const commandText = 'PHONE-COMMAND-' + randomBytes(8).toString('hex');
  const command = await seal(pairingKey, desktopKeys.publicKey, PHONE_TO_DESKTOP, pairId, 1, new TextEncoder().encode(commandText));
  const sent = await send('/api/phone/send', {
    cookie: owner.cookie,
    data: { pair_id: pairId, client_id: 'cmd-1', seq: 1, kind: 'send', envelope: command },
  });
  assert.equal(sent.status, 200);
  const cmd = await desktop.next('cmd');
  assert.equal(JSON.stringify(cmd).includes(commandText), false);
  assert.equal(desktop.raws.some((raw) => raw.includes(commandText)), false);
  assert.equal(
    new TextDecoder().decode(await open(desktopKeys.privateKey, desktopKeys.publicKey, pairingKey, PHONE_TO_DESKTOP, pairId, cmd.envelope, 1)),
    commandText,
  );

  const files = filesUnder(fixture.state);
  assert.ok(files.length > 0);
  for (const file of files) {
    const bytes = readFileSync(file);
    assert.equal(bytes.includes(secret), false, 'plaintext leaked into ' + file);
    assert.equal(bytes.includes(commandText), false, 'plaintext leaked into ' + file);
  }
  assert.equal(fixture.log().includes(secret), false);
  assert.equal(fixture.log().includes(commandText), false);

  for (let seq = 2; seq <= 201; seq++) {
    desktop.ws.send(JSON.stringify({ t: 'event', pair_id: pairId, seq, kind: 'delta', envelope: envelope(seq) }));
  }
  await waitFor(() => watch.messages.filter((m) => m.t === 'event').length >= 200, 30000);
  const seqs = watch.messages.filter((m) => m.t === 'event').map((m) => m.seq).sort((a, b) => a - b);
  assert.deepEqual([seqs[0], seqs[seqs.length - 1], seqs.length], [2, 201, 200]);
  watch.ws.close();
  await watch.closed;

  const watch2 = socket(t, base + '/api/phone/watch/' + pairId, { cookie: owner.cookie, origin });
  await watch2.open;
  await waitFor(() => watch2.messages.filter((m) => m.t === 'event').length >= 200, 30000);
  const replayed = watch2.messages.filter((m) => m.t === 'event').map((m) => m.seq);
  assert.equal(replayed.length, 200);
  assert.equal(Math.min(...replayed), 2);
  assert.equal(Math.max(...replayed), 201);
  watch2.ws.send(JSON.stringify({ t: 'ack', seq: 5 }));
  watch2.ws.send(JSON.stringify({ t: 'ping' }));
  await watch2.next('pong');
  watch2.ws.close();
  await watch2.closed;

  const watch3 = socket(t, base + '/api/phone/watch/' + pairId, { cookie: owner.cookie, origin });
  await watch3.open;
  assert.equal((await watch3.next('event')).seq, 6, 'ack trims the outbox through seq 5');
  await waitFor(() => watch3.messages.filter((m) => m.t === 'event').length >= 195, 30000);
  const rest = watch3.messages.filter((m) => m.t === 'event').map((m) => m.seq);
  assert.equal(rest.length, 195);
  assert.equal(Math.min(...rest), 7);
  assert.equal(Math.max(...rest), 201);
  watch3.ws.close();
});
