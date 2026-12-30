// 手机和电脑之间的端到端加密：X25519 + ChaCha20-Poly1305，纯 JS，无第三方库。
// 与 crates/kiana-coding-agent/src/phone_remote/e2ee.rs 的线格式一致：
//   key = HKDF-SHA256(pairing_key, shared, "kiana-phone-v2" || direction || eph_pub || peer_static_pub || pair_id)
//   AAD = pair_id || ":" || seq
//   每帧发送方生成新的临时 X25519 密钥对。
// peer_static_pub 指这一帧收件方的静态公钥：发送方传对端的公钥，接收方传自己的公钥，
// 这样两边算出的 key 相同。

export const ALGORITHM = 'x25519-chacha20poly1305-v2';
export const DESKTOP_TO_PHONE = 'desktop-to-phone';
export const PHONE_TO_DESKTOP = 'phone-to-desktop';

/** 单帧密文（含 16 字节 tag）的硬上限：48 KiB。 */
export const MAX_CIPHERTEXT_BYTES = 48 * 1024;

const FIELD = (1n << 255n) - 19n;
const A24 = 121665n;
const BASE_POINT = new Uint8Array(32);
BASE_POINT[0] = 9;

const encoder = new TextEncoder();

function mod(a) {
  const r = a % FIELD;
  return r < 0n ? r + FIELD : r;
}

function modPow(base, exp) {
  let result = 1n;
  base = mod(base);
  while (exp > 0n) {
    if (exp & 1n) result = mod(result * base);
    base = mod(base * base);
    exp >>= 1n;
  }
  return result;
}

function bytesToBigIntLE(bytes) {
  let n = 0n;
  for (let i = bytes.length - 1; i >= 0; i--) n = (n << 8n) | BigInt(bytes[i]);
  return n;
}

function bigIntToBytesLE(n, length) {
  const out = new Uint8Array(length);
  for (let i = 0; i < length; i++) {
    out[i] = Number(n & 0xffn);
    n >>= 8n;
  }
  return out;
}

export function x25519(scalar, point) {
  const k = new Uint8Array(scalar);
  k[0] &= 248;
  k[31] = (k[31] & 127) | 64;
  const kNum = bytesToBigIntLE(k);
  const u = bytesToBigIntLE(point) & ((1n << 255n) - 1n);
  const x1 = u;
  let x2 = 1n;
  let z2 = 0n;
  let x3 = u;
  let z3 = 1n;
  let swap = 0n;
  for (let t = 254; t >= 0; t--) {
    const kt = (kNum >> BigInt(t)) & 1n;
    swap ^= kt;
    if (swap) {
      [x2, x3] = [x3, x2];
      [z2, z3] = [z3, z2];
    }
    swap = kt;
    const a = mod(x2 + z2);
    const aa = mod(a * a);
    const b = mod(x2 - z2);
    const bb = mod(b * b);
    const e = mod(aa - bb);
    const c = mod(x3 + z3);
    const d = mod(x3 - z3);
    const da = mod(d * a);
    const cb = mod(c * b);
    x3 = mod((da + cb) * (da + cb));
    z3 = mod(x1 * mod(da - cb) * mod(da - cb));
    x2 = mod(aa * bb);
    z2 = mod(e * (aa + A24 * e));
  }
  if (swap) {
    [x2, x3] = [x3, x2];
    [z2, z3] = [z3, z2];
  }
  return bigIntToBytesLE(mod(x2 * modPow(z2, FIELD - 2n)), 32);
}

export function generateKeyPair() {
  const privateKey = crypto.getRandomValues(new Uint8Array(32));
  const publicKey = x25519(privateKey, BASE_POINT);
  return { privateKey, publicKey };
}

export function b64urlEncode(bytes) {
  let binary = '';
  for (let i = 0; i < bytes.length; i++) binary += String.fromCharCode(bytes[i]);
  return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

export function b64urlDecode(value) {
  if (!/^[A-Za-z0-9_-]*$/.test(value) || value.length % 4 === 1) throw new Error('bad base64url');
  const padded = value.replace(/-/g, '+').replace(/_/g, '/');
  const binary = atob(padded + '='.repeat((4 - (padded.length % 4)) % 4));
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
  if (b64urlEncode(out) !== value) throw new Error('bad base64url');
  return out;
}

function concat(...parts) {
  let total = 0;
  for (const part of parts) total += part.length;
  const out = new Uint8Array(total);
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.length;
  }
  return out;
}

