//! 手机接续的端到端加密：X25519 + ChaCha20-Poly1305。
//!
//! 与 `cloud/web/phone-e2ee.mjs` 同线格式：
//!   key = HKDF-SHA256(pairing_key, shared, "kiana-phone-v2" || direction || eph_pub || peer_static_pub || pair_id)
//!   AAD = pair_id || ":" || seq
//!
//! `peer_static_pub` 是这一帧收件方的静态公钥：发送方传对端公钥，接收方传自己公钥。
//! 每帧发送方生成新的临时 X25519 密钥对。标量乘用 `ring::agreement` 的 X25519；
//! 测试里有 RFC 7748 的测试向量。

use ring::aead;
use ring::agreement;
use ring::hkdf;
use zeroize::Zeroizing;

use super::PhoneError;

pub const ALGORITHM: &str = "x25519-chacha20poly1305-v2";
/// 单帧密文（含 Poly1305 tag）的字节上限，和 `cloud/web/phone-e2ee.mjs` 的 `MAX_CIPHERTEXT_BYTES` 一致。
pub const MAX_CIPHERTEXT_BYTES: usize = 48 * 1024;

pub struct PairingKey(Zeroizing<[u8; 32]>);

impl PairingKey {
    pub(crate) fn generate() -> Result<Self, PhoneError> {
        let mut secret = Zeroizing::new([0u8; 32]);
        getrandom::fill(secret.as_mut()).map_err(|_| PhoneError::msg("随机数不可用"))?;
        Ok(Self(secret))
    }

    pub(crate) fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    #[cfg(test)]
    pub(crate) fn for_test(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }
}

#[derive(Clone, Copy)]
pub enum Direction {
    DesktopToPhone,
    PhoneToDesktop,
}

impl Direction {
    fn label(self) -> &'static [u8] {
        match self {
            Self::DesktopToPhone => b"desktop-to-phone",
            Self::PhoneToDesktop => b"phone-to-desktop",
        }
    }
}

#[derive(Clone)]
pub struct SecretKey([u8; 32]);

impl Drop for SecretKey {
    fn drop(&mut self) {
        self.0.fill(0);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PublicKey([u8; 32]);

impl PublicKey {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// 一帧的加密信封，字段和 `E2eeEnvelope` 的 JSON 形状一致。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Envelope {
    pub algorithm: String,
    pub ephemeral_pub_b64: String,
    pub nonce_b64: String,
    pub ciphertext_b64: String,
    pub aad_seq: u64,
}

impl Envelope {
    pub fn to_value(&self) -> serde_json::Value {
        serde_json::json!({
            "algorithm": self.algorithm,
            "ephemeral_pub_b64": self.ephemeral_pub_b64,
            "nonce_b64": self.nonce_b64,
            "ciphertext_b64": self.ciphertext_b64,
            "aad_seq": self.aad_seq,
        })
    }

    pub fn from_value(value: &serde_json::Value) -> Option<Self> {
        let object = value.as_object()?;
        if object.len() != 5 {
            return None;
        }
        Some(Self {
            algorithm: object.get("algorithm")?.as_str()?.to_string(),
            ephemeral_pub_b64: object.get("ephemeral_pub_b64")?.as_str()?.to_string(),
            nonce_b64: object.get("nonce_b64")?.as_str()?.to_string(),
            ciphertext_b64: object.get("ciphertext_b64")?.as_str()?.to_string(),
            aad_seq: object.get("aad_seq")?.as_u64()?,
        })
    }
}

pub(crate) fn generate() -> Result<(SecretKey, PublicKey), PhoneError> {
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).map_err(|_| PhoneError::msg("随机数不可用"))?;
    let public = x25519_shared(&secret, &BASE_POINT)?;
    Ok((SecretKey(secret), PublicKey(public)))
}

pub fn seal(
    pairing: &PairingKey,
    peer: &PublicKey,
    direction: Direction,
    pair_id: &str,
    seq: u64,
    plaintext: &[u8],
) -> Result<Envelope, PhoneError> {
    let (ephemeral_secret, ephemeral_public) = generate()?;
    let shared = Zeroizing::new(x25519_shared(&ephemeral_secret.0, &peer.0)?);
    let key = derive_key(
        pairing,
        &shared,
        &ephemeral_public.0,
        &peer.0,
        direction,
        pair_id,
    )?;
    let mut nonce = [0u8; 12];
    getrandom::fill(&mut nonce).map_err(|_| PhoneError::msg("随机数不可用"))?;
    let aad = format!("{pair_id}:{seq}");
    let mut data = plaintext.to_vec();
    let key = aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::CHACHA20_POLY1305, key.as_slice())
            .map_err(|_| PhoneError::msg("加密不可用"))?,
    );
    key.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key(nonce),
        aead::Aad::from(aad.as_bytes()),
        &mut data,
    )
    .map_err(|_| PhoneError::msg("加密失败"))?;
    if data.len() > MAX_CIPHERTEXT_BYTES {
        return Err(PhoneError::msg("密文过大"));
    }
    Ok(Envelope {
        algorithm: ALGORITHM.to_string(),
        ephemeral_pub_b64: b64url_encode(&ephemeral_public.0),
        nonce_b64: b64url_encode(&nonce),
        ciphertext_b64: b64url_encode(&data),
        aad_seq: seq,
    })
}

