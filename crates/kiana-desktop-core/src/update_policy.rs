//! Validates sources and signatures before staging or installing a desktop update.

use std::{
    cmp::Ordering,
    collections::BTreeMap,
    io::{self, Read},
    path::{Path, PathBuf},
};

use ed25519_dalek::{PUBLIC_KEY_LENGTH, SIGNATURE_LENGTH, Signature, VerifyingKey};
use kiana_json::js_object::stringify;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod install;

pub use install::open_regular as open_regular_update_file;

/// Signed metadata binding a release version and platform to its update artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub version: String,
    pub source: String,
    pub sha256: String,
    pub signature: String,
    #[serde(default)]
    pub kill_switch: bool,
    #[serde(default)]
    pub target_triple: String,
    #[serde(default)]
    pub component: String,
    #[serde(default)]
    pub key_id: String,
}

/// 调用者提供固定的信任根，并对清单签名输入作密码学验证。
pub trait SignatureVerifier: Send {
    /// Checks the encoded signature against the serialized manifest bytes.
    fn verify(&self, signed_manifest: &[u8], signature: &str) -> bool;
}

/// Ed25519 验签器，按签名载荷中的密钥 ID 选择本地预先配置的信任根。
#[derive(Debug)]
pub struct Ed25519SignatureVerifier {
    keys: BTreeMap<String, VerifyingKey>,
}

impl Ed25519SignatureVerifier {
    /// 公钥为 32 字节 Ed25519 原始公钥，签名格式为 64 字节签名的十六进制编码。
    pub fn new<I: Into<String>, K: AsRef<[u8]>>(
        keys: impl IntoIterator<Item = (I, K)>,
    ) -> Result<Self, UpdateError> {
        let mut trusted = BTreeMap::new();
        for (id, key) in keys {
            let id = id.into();
            let bytes: &[u8; PUBLIC_KEY_LENGTH] = key
                .as_ref()
                .try_into()
                .map_err(|_| UpdateError::PublicKey)?;
            let key = VerifyingKey::from_bytes(bytes).map_err(|_| UpdateError::PublicKey)?;
            if !valid_identifier(&id) || key.is_weak() || trusted.insert(id, key).is_some() {
                return Err(UpdateError::PublicKey);
            }
        }
        if trusted.is_empty() {
            return Err(UpdateError::PublicKey);
        }
        Ok(Self { keys: trusted })
    }
}

impl SignatureVerifier for Ed25519SignatureVerifier {
    fn verify(&self, signed_manifest: &[u8], signature: &str) -> bool {
        #[derive(Deserialize)]
        struct SignedKeyId<'a> {
            key_id: &'a str,
        }

        let Ok(signed) = serde_json::from_slice::<SignedKeyId<'_>>(signed_manifest) else {
            return false;
        };
        let Some(key) = self.keys.get(signed.key_id) else {
            return false;
        };
        let mut signature_bytes = [0; SIGNATURE_LENGTH];
        hex::decode_to_slice(signature, &mut signature_bytes).is_ok()
            && key
                .verify_strict(signed_manifest, &Signature::from_bytes(&signature_bytes))
                .is_ok()
    }
}

/// Trusted sources, target binding, and the kill switch for verifying desktop update candidates.
#[derive(Debug, Clone, Default)]
pub struct UpdatePolicy {
    pub https_hosts: Vec<String>,
    pub local_root: Option<PathBuf>,
    pub kill_switch: bool,
    /// 本地安装所期待的目标三元组。
    pub target_triple: String,
    /// 本地安装所期待的组件名。
    pub component: String,
}

/// An update failed source validation, integrity checks, staging, or installation.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("Updates are disabled")]
    Disabled,
    #[error("Invalid semantic version")]
    InvalidVersion,
    #[error("Update version must be newer than the installed version")]
    Downgrade,
    #[error("Update source is outside the configured trust boundary")]
    Source,
    #[error("Update does not match the required target, component, or signing key identifier")]
    Binding,
    #[error("Invalid, weak, missing, or duplicate Ed25519 public key configuration")]
    PublicKey,
    #[error("Artifact SHA-256 did not match the manifest")]
    Digest,
    #[error("Update signature could not be verified")]
    Signature,
    #[error("Update failed its health check and the previous binary was restored")]
    HealthCheck,
    #[error("An interrupted update has a pending backup")]
    PendingBackup,
    #[error("Update rollback failed")]
    Rollback(#[source] io::Error),
    #[error("Update I/O failed")]
    Io(#[from] io::Error),
}

/// Progress of a verified update through staging and installation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateStageStatus {
    /// The signed candidate is newer and can be installed.
    ReadyToInstall,
    /// A verified candidate has the same semantic version precedence as the installed release.
    AlreadyUpToDate,
}

