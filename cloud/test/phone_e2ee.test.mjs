// 纯 Node 测试：手机端 E2EE 的 X25519 / ChaCha20-Poly1305 实现。
// 用 node:crypto 做交叉向量，不依赖 wrangler。
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createCipheriv, createDecipheriv, createHash, createPrivateKey, createPublicKey, diffieHellman, generateKeyPairSync, hkdfSync } from 'node:crypto';
import {
  ALGORITHM,
  DESKTOP_TO_PHONE,
  PHONE_TO_DESKTOP,
  aeadOpen,
  aeadSeal,
  b64urlDecode,
  b64urlEncode,
  deriveKey,
  generateKeyPair,
  MAX_CIPHERTEXT_BYTES,
  open,
  seal,
  x25519,
} from '../web/phone-e2ee.mjs';

const hex = bytes => Buffer.from(bytes).toString('hex');
const pairingKey = new Uint8Array(32).fill(6);
const fromHex = value => new Uint8Array(Buffer.from(value, 'hex'));

test('x25519 matches RFC 7748 section 6.1', () => {
  const a = fromHex('77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a');
  const b = fromHex('5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb');
  const aPub = x25519(a, fromHex('09' + '00'.repeat(31)));
  const bPub = x25519(b, fromHex('09' + '00'.repeat(31)));
  assert.equal(hex(aPub), '8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a');
  assert.equal(hex(bPub), 'de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f');
  assert.equal(hex(x25519(a, bPub)), '4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742');
  assert.equal(hex(x25519(b, aPub)), '4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742');
});

const spkiPrefix = Buffer.from('302a300506032b656e032100', 'hex');
const pkcs8Prefix = Buffer.from('302e020100300506032b656e04220420', 'hex');

function nodePrivate(raw) {
  return createPrivateKey({ key: Buffer.concat([pkcs8Prefix, Buffer.from(raw)]), format: 'der', type: 'pkcs8' });
}

function nodePublic(raw) {
  return createPublicKey({ key: Buffer.concat([spkiPrefix, Buffer.from(raw)]), format: 'der', type: 'spki' });
}

test('x25519 agrees with node:crypto and generated public keys match', () => {
  for (let i = 0; i < 4; i++) {
    const { privateKey, publicKey } = generateKeyPair();
    const node = generateKeyPairSync('x25519');
    const nodeRaw = node.publicKey.export({ format: 'der', type: 'spki' }).subarray(-32);
    assert.equal(hex(x25519(privateKey, nodeRaw)), hex(diffieHellman({ privateKey: nodePrivate(privateKey), publicKey: nodePublic(nodeRaw) })));
    assert.equal(hex(x25519(node.privateKey.export({ format: 'der', type: 'pkcs8' }).subarray(-32), publicKey)), hex(diffieHellman({ privateKey: node.privateKey, publicKey: nodePublic(publicKey) })));
  }
});

test('aeadSeal matches node:crypto chacha20-poly1305 and aeadOpen round-trips', () => {
  const key = new Uint8Array(createHash('sha256').update('phone-e2ee-test-key').digest());
  const nonce = new Uint8Array(12).fill(7);
  const aad = new TextEncoder().encode('pair-1:3');
  const plaintext = new TextEncoder().encode('你好，手机');
  const sealed = aeadSeal(key, nonce, plaintext, aad);
  const cipher = createCipheriv('chacha20-poly1305', key, nonce, { authTagLength: 16 });
  cipher.setAAD(aad);
  const expected = Buffer.concat([cipher.update(plaintext), cipher.final(), cipher.getAuthTag()]);
  assert.equal(hex(sealed), expected.toString('hex'));
  assert.deepEqual(aeadOpen(key, nonce, sealed, aad), plaintext);

  const decipher = createDecipheriv('chacha20-poly1305', key, nonce, { authTagLength: 16 });
  decipher.setAAD(aad);
  decipher.setAuthTag(sealed.subarray(sealed.length - 16));
  assert.deepEqual(new Uint8Array(Buffer.concat([decipher.update(sealed.subarray(0, sealed.length - 16)), decipher.final()])), plaintext);
});

test('deriveKey matches the agreed HKDF transcript', async () => {
  const shared = new Uint8Array(32).fill(3);
  const eph = new Uint8Array(32).fill(4);
  const peer = new Uint8Array(32).fill(5);
  const info = Buffer.concat([
    Buffer.from('kiana-phone-v2'), Buffer.from(DESKTOP_TO_PHONE), eph, peer, Buffer.from('pair-xyz'),
  ]);
  const expected = new Uint8Array(hkdfSync('sha256', shared, pairingKey, info, 32));
  assert.deepEqual(await deriveKey(pairingKey, shared, eph, peer, DESKTOP_TO_PHONE, 'pair-xyz'), expected);
});