pub fn open(
    secret: &SecretKey,
    own: &PublicKey,
    pairing: &PairingKey,
    direction: Direction,
    pair_id: &str,
    expected_seq: u64,
    envelope: &Envelope,
) -> Result<Vec<u8>, PhoneError> {
    if envelope.algorithm != ALGORITHM {
        return Err(PhoneError::msg("不支持的加密算法"));
    }
    if envelope.aad_seq != expected_seq {
        return Err(PhoneError::msg("序号不匹配"));
    }
    let ephemeral = b64url_decode(&envelope.ephemeral_pub_b64)
        .filter(|bytes| bytes.len() == 32)
        .ok_or_else(|| PhoneError::msg("临时公钥无效"))?;
    let mut ephemeral_pub = [0u8; 32];
    ephemeral_pub.copy_from_slice(&ephemeral);
    let nonce = b64url_decode(&envelope.nonce_b64)
        .filter(|bytes| bytes.len() == 12)
        .ok_or_else(|| PhoneError::msg("nonce 无效"))?;
    let mut nonce_array = [0u8; 12];
    nonce_array.copy_from_slice(&nonce);
    let mut body = b64url_decode(&envelope.ciphertext_b64)
        .filter(|bytes| bytes.len() >= 16 && bytes.len() <= MAX_CIPHERTEXT_BYTES)
        .ok_or_else(|| PhoneError::msg("密文无效"))?;
    let shared = Zeroizing::new(x25519_shared(&secret.0, &ephemeral_pub)?);
    let key = derive_key(pairing, &shared, &ephemeral_pub, &own.0, direction, pair_id)?;
    let aad = format!("{pair_id}:{expected_seq}");
    let key = aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::CHACHA20_POLY1305, key.as_slice())
            .map_err(|_| PhoneError::msg("解密不可用"))?,
    );
    let plain = key
        .open_in_place(
            aead::Nonce::assume_unique_for_key(nonce_array),
            aead::Aad::from(aad.as_bytes()),
            &mut body,
        )
        .map_err(|_| PhoneError::msg("无法解密"))?;
    Ok(plain.to_vec())
}

fn derive_key(
    pairing: &PairingKey,
    shared: &[u8; 32],
    ephemeral: &[u8; 32],
    peer_static: &[u8; 32],
    direction: Direction,
    pair_id: &str,
) -> Result<Zeroizing<[u8; 32]>, PhoneError> {
    let info = [
        b"kiana-phone-v2".as_slice(),
        direction.label(),
        ephemeral.as_slice(),
        peer_static.as_slice(),
        pair_id.as_bytes(),
    ];
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, pairing.as_bytes()).extract(shared);
    let mut key = Zeroizing::new([0; 32]);
    prk.expand(&info, &aead::CHACHA20_POLY1305)
        .and_then(|output| output.fill(key.as_mut()))
        .map_err(|_| PhoneError::msg("无法建立手机连接密钥"))?;
    Ok(key)
}

pub fn b64url_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0] as u32;
        let second = chunk.get(1).copied().unwrap_or(0) as u32;
        let third = chunk.get(2).copied().unwrap_or(0) as u32;
        let combined = (first << 16) | (second << 8) | third;
        out.push(ALPHABET[(combined >> 18) as usize & 63] as char);
        out.push(ALPHABET[(combined >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(combined >> 6) as usize & 63] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[combined as usize & 63] as char);
        }
    }
    out
}

pub fn b64url_decode(text: &str) -> Option<Vec<u8>> {
    let mut values = Vec::with_capacity(text.len());
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        };
        values.push(value);
    }
    if values.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(values.len() / 4 * 3 + 2);
    for chunk in values.chunks(4) {
        let mut combined = 0u32;
        for (index, value) in chunk.iter().enumerate() {
            combined |= (*value as u32) << (18 - index * 6);
        }
        out.push((combined >> 16) as u8);
        if chunk.len() > 2 {
            out.push((combined >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(combined as u8);
        }
    }
    if b64url_encode(&out) != text {
        return None;
    }
    Some(out)
}

const BASE_POINT: [u8; 32] = {
    let mut point = [0u8; 32];
    point[0] = 9;
    point
};

/// ring 的 `EphemeralPrivateKey` 只能现生成、不能从字节构造；用一个返回固定字节的
/// `SecureRandom` 喂给 `generate`，拿到的就是存下来的那个标量。ring 内部对标量做
/// RFC 7748 的 clamp、对点做最高位掩码，和 JS 的 `x25519` 一致。
#[allow(deprecated)]
fn x25519_shared(scalar: &[u8; 32], point: &[u8; 32]) -> Result<[u8; 32], PhoneError> {
    let rng = ring::test::rand::FixedSliceRandom { bytes: &scalar[..] };
    let private = agreement::EphemeralPrivateKey::generate(&agreement::X25519, &rng)
        .map_err(|_| PhoneError::msg("密钥协商不可用"))?;
    let peer = agreement::UnparsedPublicKey::new(&agreement::X25519, *point);
    agreement::agree_ephemeral(private, &peer, |shared| {
        let mut out = [0u8; 32];
        out.copy_from_slice(shared);
        out
    })
    .map_err(|_| PhoneError::msg("密钥协商失败"))
}

#[cfg(test)]
fn x25519(scalar: &[u8; 32], point: &[u8; 32]) -> [u8; 32] {
    x25519_shared(scalar, point).unwrap_or([0u8; 32])
}

#[cfg(test)]
mod tests;