/// Verified update metadata and the staged artifact ready for installation.
pub struct StagedUpdate {
    manifest: UpdateManifest,
    artifact: Option<Vec<u8>>,
}

impl UpdateManifest {
    /// 固定字段与序列化方式，签名还覆盖安装目标、组件和验签密钥 ID。
    pub fn signing_bytes(&self) -> Vec<u8> {
        stringify(&serde_json::json!({
            "version": self.version,
            "source": self.source,
            "sha256": self.sha256,
            "kill_switch": self.kill_switch,
            "target_triple": self.target_triple,
            "component": self.component,
            "key_id": self.key_id,
        }))
        .into_bytes()
    }
}

impl UpdatePolicy {
    /// 校验调用者从所声明来源取得的字节，只暂存版本更高的已验签更新。
    pub fn stage(
        &self,
        current_version: &str,
        manifest: UpdateManifest,
        artifact: Vec<u8>,
        verifier: &dyn SignatureVerifier,
    ) -> Result<StagedUpdate, UpdateError> {
        let status = self.verify(
            current_version,
            &manifest,
            || Ok(Sha256::digest(&artifact).into()),
            verifier,
        )?;
        Ok(StagedUpdate {
            manifest,
            artifact: (status == UpdateStageStatus::ReadyToInstall).then_some(artifact),
        })
    }

    /// Verifies the signed manifest and digest without retaining an artifact for installation.
    pub fn verify(
        &self,
        current_version: &str,
        manifest: &UpdateManifest,
        artifact_digest: impl FnOnce() -> Result<[u8; 32], UpdateError>,
        verifier: &dyn SignatureVerifier,
    ) -> Result<UpdateStageStatus, UpdateError> {
        if self.kill_switch || manifest.kill_switch {
            return Err(UpdateError::Disabled);
        }
        let status = Version::update_status(&manifest.version, current_version)?;
        if manifest.target_triple != self.target_triple
            || manifest.component != self.component
            || !valid_identifier(&manifest.target_triple)
            || !valid_identifier(&manifest.component)
            || !valid_identifier(&manifest.key_id)
        {
            return Err(UpdateError::Binding);
        }
        self.validate_source(&manifest.source)?;
        let mut digest = [0; 32];
        hex::decode_to_slice(&manifest.sha256, &mut digest).map_err(|_| UpdateError::Digest)?;
        if artifact_digest()? != digest {
            return Err(UpdateError::Digest);
        }
        if manifest.signature.is_empty()
            || !verifier.verify(&manifest.signing_bytes(), &manifest.signature)
        {
            return Err(UpdateError::Signature);
        }
        Ok(status)
    }

    /// Accepts only the configured HTTPS origins or allowed local update sources.
    pub fn validate_source(&self, source: &str) -> Result<(), UpdateError> {
        if let Some(rest) = source.strip_prefix("https://") {
            let (host, path) = rest.split_once('/').ok_or(UpdateError::Source)?;
            if !host.is_empty()
                && !path.is_empty()
                && path
                    .bytes()
                    .all(|b| b.is_ascii_graphic() && !matches!(b, b'\\' | b'%' | b'#'))
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
                && self
                    .https_hosts
                    .iter()
                    .any(|allowed| host.eq_ignore_ascii_case(allowed))
            {
                return Ok(());
            }
        } else if let Some(rest) = source.strip_prefix("file://")
            && let Some(root) = &self.local_root
            && let Ok(path) = local_source_path(rest)?.canonicalize()
            && let Ok(root) = root.canonicalize()
            && path.starts_with(root)
            && path.is_file()
        {
            return Ok(());
        }
        Err(UpdateError::Source)
    }
}

