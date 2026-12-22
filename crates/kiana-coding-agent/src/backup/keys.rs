//! A device generates this recovery secret once per account. Login tokens
//! rotate and must never decrypt a backup. The only way to enroll another
//! reader is to transfer the private recovery file outside the service.
use super::{Result, files};
use kiana_config::cloud::DeviceSession;
use kiana_protocol::mesh_sync::backup::{MAGIC, NONCE_SIZE, Part, valid_object};
use ring::{
    aead, hkdf, hmac,
    rand::{SecureRandom, SystemRandom},
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const KEY_FILE: &str = "KIANA-RECOVERY-V1";
const SECRET_ERROR: &str = "无法读取备份密钥，请使用同一账号的私密恢复文件。";
const CRYPTO: &str = "无法初始化备份加密。";
const AUTH: &str = "备份完整性检查失败，请核对账号和恢复密钥。";
type Seed = Zeroizing<[u8; 32]>;

pub(super) fn account(session: &DeviceSession) -> String {
    hex::encode(Sha256::digest(format!(
        "{}\n{}",
        session.origin, session.account_id
    )))
}
fn path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("backup-{id}.key"))
}

fn encoded(id: &str, seed: &Seed) -> Zeroizing<String> {
    let key = Zeroizing::new(hex::encode(seed.as_slice()));
    Zeroizing::new(format!(
        "{KEY_FILE}\n{id}\n{}\n{}\n",
        key.as_str(),
        Keys::label(id, seed)
    ))
}

fn decode(file: &Path, id: &str) -> Result<Seed> {
    let data = Zeroizing::new(files::read(file, 1024, true).map_err(|_| SECRET_ERROR)?);
    let mut rows = std::str::from_utf8(&data)
        .map_err(|_| SECRET_ERROR)?
        .lines();
    if rows.next() != Some(KEY_FILE) || rows.next() != Some(id) {
        return Err(SECRET_ERROR.into());
    }
    let mut seed = Zeroizing::new([0u8; 32]);
    hex::decode_to_slice(rows.next().ok_or(SECRET_ERROR)?, &mut *seed).map_err(|_| SECRET_ERROR)?;
    if rows.next() != Some(&Keys::label(id, &seed)) || rows.next().is_some() {
        return Err(SECRET_ERROR.into());
    }
    Ok(seed)
}

fn store(dir: &Path, id: &str, seed: &Seed) -> Result<()> {
    let file = path(dir, id);
    let text = encoded(id, seed);
    files::write_new(&file, text.as_bytes())
        .map_err(|_| "无法安全创建备份密钥，未更改已有文件。".into())
}

pub(super) fn import(dir: &Path, id: &str, file: &Path, remote: Option<&str>) -> Result<()> {
    let seed = decode(file, id)?;
    let label = Keys::label(id, &seed);
    if remote.is_some_and(|v| v != label) {
        return Err(SECRET_ERROR.into());
    }
    if local(dir, id) {
        if Keys::load(dir, id, false)?.vault == label {
            return Ok(());
        }
        return Err("已有其他备份密钥。请先安全导出并保存本机密钥。".into());
    }
    store(dir, id, &seed)
}

pub(super) fn export(dir: &Path, id: &str, file: &Path) -> Result<()> {
    let text = encoded(id, &decode(&path(dir, id), id)?);
    files::write_new(file, text.as_bytes())
        .map_err(|_| "需要新的私密文件路径，不能覆盖已有文件。".into())
}
pub(super) fn rotate(dir: &Path, id: &str, archived: &Path) -> Result<()> {
    if local(dir, id) {
        export(dir, id, archived)?;
        fs::remove_file(path(dir, id)).map_err(|_| "无法移走本机旧密钥，已保留导出的恢复文件。")?;
    }
    Keys::load(dir, id, true)?;
    Ok(())
}

pub(super) fn local(dir: &Path, id: &str) -> bool {
    fs::symlink_metadata(path(dir, id)).is_ok()
}

/// Distinct HKDF context values separate authenticated encryption, public
/// opaque identifiers and incremental prefix commitments.
pub(super) struct Keys {
    seal: aead::LessSafeKey,
    names: hmac::Key,
    content: hmac::Key,
    pub vault: String,
}