export async function deriveKey(pairingKey, shared, ephemeralPub, peerStaticPub, direction, pairId) {
  if (!(pairingKey instanceof Uint8Array) || pairingKey.length !== 32) throw new Error('invalid pairing');
  if (direction !== DESKTOP_TO_PHONE && direction !== PHONE_TO_DESKTOP) throw new Error('invalid direction');
  if (!shared.some((byte) => byte !== 0)) throw new Error('invalid shared key');
  const material = await crypto.subtle.importKey('raw', shared, 'HKDF', false, ['deriveBits']);
  const info = concat(encoder.encode('kiana-phone-v2'), encoder.encode(direction), ephemeralPub, peerStaticPub, encoder.encode(pairId));
  return new Uint8Array(await crypto.subtle.deriveBits({
    name: 'HKDF',
    hash: 'SHA-256',
    salt: pairingKey,
    info,
  }, material, 256));
}

function rotl(value, count) {
  return ((value << count) | (value >>> (32 - count))) >>> 0;
}

function quarterRound(state, a, b, c, d) {
  state[a] = (state[a] + state[b]) >>> 0;
  state[d] = rotl(state[d] ^ state[a], 16);
  state[c] = (state[c] + state[d]) >>> 0;
  state[b] = rotl(state[b] ^ state[c], 12);
  state[a] = (state[a] + state[b]) >>> 0;
  state[d] = rotl(state[d] ^ state[a], 8);
  state[c] = (state[c] + state[d]) >>> 0;
  state[b] = rotl(state[b] ^ state[c], 7);
}

function readU32LE(bytes, offset) {
  return (bytes[offset] | (bytes[offset + 1] << 8) | (bytes[offset + 2] << 16) | (bytes[offset + 3] << 24)) >>> 0;
}

function writeU32LE(out, offset, value) {
  out[offset] = value & 0xff;
  out[offset + 1] = (value >>> 8) & 0xff;
  out[offset + 2] = (value >>> 16) & 0xff;
  out[offset + 3] = (value >>> 24) & 0xff;
}

function chacha20Block(key, counter, nonce) {
  const state = new Uint32Array(16);
  state[0] = 0x61707865;
  state[1] = 0x3320646e;
  state[2] = 0x79622d32;
  state[3] = 0x6b206574;
  for (let i = 0; i < 8; i++) state[4 + i] = readU32LE(key, i * 4);
  state[12] = counter >>> 0;
  for (let i = 0; i < 3; i++) state[13 + i] = readU32LE(nonce, i * 4);
  const working = new Uint32Array(state);
  for (let i = 0; i < 10; i++) {
    quarterRound(working, 0, 4, 8, 12);
    quarterRound(working, 1, 5, 9, 13);
    quarterRound(working, 2, 6, 10, 14);
    quarterRound(working, 3, 7, 11, 15);
    quarterRound(working, 0, 5, 10, 15);
    quarterRound(working, 1, 6, 11, 12);
    quarterRound(working, 2, 7, 8, 13);
    quarterRound(working, 3, 4, 9, 14);
  }
  const out = new Uint8Array(64);
  for (let i = 0; i < 16; i++) writeU32LE(out, i * 4, (working[i] + state[i]) >>> 0);
  return out;
}

function chacha20Xor(key, nonce, counter, data) {
  const out = new Uint8Array(data.length);
  for (let offset = 0, block = counter; offset < data.length; offset += 64, block++) {
    const stream = chacha20Block(key, block, nonce);
    const limit = Math.min(64, data.length - offset);
    for (let i = 0; i < limit; i++) out[offset + i] = data[offset + i] ^ stream[i];
  }
  return out;
}

function pad16(length) {
  return (16 - (length % 16)) % 16;
}

function poly1305Input(aad, ciphertext) {
  const out = new Uint8Array(aad.length + pad16(aad.length) + ciphertext.length + pad16(ciphertext.length) + 16);
  let offset = 0;
  out.set(aad, offset);
  offset += aad.length + pad16(aad.length);
  out.set(ciphertext, offset);
  offset += ciphertext.length + pad16(ciphertext.length);
  const view = new DataView(out.buffer);
  view.setBigUint64(offset, BigInt(aad.length), true);
  view.setBigUint64(offset + 8, BigInt(ciphertext.length), true);
  return out;
}