test('seal/open round-trips with fresh ephemeral keys per frame', async () => {
  const a = generateKeyPair();
  const b = generateKeyPair();
  const first = await seal(pairingKey, b.publicKey, DESKTOP_TO_PHONE, 'pair-1', 1, new TextEncoder().encode('第一条'));
  const second = await seal(pairingKey, b.publicKey, DESKTOP_TO_PHONE, 'pair-1', 2, new TextEncoder().encode('第二条'));
  assert.equal(first.algorithm, ALGORITHM);
  assert.notEqual(first.ephemeral_pub_b64, second.ephemeral_pub_b64);
  assert.notEqual(first.nonce_b64, second.nonce_b64);
  assert.equal(new TextDecoder().decode(await open(b.privateKey, b.publicKey, pairingKey, DESKTOP_TO_PHONE, 'pair-1', first, 1)), '第一条');
  assert.equal(new TextDecoder().decode(await open(b.privateKey, b.publicKey, pairingKey, DESKTOP_TO_PHONE, 'pair-1', second, 2)), '第二条');
});

test('open rejects a wrong key, tampered ciphertext, tampered ephemeral key and wrong pair', async () => {
  const a = generateKeyPair();
  const b = generateKeyPair();
  const wrong = generateKeyPair();
  const envelope = await seal(pairingKey, b.publicKey, DESKTOP_TO_PHONE, 'pair-1', 1, new TextEncoder().encode('秘密'));

  await assert.rejects(() => open(wrong.privateKey, wrong.publicKey, pairingKey, DESKTOP_TO_PHONE, 'pair-1', envelope, 1));

  const raw = b64urlDecode(envelope.ciphertext_b64);
  raw[0] ^= 1;
  await assert.rejects(() => open(b.privateKey, b.publicKey, pairingKey, DESKTOP_TO_PHONE, 'pair-1', { ...envelope, ciphertext_b64: b64urlEncode(raw) }, 1));

  const eph = b64urlDecode(envelope.ephemeral_pub_b64);
  eph[0] ^= 1;
  await assert.rejects(() => open(b.privateKey, b.publicKey, pairingKey, DESKTOP_TO_PHONE, 'pair-1', { ...envelope, ephemeral_pub_b64: b64urlEncode(eph) }, 1));

  await assert.rejects(() => open(b.privateKey, b.publicKey, pairingKey, DESKTOP_TO_PHONE, 'pair-2', envelope, 1));
});

test('open rejects a replayed envelope when the outer sequence moved on', async () => {
  const a = generateKeyPair();
  const b = generateKeyPair();
  const envelope = await seal(pairingKey, b.publicKey, DESKTOP_TO_PHONE, 'pair-1', 1, new TextEncoder().encode('第一条'));
  assert.equal(new TextDecoder().decode(await open(b.privateKey, b.publicKey, pairingKey, DESKTOP_TO_PHONE, 'pair-1', envelope, 1)), '第一条');
  await assert.rejects(() => open(b.privateKey, b.publicKey, pairingKey, DESKTOP_TO_PHONE, 'pair-1', envelope, 2), /seq mismatch/);
  await assert.rejects(() => open(b.privateKey, b.publicKey, pairingKey, DESKTOP_TO_PHONE, 'pair-1', { ...envelope, aad_seq: 2 }, 1), /seq mismatch/);
  await assert.rejects(() => open(b.privateKey, b.publicKey, pairingKey, DESKTOP_TO_PHONE, 'pair-1', envelope, undefined), /seq mismatch/);
});

test('open binds the outer sequence to the envelope aad_seq', async () => {
  const a = generateKeyPair();
  const b = generateKeyPair();
  const envelope = await seal(pairingKey, b.publicKey, DESKTOP_TO_PHONE, 'pair-1', 1, new TextEncoder().encode('第一条'));
  assert.equal(new TextDecoder().decode(await open(b.privateKey, b.publicKey, pairingKey, DESKTOP_TO_PHONE, 'pair-1', envelope, 1)), '第一条');
  await assert.rejects(() => open(b.privateKey, b.publicKey, pairingKey, DESKTOP_TO_PHONE, 'pair-1', envelope, 2), /seq mismatch/);
});

test('seal and open enforce the 48 KiB ciphertext cap', async () => {
  const a = generateKeyPair();
  const b = generateKeyPair();
  const envelope = await seal(pairingKey, b.publicKey, DESKTOP_TO_PHONE, 'pair-1', 1, new Uint8Array(MAX_CIPHERTEXT_BYTES - 16));
  assert.equal(b64urlDecode(envelope.ciphertext_b64).length, MAX_CIPHERTEXT_BYTES);
  await assert.rejects(
    () => seal(pairingKey, b.publicKey, DESKTOP_TO_PHONE, 'pair-1', 2, new Uint8Array(MAX_CIPHERTEXT_BYTES - 15)),
    /ciphertext too large/,
  );
  await assert.rejects(
    () => open(b.privateKey, b.publicKey, pairingKey, DESKTOP_TO_PHONE, 'pair-1', { ...envelope, ciphertext_b64: b64urlEncode(new Uint8Array(MAX_CIPHERTEXT_BYTES + 1)) }, 1),
    /bad ciphertext/,
  );
});