/// Computes SHA-256 with a fixed-size buffer.
pub fn artifact_sha256(mut artifact: impl Read) -> io::Result<[u8; 32]> {
    let mut hash = Sha256::new();
    let mut buffer = [0; 16 * 1024];
    loop {
        match artifact.read(&mut buffer) {
            Ok(0) => return Ok(hash.finalize().into()),
            Ok(read) => hash.update(&buffer[..read]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
}

fn valid_identifier(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn local_source_path(raw: &str) -> Result<PathBuf, UpdateError> {
    if !raw.starts_with('/') || raw.starts_with("//") {
        return Err(UpdateError::Source);
    }
    let mut path = Vec::with_capacity(raw.len());
    let mut bytes = raw.as_bytes().iter().copied();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let high = bytes.next().ok_or(UpdateError::Source)?;
            let low = bytes.next().ok_or(UpdateError::Source)?;
            let mut decoded = [0];
            hex::decode_to_slice([high, low], &mut decoded).map_err(|_| UpdateError::Source)?;
            if decoded[0] == b'/' {
                return Err(UpdateError::Source);
            }
            path.push(decoded[0]);
        } else {
            path.push(b);
        }
    }
    let path = std::str::from_utf8(&path).map_err(|_| UpdateError::Source)?;
    if path
        .chars()
        .any(|ch| ch.is_control() || matches!(ch, '?' | '#' | '\\' | '%'))
    {
        return Err(UpdateError::Source);
    }
    #[cfg(windows)]
    let path = {
        let path = &path[1..];
        let (drive, tail) = path.split_once(':').ok_or(UpdateError::Source)?;
        if drive.len() != 1
            || !drive.as_bytes()[0].is_ascii_alphabetic()
            || !tail.starts_with('/')
            || tail.contains(':')
        {
            return Err(UpdateError::Source);
        }
        path
    };
    let path = Path::new(path);
    if !path.is_absolute() {
        return Err(UpdateError::Source);
    }
    Ok(path.into())
}

impl StagedUpdate {
    /// Borrows the verified manifest for this update.
    pub fn manifest(&self) -> &UpdateManifest {
        &self.manifest
    }

    /// Returns the current stage or install outcome.
    pub fn status(&self) -> UpdateStageStatus {
        if self.artifact.is_some() {
            UpdateStageStatus::ReadyToInstall
        } else {
            UpdateStageStatus::AlreadyUpToDate
        }
    }

    /// 原子安装较新版本，健康检查失败时恢复旧文件。同版本无需安装。
    /// Windows 调用者应先退出仍在运行的目标程序。
    pub fn install(
        self,
        target: &Path,
        health_check: impl FnOnce(&Path) -> bool,
    ) -> Result<(), UpdateError> {
        let Some(artifact) = self.artifact else {
            return Ok(());
        };
        install::install(
            self.manifest,
            artifact,
            &std::path::absolute(target)?,
            health_check,
        )
    }

    /// 上次安装被中断时，在启动更新后的程序前恢复保留的备份。
    pub fn recover_interrupted(target: &Path) -> Result<bool, UpdateError> {
        install::recover(&std::path::absolute(target)?)
    }
}

struct Version<'a> {
    core: [&'a str; 3],
    pre: Option<&'a str>,
}

impl<'a> Version<'a> {
    fn update_status(candidate: &str, current: &str) -> Result<UpdateStageStatus, UpdateError> {
        match Version::parse(candidate)?.compare(&Version::parse(current)?) {
            Ordering::Less => Err(UpdateError::Downgrade),
            Ordering::Equal => Ok(UpdateStageStatus::AlreadyUpToDate),
            Ordering::Greater => Ok(UpdateStageStatus::ReadyToInstall),
        }
    }

    fn parse(raw: &'a str) -> Result<Self, UpdateError> {
        let (main, build) = raw
            .split_once('+')
            .map_or((raw, None), |(version, build)| (version, Some(build)));
        let (core, pre) = main
            .split_once('-')
            .map_or((main, None), |(core, pre)| (core, Some(pre)));
        let mut parts = core.split('.');
        let core = std::array::from_fn(|_| parts.next().unwrap_or(""));
        if parts.next().is_some()
            || core
                .iter()
                .any(|part| !numeric(part) || !no_leading_zero(part))
            || build.is_some_and(|ids| !valid_ids(ids, false))
            || pre.is_some_and(|ids| !valid_ids(ids, true))
        {
            return Err(UpdateError::InvalidVersion);
        }
        Ok(Self { core, pre })
    }

    fn compare(&self, other: &Self) -> Ordering {
        for (a, b) in self.core.into_iter().zip(other.core) {
            let order = compare_numbers(a, b);
            if order != Ordering::Equal {
                return order;
            }
        }
        match (self.pre, other.pre) {
            (Some(a), Some(b)) => a
                .split('.')
                .map(Identifier)
                .cmp(b.split('.').map(Identifier)),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            _ => Ordering::Equal,
        }
    }
}

fn numeric(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())
}

fn no_leading_zero(part: &str) -> bool {
    part.len() <= 1 || !part.starts_with('0')
}

fn valid_ids(ids: &str, numeric_strict: bool) -> bool {
    ids.split('.').all(|part| {
        !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && (!numeric_strict || !numeric(part) || no_leading_zero(part))
    })
}

fn compare_numbers(a: &str, b: &str) -> Ordering {
    a.len().cmp(&b.len()).then(a.cmp(b))
}

#[derive(PartialEq, Eq)]
struct Identifier<'a>(&'a str);

impl Ord for Identifier<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        match (numeric(self.0), numeric(other.0)) {
            (true, true) => compare_numbers(self.0, other.0),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => self.0.cmp(other.0),
        }
    }
}

impl PartialOrd for Identifier<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