function poly1305(message, key) {
  const r = bytesToBigIntLE(key.subarray(0, 16)) & 0x0ffffffc0ffffffc0ffffffc0fffffffn;
  const s = bytesToBigIntLE(key.subarray(16, 32));
  const prime = (1n << 130n) - 5n;
  let accumulator = 0n;
  for (let i = 0; i < message.length; i += 16) {
    const chunk = message.subarray(i, Math.min(i + 16, message.length));
    const n = bytesToBigIntLE(chunk) + (1n << BigInt(8 * chunk.length));
    accumulator = ((accumulator + n) * r) % prime;
  }
  return bigIntToBytesLE((accumulator + s) & ((1n << 128n) - 1n), 16);
}

export function aeadSeal(key, nonce, plaintext, aad) {
  const polyKey = chacha20Block(key, 0, nonce).slice(0, 32);
  const ciphertext = chacha20Xor(key, nonce, 1, plaintext);
  const tag = poly1305(poly1305Input(aad, ciphertext), polyKey);
  const out = new Uint8Array(ciphertext.length + 16);
  out.set(ciphertext);
  out.set(tag, ciphertext.length);
  return out;
}

export function aeadOpen(key, nonce, sealed, aad) {
  if (sealed.length < 16) throw new Error('ciphertext too short');
  const ciphertext = sealed.subarray(0, sealed.length - 16);
  const tag = sealed.subarray(sealed.length - 16);
  const polyKey = chacha20Block(key, 0, nonce).slice(0, 32);
  const expected = poly1305(poly1305Input(aad, ciphertext), polyKey);
  let diff = 0;
  for (let i = 0; i < 16; i++) diff |= expected[i] ^ tag[i];
  if (diff !== 0) throw new Error('bad tag');
  return chacha20Xor(key, nonce, 1, ciphertext);
}

export async function seal(pairingKey, peerPublicKey, direction, pairId, seq, plaintext) {
  const ephemeral = generateKeyPair();
  const shared = x25519(ephemeral.privateKey, peerPublicKey);
  ephemeral.privateKey.fill(0);
  let key;
  try {
    key = await deriveKey(pairingKey, shared, ephemeral.publicKey, peerPublicKey, direction, pairId);
    const nonce = crypto.getRandomValues(new Uint8Array(12));
    const aad = encoder.encode(`${pairId}:${seq}`);
    const sealed = aeadSeal(key, nonce, plaintext, aad);
    if (sealed.length > MAX_CIPHERTEXT_BYTES) throw new Error('ciphertext too large');
    return {
      algorithm: ALGORITHM,
      ephemeral_pub_b64: b64urlEncode(ephemeral.publicKey),
      nonce_b64: b64urlEncode(nonce),
      ciphertext_b64: b64urlEncode(sealed),
      aad_seq: seq,
    };
  } finally {
    shared.fill(0);
    key?.fill(0);
  }
}

export async function open(privateKey, ownPublicKey, pairingKey, direction, pairId, envelope, expectedSeq) {
  if (envelope.algorithm !== ALGORITHM) throw new Error('unsupported algorithm');
  if (envelope.aad_seq !== expectedSeq) throw new Error('seq mismatch');
  const ephemeralPub = b64urlDecode(envelope.ephemeral_pub_b64);
  if (ephemeralPub.length !== 32) throw new Error('bad ephemeral key');
  const nonce = b64urlDecode(envelope.nonce_b64);
  if (nonce.length !== 12) throw new Error('bad nonce');
  const sealed = b64urlDecode(envelope.ciphertext_b64);
  if (sealed.length < 16 || sealed.length > MAX_CIPHERTEXT_BYTES) throw new Error('bad ciphertext');
  const shared = x25519(privateKey, ephemeralPub);
  let key;
  try {
    key = await deriveKey(pairingKey, shared, ephemeralPub, ownPublicKey, direction, pairId);
    const aad = encoder.encode(`${pairId}:${expectedSeq}`);
    return aeadOpen(key, nonce, sealed, aad);
  } finally {
    shared.fill(0);
    key?.fill(0);
  }
}
