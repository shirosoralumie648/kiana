//! 为自更新入口加载受信任的 Ed25519 公钥，并校验下载的发布清单原始字节。
//!
//! # 信任与错误处理
//! 运行时非空配置优先，其次为编译时配置。清单的 `keyId` 只用于选择已配置的公钥，
//! 缺失配置、公钥不受信任或签名错误都会在读取归档前中止更新。

use std::collections::BTreeMap;
use std::env::{self, VarError};

pub(super) use ed25519_dalek::SIGNATURE_LENGTH;
use ed25519_dalek::{PUBLIC_KEY_LENGTH, Signature, VerifyingKey};
const KEY_ENV: &str = "KIANA_RELEASE_UPDATE_KEYS";
const INVALID_KEYS: &str = "invalid release update key configuration";

pub(super) struct TrustedUpdateKeys(BTreeMap<String, VerifyingKey>);

impl TrustedUpdateKeys {
    pub(super) fn configured() -> Result<Self, String> {
        match env::var(KEY_ENV) {
            Ok(config) if !config.is_empty() => Self::parse(&config),
            Err(VarError::NotUnicode(_)) => Err(format!("{INVALID_KEYS}: {KEY_ENV} is not UTF-8")),
            Ok(_) | Err(VarError::NotPresent) => Self::parse(
                option_env!("KIANA_RELEASE_UPDATE_KEYS")
                    .filter(|config| !config.is_empty())
                    .or(option_env!("KIANA_DESKTOP_UPDATE_KEYS"))
                    .unwrap_or_default(),
            ),
        }
    }

    fn parse(config: &str) -> Result<Self, String> {
        if config.is_empty() {
            return Err(format!(
                "release signature verification key is not configured ({KEY_ENV})"
            ));
        }
        let mut keys = BTreeMap::new();
        for entry in config.split(',') {
            let (id, hex_key) = entry.trim().split_once('=').ok_or(INVALID_KEYS)?;
            if id.is_empty()
                || id.len() > 128
                || !id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
            {
                return Err(INVALID_KEYS.into());
            }
            let mut bytes = [0; PUBLIC_KEY_LENGTH];
            hex::decode_to_slice(hex_key, &mut bytes).map_err(|_| INVALID_KEYS)?;
            let key = VerifyingKey::from_bytes(&bytes).map_err(|_| INVALID_KEYS)?;
            if key.is_weak() || keys.insert(id.to_owned(), key).is_some() {
                return Err(INVALID_KEYS.into());
            }
        }
        Ok(Self(keys))
    }

    pub(super) fn verify(
        &self,
        key_id: Option<&str>,
        manifest: &[u8],
        signature: &[u8],
    ) -> Result<(), String> {
        let signature: &[u8; SIGNATURE_LENGTH] = signature
            .try_into()
            .map_err(|_| "manifest.json.sig must contain a raw 64-byte Ed25519 signature")?;
        let key_id = key_id
            .filter(|id| !id.is_empty())
            .ok_or("release manifest requires keyId")?;
        let key = self
            .0
            .get(key_id)
            .ok_or("release manifest keyId is not trusted")?;
        key.verify_strict(manifest, &Signature::from_bytes(signature))
            .map_err(|_| "release manifest signature verification failed".into())
    }
}

#[cfg(test)]
mod tests {
    use super::TrustedUpdateKeys;

    #[test]
    fn missing_trust_configuration_fails_closed() {
        assert!(matches!(
            TrustedUpdateKeys::parse(""),
            Err(error) if error.contains("release signature verification key is not configured")
        ));
    }
}
