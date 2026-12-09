//! 配置审计记录谁在何时对哪个文件的哪个键做了什么，以及操作结果，不记录配置值。
//!
//! 单键写入的审计失败可降级为告警，迁移或回滚的审计失败会使设置事务失败。

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use kiana_core::file_lock::FileLock;
use serde_json::{Value, json};

use super::storage::set_private_permissions;
use super::versioning::settings_bytes_sha256;

pub const AUDIT_VERSION: u32 = 1;
pub const ACTOR_CLI: &str = "cli";
pub const ACTOR_SESSION: &str = "session";

const LOCK_ATTEMPTS: usize = 50;
const LOCK_RETRY_DELAY: Duration = Duration::from_millis(5);
const HASH_PREFIX: &str = "sha256:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditAction {
    Write,
    Unset,
    Migrate,
    Conflict,
    Blocked,
    Skipped,
    Rejected,
    Noop,
}

impl AuditAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Write => "write",
            Self::Unset => "unset",
            Self::Migrate => "migrate",
            Self::Conflict => "conflict",
            Self::Blocked => "blocked",
            Self::Skipped => "skipped",
            Self::Rejected => "rejected",
            Self::Noop => "noop",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditResult {
    Ok,
    Conflict,
    Blocked,
    Skipped,
    Rejected,
    Noop,
}

impl AuditResult {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Conflict => "conflict",
            Self::Blocked => "blocked",
            Self::Skipped => "skipped",
            Self::Rejected => "rejected",
            Self::Noop => "noop",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigAuditEntry {
    pub version: u32,
    pub ts: String,
    pub actor: &'static str,
    pub action: AuditAction,
    pub scope: Option<String>,
    pub file: Option<String>,
    pub key: Option<String>,
    pub old_hash: Option<String>,
    pub new_hash: Option<String>,
    pub fingerprint: Option<String>,
    pub result: AuditResult,
    pub detail: Option<Value>,
}

impl ConfigAuditEntry {
    pub fn new(
        actor: &'static str,
        action: AuditAction,
        scope: Option<String>,
        result: AuditResult,
    ) -> Self {
        Self {
            version: AUDIT_VERSION,
            ts: crate::logging::timestamp_now(),
            actor,
            action,
            scope,
            file: None,
            key: None,
            old_hash: None,
            new_hash: None,
            fingerprint: None,
            result,
            detail: None,
        }
    }

    pub fn with_file(mut self, file: Option<String>) -> Self {
        self.file = file;
        self
    }

    pub fn with_key(mut self, key: Option<String>) -> Self {
        self.key = key;
        self
    }

    pub fn with_hashes(mut self, old: Option<String>, new: Option<String>) -> Self {
        self.old_hash = old;
        self.new_hash = new;
        self
    }

    pub fn with_fingerprint(mut self, fingerprint: Option<String>) -> Self {
        self.fingerprint = fingerprint;
        self
    }

    pub fn with_detail(mut self, detail: Value) -> Self {
        self.detail = Some(detail);
        self
    }

    pub fn to_json(&self) -> Value {
        let mut value = json!({
            "version": self.version,
            "ts": self.ts,
            "actor": self.actor,
            "action": self.action.as_str(),
            "scope": self.scope,
            "file": self.file,
            "key": self.key,
            "oldHash": self.old_hash,
            "newHash": self.new_hash,
            "fingerprint": self.fingerprint,
            "result": self.result.as_str(),
        });
        if let Some(detail) = &self.detail {
            value["detail"] = detail.clone();
        }
        value
    }

    pub fn to_line(&self) -> String {
        kiana_json::stringify(&self.to_json())
    }
}

pub fn hash_bytes(bytes: &[u8]) -> String {
    format_hash(&settings_bytes_sha256(bytes))
}

pub fn hash_value(value: &Value) -> String {
    hash_bytes(kiana_json::stringify(value).as_bytes())
}

pub fn format_hash(bare: &str) -> String {
    if bare.starts_with(HASH_PREFIX) {
        bare.to_owned()
    } else {
        format!("{HASH_PREFIX}{bare}")
    }
}

pub fn strip_hash_prefix(hash: &str) -> &str {
    hash.strip_prefix(HASH_PREFIX).unwrap_or(hash)
}

pub fn audit_path(agent_dir: &Path) -> PathBuf {
    agent_dir.join("audit").join("config.jsonl")
}

#[derive(Debug, thiserror::Error)]
pub enum AuditError {
    #[error("配置审计不可用（audit unavailable）：{path}：{source}")]
    Io { path: PathBuf, source: io::Error },
    #[error("配置审计不可用（audit unavailable）：等待审计锁超时：{path}")]
    LockTimeout { path: PathBuf },
}

#[derive(Debug)]
pub struct AuditLock {
    _lock: FileLock,
    path: PathBuf,
}

impl AuditLock {
    pub fn acquire(path: &Path) -> Result<Self, AuditError> {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).map_err(|source| audit_io(parent, source))?;
            if !fs::symlink_metadata(parent)
                .map_err(|source| audit_io(parent, source))?
                .is_dir()
            {
                return Err(audit_io(
                    parent,
                    io::Error::new(io::ErrorKind::PermissionDenied, "审计目录必须是普通目录"),
                ));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;

                fs::set_permissions(parent, fs::Permissions::from_mode(0o700))
                    .map_err(|source| audit_io(parent, source))?;
            }
        }