impl Keys {
    fn label(id: &str, seed: &Seed) -> String {
        let key = hmac::Key::new(hmac::HMAC_SHA256, &seed[..]);
        hex::encode(hmac::sign(&key, format!("Kiana vault v1/{id}").as_bytes()).as_ref())
    }
    pub fn load(dir: &Path, id: &str, create: bool) -> Result<Self> {
        let file = path(dir, id);
        if let Err(e) = fs::symlink_metadata(&file) {
            if e.kind() != ErrorKind::NotFound || !create {
                return Err(
                    "本机没有可用的备份密钥。请从原设备导出后执行 kiana backup key import <文件>。"
                        .into(),
                );
            }
            let mut seed = Zeroizing::new([0; 32]);
            SystemRandom::new().fill(&mut *seed).map_err(|_| CRYPTO)?;
            store(dir, id, &seed)?;
        }
        Self::new(id, &decode(&file, id)?)
    }
    fn new(id: &str, seed: &Seed) -> Result<Self> {
        let secret = hkdf::Salt::new(hkdf::HKDF_SHA256, id.as_bytes()).extract(&seed[..]);
        let algorithm = &aead::AES_256_GCM;
        let seal = secret
            .expand(&[b"kiana-backup/1/aead"], algorithm)
            .map_err(|_| CRYPTO)?;
        let names = secret
            .expand(&[b"kiana-backup/1/names"], hmac::HMAC_SHA256)
            .map_err(|_| CRYPTO)?;
        let content = secret
            .expand(&[b"kiana-backup/1/content"], hmac::HMAC_SHA256)
            .map_err(|_| CRYPTO)?;
        Ok(Self {
            seal: aead::LessSafeKey::new(seal.into()),
            names: names.into(),
            content: content.into(),
            vault: Self::label(id, seed),
        })
    }
    pub fn name(&self, value: &str) -> String {
        hex::encode(hmac::sign(&self.names, value.as_bytes()).as_ref())
    }
    pub fn prefix(&self, stream: &str) -> hmac::Context {
        let mut ctx = hmac::Context::with_key(&self.content);
        ctx.update(stream.as_bytes());
        ctx
    }
    pub fn seal(&self, part: &Part, plain: &[u8]) -> Result<Vec<u8>> {
        let mut nonce = [0; NONCE_SIZE];
        SystemRandom::new().fill(&mut nonce).map_err(|_| CRYPTO)?;
        let mut data = plain.to_vec();
        self.seal
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(part.aad()),
                &mut data,
            )
            .map_err(|_| CRYPTO)?;
        Ok([MAGIC.as_slice(), &nonce, &data].concat())
    }
    pub fn open(&self, part: &Part, input: &mut [u8]) -> Result<Vec<u8>> {
        if !valid_object(input) {
            return Err(AUTH.into());
        }
        let (nonce, body) = input[MAGIC.len()..].split_at_mut(NONCE_SIZE);
        let nonce = aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| AUTH)?;
        let plain = self
            .seal
            .open_in_place(nonce, aead::Aad::from(part.aad()), body)
            .map_err(|_| AUTH)?;
        Ok(plain.to_vec())
    }
}

pub(super) fn tag(context: &hmac::Context) -> String {
    hex::encode(context.clone().sign().as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_protocol::mesh_sync::backup::ZERO;
    #[test]
    fn rotation_archives_the_old_key_without_overwriting_an_archive() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let id = "synthetic-account";
        let first = Keys::load(root, id, true).unwrap().vault;
        let archive = root.join("private-recovery-archive");
        rotate(root, id, &archive).unwrap();
        let next = Keys::load(root, id, false).unwrap().vault;
        assert_ne!(first, next);
        assert_eq!(Keys::label(id, &decode(&archive, id).unwrap()), first);
        assert!(rotate(root, id, &archive).is_err());
        assert_eq!(Keys::load(root, id, false).unwrap().vault, next);
    }

    #[test]
    fn account_chain_and_commit_end_are_bound_to_every_chunk() {
        let seed = Zeroizing::new([31; 32]);
        let a = Keys::new("account", &seed).unwrap();
        let b = Keys::new("someone-else", &seed).unwrap();
        let data = b"private first line";
        let mut record = Part {
            vault: a.vault.clone(),
            stream: a.name("session"),
            project: a.name("project"),
            index: 0,
            previous: ZERO.into(),
            tag: a.name("tag"),
            complete: true,
        };
        let sealed = a.seal(&record, data).unwrap();
        assert_ne!(sealed, a.seal(&record, data).unwrap());
        assert_eq!(a.open(&record, &mut sealed.clone()).unwrap(), data);
        assert!(b.open(&record, &mut sealed.clone()).is_err());
        let mut changed = sealed.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert!(a.open(&record, &mut changed).is_err());
        record.complete = false;
        assert!(a.open(&record, &mut sealed.clone()).is_err());
        record.complete = true;
        record.index = 1;
        assert!(a.open(&record, &mut sealed.clone()).is_err());
    }
}
