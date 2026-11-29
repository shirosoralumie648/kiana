//! 手动审查 v1 记录的路径、原子写入和严格回读。

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use kiana_config::settings::integrations::ReviewEffort;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use super::output::{ReviewFinding, findings_json, valid_findings};
use super::prompt::{ReviewScope, effort_name};

pub const MANUAL_REVIEW_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualReview {
    pub version: u32,
    pub session_id: String,
    pub review_id: String,
    pub scope: String,
    pub effort: ReviewEffort,
    pub written_at_ms: u64,
    pub findings: Vec<ReviewFinding>,
}

fn validate(record: &ManualReview) -> Result<(), String> {
    if record.version != MANUAL_REVIEW_VERSION
        || record.session_id.trim().is_empty()
        || !valid_review_id(&record.review_id)
        || record.scope.parse::<ReviewScope>().is_err()
        || !valid_findings(&record.findings)
    {
        return Err("review.json is invalid: invalid v1 record".to_owned());
    }
    Ok(())
}

fn valid_review_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn session_key(identity: &str) -> String {
    let prefix: String = identity
        .chars()
        .take(64)
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect();
    let hash = Sha256::digest(identity.as_bytes());
    format!("{prefix}-{}", hex::encode(&hash[..8]))
}

pub fn persist_manual_review(cwd: &Path, record: &ManualReview) -> Result<PathBuf, String> {
    validate(record)?;
    let root = cwd
        .canonicalize()
        .map_err(|error| format!("review.json is invalid: {error}"))?;
    let session_key = session_key(&record.session_id);
    let mut directory = root;
    for component in [
        ".kiana",
        "reviews",
        &session_key,
        "manual",
        &record.review_id,
    ] {
        directory.push(component);
        match fs::create_dir(&directory) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(format!("review.json is invalid: {error}")),
        }
        ensure_type(&directory, true)
            .map_err(|error| format!("review.json is invalid: {error}"))?;
    }

    // 锁随进程关闭释放。重试可覆盖崩溃后留下的固定临时文件。
    let _lock =
        lock_directory(&directory).map_err(|error| format!("review.json is invalid: {error}"))?;
    let path = directory.join("review.json");
    let temporary = path.with_extension("json.tmp");
    for file in [&path, &temporary] {
        check_optional_file(file).map_err(|error| format!("review.json is invalid: {error}"))?;
    }
    let value = json!({
        "version": record.version,
        "sessionId": record.session_id,
        "reviewId": record.review_id,
        "scope": record.scope,
        "effort": effort_name(record.effort),
        "writtenAtMs": record.written_at_ms,
        "findings": findings_json(&record.findings),
    });
    let value = kiana_json::sort_js_keys(&kiana_json::normalize_numbers(value));
    let text = kiana_json::stringify(&value);
    // 先确认数字在 JS 规范化后仍能严格回读，再提交到磁盘。
    let expected: ManualReview = serde_json::from_value(value)
        .map_err(|error| format!("review.json is invalid: {error}"))?;
    let write_result = (|| -> io::Result<()> {
        // 删除旧目录项后仅创建新文件，避免对预先放置的硬链接执行截断。
        match fs::remove_file(&temporary) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        check_optional_file(&path)?;
        fs::rename(&temporary, &path)
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temporary);
        return Err(format!("review.json could not be written: {error}"));
    }
    if load_manual_review(&path)? != expected {
        return Err("review.json is invalid: written record failed readback".to_owned());
    }
    Ok(path)
}

pub fn load_manual_review(path: &Path) -> Result<ManualReview, String> {
    for directory in path
        .ancestors()
        .skip(1)
        .filter(|path| !path.as_os_str().is_empty())
    {
        match ensure_type(directory, true) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("review.json is invalid: {error}")),
        }
    }
    let missing = || format!("review.json is missing at {}", path.display());
    ensure_type(path, false).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            missing()
        } else {
            format!("review.json is invalid: {error}")
        }
    })?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            missing()
        } else {
            format!("review.json is invalid: {error}")
        }
    })?;
    let record: ManualReview = serde_json::from_reader(io::BufReader::new(file))
        .map_err(|error| format!("review.json is invalid: {error}"))?;
    validate(&record)?;
    Ok(record)
}

fn ensure_type(path: &Path, directory: bool) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Err(io::Error::other(format!("{} is a symlink", path.display())));
    }
    if (directory && !metadata.is_dir()) || (!directory && !metadata.is_file()) {
        return Err(io::Error::other(format!(
            "{} has an unexpected file type",
            path.display()
        )));
    }
    Ok(())
}

fn check_optional_file(path: &Path) -> io::Result<()> {
    match ensure_type(path, false) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn lock_directory(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    let file = File::open(path)?;
    #[cfg(not(unix))]
    let file = {
        let lock_path = path.join(".review.lock");
        check_optional_file(&lock_path)?;
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?
    };
    file.try_lock().map_err(io::Error::from)?;
    Ok(file)
}