        let mut lock_path = path.as_os_str().to_os_string();
        lock_path.push(".lock");
        let lock_path = PathBuf::from(lock_path);
        for attempt in 1..=LOCK_ATTEMPTS {
            if let Some(lock) = FileLock::try_acquire_exclusive(&lock_path)
                .map_err(|source| audit_io(&lock_path, source))?
            {
                return Ok(Self {
                    _lock: lock,
                    path: path.to_owned(),
                });
            }
            if attempt < LOCK_ATTEMPTS {
                std::thread::sleep(LOCK_RETRY_DELAY);
            }
        }
        Err(AuditError::LockTimeout { path: lock_path })
    }

    pub fn append(&self, entry: &ConfigAuditEntry) -> Result<(), AuditError> {
        append_line(&self.path, entry.to_line()).map_err(|source| audit_io(&self.path, source))
    }
}

pub fn append(agent_dir: &Path, entry: &ConfigAuditEntry) -> Result<(), AuditError> {
    let path = audit_path(agent_dir);
    // 一旦两个路径重合，审计锁文件也可能占用设置写入所需的锁路径。
    if let Some(file) = entry.file.as_deref().map(Path::new)
        && settings_path_matches(&path, file)
    {
        return Err(audit_io(
            &path,
            io::Error::new(io::ErrorKind::InvalidInput, "设置和审计必须使用不同的文件"),
        ));
    }
    AuditLock::acquire(&path)?.append(entry)
}

pub async fn append_async(agent_dir: PathBuf, entry: ConfigAuditEntry) -> Option<String> {
    match tokio::task::spawn_blocking(move || append(&agent_dir, &entry)).await {
        Ok(result) => result.err().map(|error| error.to_string()),
        Err(error) => Some(error.to_string()),
    }
}

fn settings_path_matches(audit: &Path, settings: &Path) -> bool {
    if audit == settings {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        if let (Ok(audit), Ok(settings)) = (fs::metadata(audit), fs::metadata(settings)) {
            return audit.dev() == settings.dev() && audit.ino() == settings.ino();
        }
    }
    let target_path = |path: &Path| {
        fs::canonicalize(path).ok().or_else(|| {
            let parent = fs::canonicalize(path.parent()?).ok()?;
            Some(parent.join(path.file_name()?))
        })
    };
    target_path(audit).is_some_and(|audit| target_path(settings).as_ref() == Some(&audit))
}

fn audit_io(path: &Path, source: io::Error) -> AuditError {
    AuditError::Io {
        path: path.to_owned(),
        source,
    }
}

fn append_line(path: &Path, mut line: String) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "审计文件不能是符号链接",
            ));
        }
        Ok(metadata) if !metadata.is_file() => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "审计路径必须指向普通文件",
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    let mut options = OpenOptions::new();
    options.read(true).append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path)?;
    set_private_permissions(&file)?;
    let length = file.metadata()?.len();
    if length != 0 {
        let mut last = [0];
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
        // 保留截断的旧记录，让新记录从独立的一行开始。
        if last[0] != b'\n' {
            line.insert(0, '\n');
        }
    }
    line.push('\n');
    if let Err(error) = file
        .write_all(line.as_bytes())
        .and_then(|()| file.sync_all())
    {
        let _ = file.set_len(length);
        return Err(error);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditStatus {
    Ok,
    Warn,
}

#[derive(Debug, PartialEq, Eq)]
pub struct AuditInspection {
    pub status: AuditStatus,
    pub detail: String,
}

/// 只读检查日志，不创建文件或获取写锁。
pub fn inspect(agent_dir: &Path) -> AuditInspection {
    let path = audit_path(agent_dir);
    let metadata = fs::symlink_metadata(agent_dir.join("audit")).and_then(|directory| {
        if directory.is_dir() {
            fs::symlink_metadata(&path).map(Some)
        } else {
            Ok(None)
        }
    });
    let inspection = match metadata {
        Ok(Some(metadata)) if metadata.is_file() => inspect_file(&path),
        Ok(_) => Ok((
            AuditStatus::Warn,
            "audit path is not a regular file".to_owned(),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok((AuditStatus::Ok, "no audit records yet".to_owned()))
        }
        Err(error) => Err(error),
    };
    let (status, detail) = inspection.unwrap_or_else(|error| {
        (
            AuditStatus::Warn,
            format!("audit log cannot be read: {error}"),
        )
    });
    AuditInspection { status, detail }
}

fn inspect_file(path: &Path) -> io::Result<(AuditStatus, String)> {
    let mut total = 0;
    let mut bad = 0;
    for line in BufReader::new(File::open(path)?).lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        total += 1;
        if kiana_json::js_parse::parse(&line).is_err() {
            bad += 1;
        }
    }
    if bad > 0 {
        Ok((
            AuditStatus::Warn,
            format!("audit log contains malformed records ({bad} of {total} lines)"),
        ))
    } else if total == 0 {
        Ok((AuditStatus::Ok, "no audit records yet".to_owned()))
    } else {
        Ok((AuditStatus::Ok, format!("{total} audit records")))
    }
}
