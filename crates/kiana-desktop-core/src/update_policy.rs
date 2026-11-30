use std::{
    cmp::Ordering,
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
};

use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_json::js_object::stringify;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub version: String,
    pub source: String,
    pub sha256: String,
    pub signature: String,
    #[serde(default)]
    pub kill_switch: bool,
}

/// 调用者提供固定的信任根，并对清单签名输入作密码学验证。
pub trait SignatureVerifier: Send {
    fn verify(&self, signed_manifest: &[u8], signature: &str) -> bool;
}

#[derive(Debug, Clone, Default)]
pub struct UpdatePolicy {
    pub https_hosts: Vec<String>,
    pub local_root: Option<PathBuf>,
    pub kill_switch: bool,
}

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
    #[error("Artifact SHA-256 did not match the manifest")]
    Digest,
    #[error("Update signature could not be verified")]
    Signature,
    #[error("Update failed its health check and the previous binary was restored")]
    HealthCheck,
    #[error("An interrupted update has a pending backup")]
    PendingBackup,
    #[error("Update rollback failed; backup retained")]
    Rollback(#[source] io::Error),
    #[error("Update I/O failed")]
    Io(#[from] io::Error),
}

pub struct StagedUpdate {
    manifest: UpdateManifest,
    artifact: Vec<u8>,
}

impl UpdateManifest {
    /// 固定字段与序列化方式，签名覆盖版本、来源、摘要及停用开关。
    pub fn signing_bytes(&self) -> Vec<u8> {
        stringify(&serde_json::json!({
            "version": self.version,
            "source": self.source,
            "sha256": self.sha256,
            "kill_switch": self.kill_switch,
        }))
        .into_bytes()
    }
}

impl UpdatePolicy {
    /// 对调用者从所声明来源取得的字节进行校验，保存已验签字节供安装。
    pub fn stage(
        &self,
        current_version: &str,
        manifest: UpdateManifest,
        artifact: Vec<u8>,
        verifier: &dyn SignatureVerifier,
    ) -> Result<StagedUpdate, UpdateError> {
        if self.kill_switch || manifest.kill_switch {
            return Err(UpdateError::Disabled);
        }
        if Version::parse(&manifest.version)?.compare(&Version::parse(current_version)?)
            != Ordering::Greater
        {
            return Err(UpdateError::Downgrade);
        }
        self.validate_source(&manifest.source)?;
        let mut digest = [0; 32];
        hex::decode_to_slice(&manifest.sha256, &mut digest).map_err(|_| UpdateError::Digest)?;
        if Sha256::digest(&artifact)[..] != digest {
            return Err(UpdateError::Digest);
        }
        if manifest.signature.is_empty()
            || !verifier.verify(&manifest.signing_bytes(), &manifest.signature)
        {
            return Err(UpdateError::Signature);
        }
        Ok(StagedUpdate { manifest, artifact })
    }

    pub fn validate_source(&self, source: &str) -> Result<(), UpdateError> {
        if !source
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'\\' | b'%' | b'#'))
        {
            return Err(UpdateError::Source);
        }
        if let Some(rest) = source.strip_prefix("https://") {
            let (host, path) = rest.split_once('/').ok_or(UpdateError::Source)?;
            if !host.is_empty()
                && !path.is_empty()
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
            && rest.starts_with('/')
            && !rest.starts_with("//")
            && !rest.contains('?')
        {
            #[cfg(windows)]
            let rest = &rest[1..];
            let path = Path::new(rest);
            if path.is_absolute()
                && let Ok(path) = path.canonicalize()
                && let Ok(root) = root.canonicalize()
                && path.starts_with(root)
                && path.is_file()
            {
                return Ok(());
            }
        }
        Err(UpdateError::Source)
    }
}

impl StagedUpdate {
    pub fn manifest(&self) -> &UpdateManifest {
        &self.manifest
    }

    /// 备份与替换均在目标目录原子发布，健康检查失败时恢复旧文件。
    pub fn install(
        self,
        target: &Path,
        health_check: impl FnOnce(&Path) -> bool,
    ) -> Result<(), UpdateError> {
        let (_lock, backup) = lock_target(target)?;
        if backup.symlink_metadata().is_ok() {
            return Err(UpdateError::PendingBackup);
        }
        if !target.symlink_metadata()?.is_file() {
            return Err(io::Error::other("Update target must be a regular file").into());
        }
        let original = fs::read(target)?;
        write_atomic(&backup, &original, AtomicWriteMode::Private)?;
        let mut transaction = Transaction {
            target,
            backup: &backup,
            original: &original,
            active: true,
        };
        let result = write_atomic(target, &self.artifact, AtomicWriteMode::PreserveOrPrivate);
        match result {
            Ok(()) if health_check(target) => transaction.finish()?,
            Ok(()) => {
                transaction.rollback()?;
                return Err(UpdateError::HealthCheck);
            }
            Err(error) => {
                transaction.rollback()?;
                return Err(error.into());
            }
        }
        Ok(())
    }

    /// 上次安装被中断时，在启动更新后的程序前恢复保留的备份。
    pub fn recover_interrupted(target: &Path) -> Result<bool, UpdateError> {
        let (_lock, backup) = lock_target(target)?;
        match backup.symlink_metadata() {
            Ok(metadata) if metadata.is_file() => {
                let original = fs::read(&backup)?;
                Transaction {
                    target,
                    backup: &backup,
                    original: &original,
                    active: true,
                }
                .rollback()?;
                Ok(true)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            _ => Err(io::Error::other("Invalid update backup").into()),
        }
    }
}

fn lock_target(target: &Path) -> io::Result<(File, PathBuf)> {
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::other("Missing update target filename"))?;
    let mut lock_name = name.to_os_string();
    lock_name.push(".update-lock");
    let mut backup_name = name.to_os_string();
    backup_name.push(".update-backup");
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let lock = options.open(target.with_file_name(lock_name))?;
    if !lock.metadata()?.is_file() {
        return Err(io::Error::other("Invalid update lock file"));
    }
    lock.try_lock().map_err(io::Error::from)?;
    Ok((lock, target.with_file_name(backup_name)))
}

struct Transaction<'a> {
    target: &'a Path,
    backup: &'a Path,
    original: &'a [u8],
    active: bool,
}

impl Transaction<'_> {
    fn finish(&mut self) -> io::Result<()> {
        fs::remove_file(self.backup)?;
        self.active = false;
        Ok(())
    }

    fn rollback(&mut self) -> Result<(), UpdateError> {
        self.active = false;
        write_atomic(
            self.target,
            self.original,
            AtomicWriteMode::PreserveOrPrivate,
        )
        .and_then(|()| fs::remove_file(self.backup))
        .map_err(UpdateError::Rollback)
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        if self.active {
            let _ = self.rollback();
        }
    }
}

struct Version<'a> {
    core: [&'a str; 3],
    pre: Option<&'a str>,
}

impl<'a> Version<'a> {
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