test('aeadSeal and deriveKey match the fixed Rust cross vectors', async () => {
  const sealed = aeadSeal(
    fromHex('93d49470a0aebfabbfd437c1d544ab9bb5a3ffe63b8ff34b7a5fb8077eea8d13'),
    new Uint8Array(12).fill(7),
    new TextEncoder().encode('你好，手机'),
    new TextEncoder().encode('pair-1:3'),
  );
  assert.equal(hex(sealed), 'a2831cf7729d7db05c7a82e8482bdd9bb81cef614d3889683479b5143b8fa7');
  assert.equal(
    hex(await deriveKey(pairingKey, new Uint8Array(32).fill(3), new Uint8Array(32).fill(4), new Uint8Array(32).fill(5), DESKTOP_TO_PHONE, 'pair-xyz')),
    '727295ee7d68c7cc435189e71a8df090b34648937c6637c1b2f28abebc40ac7c',
  );
});

test('base64url round-trips without padding or plus/slash', () => {
  const bytes = new Uint8Array([0, 1, 2, 250, 251, 252, 253, 254, 255]);
  const encoded = b64urlEncode(bytes);
  assert.match(encoded, /^[A-Za-z0-9_-]+$/);
  assert.deepEqual(b64urlDecode(encoded), bytes);
  assert.equal(b64urlEncode(new Uint8Array([251, 255])), '-_8');
  assert.throws(() => b64urlDecode('-_8='), /bad base64url/);
  assert.throws(() => b64urlDecode('-_9'), /bad base64url/);
});

test('paired frames require matching pairing information and direction', async () => {
  const { privateKey, publicKey } = generateKeyPair();
  const otherPairing = new Uint8Array(32).fill(7);
  const message = new TextEncoder().encode('你好');
  const frame = await seal(pairingKey, publicKey, DESKTOP_TO_PHONE, 'pair-1', 1, message);
  await assert.rejects(() => open(privateKey, publicKey, null, DESKTOP_TO_PHONE, 'pair-1', frame, 1), /invalid pairing/);
  await assert.rejects(() => open(privateKey, publicKey, otherPairing, DESKTOP_TO_PHONE, 'pair-1', frame, 1), /bad tag/);
  await assert.rejects(() => open(privateKey, publicKey, pairingKey, PHONE_TO_DESKTOP, 'pair-1', frame, 1), /bad tag/);
  assert.deepEqual(await open(privateKey, publicKey, pairingKey, DESKTOP_TO_PHONE, 'pair-1', frame, 1), message);
});

test('paired message and approval match the desktop frame vectors', async () => {
  const alice = fromHex('77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a');
  const bob = fromHex('5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb');
  const base = fromHex('09' + '00'.repeat(31));
  const cases = [
    {
      direction: DESKTOP_TO_PHONE, sender: alice, recipient: bob,
      ciphertext: 'cn5LhuwaSwiWHX6IVC4jLJ_Zx7icnAr5VyshAyuqKHpCfcnL8d5hSqiVTTAuAWPDjTVs2tiypt0z3aPfVt7J0EfrrrymRZfRXQs55zOIhcmQLIsQ8QygX2-8eqIfPQNbUJgADtS5GfTfrFrblLY',
      payload: { type: 'snapshot', messages: [{ role: 'assistant', text: 'hello' }], approvals: [{ id: 'a1' }] },
    },
    {
      direction: PHONE_TO_DESKTOP, sender: bob, recipient: alice,
      ciphertext: '4JBjIgE0VMjlIyTu_4alWCyVKgY4VaNcHyJ1_6vEZmMPFtRTiAieSVvv-4kStym8KYA1ao_C-mCSadJiqMza1Q4LqJRRcPrhfesSArI',
      payload: { type: 'approve', approval_id: 'a1', decision: 'allow_once' },
    },
  ];
  for (const [index, { direction, sender, recipient, ciphertext, payload }] of cases.entries()) {
    const seq = index + 1;
    const envelope = {
      algorithm: ALGORITHM,
      ephemeral_pub_b64: b64urlEncode(x25519(sender, base)),
      nonce_b64: b64urlEncode(new Uint8Array(12).fill(seq)),
      ciphertext_b64: ciphertext,
      aad_seq: seq,
    };
    const plain = await open(recipient, x25519(recipient, base), pairingKey, direction, 'pair-fixed', envelope, seq);
    assert.deepEqual(JSON.parse(new TextDecoder().decode(plain)), payload);
  }
});
