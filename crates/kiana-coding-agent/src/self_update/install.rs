//! 组装并检查独立发布包，由自更新入口在校验归档签名和摘要后调用。
//!
//! # 文件替换与恢复
//! 旧版单文件替换先把现有程序移到 `.old`，把写入完成的 `.new` 改名到启动路径。
//! 重进时恢复缺失程序或清理遗留副本。新版启动入口的切换由同级 `activation` 模块协调。

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

pub const BINARY: &str = if cfg!(windows) { "kiana.exe" } else { "kiana" };
const RPC_BINARY: &str = if cfg!(windows) {
    "kiana-rpc.exe"
} else {
    "kiana-rpc"
};
const HOST_BINARY: &str = if cfg!(windows) {
    "kiana-host.exe"
} else {
    "kiana-host"
};
pub(super) const CODEX_BINARY: &str = if cfg!(windows) {
    "kiana-codex.exe"
} else {
    "kiana-codex"
};
const CODEX_METADATA: [&str; 3] = ["CODEX-LICENSE", "CODEX-NOTICE", "CODEX-REVISION"];
pub(super) const BINARIES: [&str; 4] = [BINARY, RPC_BINARY, HOST_BINARY, CODEX_BINARY];
pub(super) const OPTIONAL_CLIENT_MARKER: &str = ".codex-sha256";
pub(super) const STAGING_DIR: &str = ".self-update-staging";

pub fn is_stale_exclusive(modified: SystemTime, now: SystemTime, threshold: Duration) -> bool {
    now.duration_since(modified)
        .is_ok_and(|age| age >= threshold)
}

#[doc(hidden)]
pub fn clean_stale_exclusive(
    lock: &Path,
    now: SystemTime,
    threshold: Duration,
) -> io::Result<bool> {
    let path = lock.with_extension("exclusive");
    match path.symlink_metadata() {
        Ok(metadata)
            if metadata.is_file() && is_stale_exclusive(metadata.modified()?, now, threshold) =>
        {
            fs::remove_file(path)?;
            Ok(true)
        }
        Ok(_) => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn with_suffix(binary: &Path, suffix: &str) -> PathBuf {
    let mut path = binary.as_os_str().to_owned();
    path.push(suffix);
    PathBuf::from(path)
}

pub(super) fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub(super) fn has_entry(path: &Path) -> io::Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub(super) fn recover_binary(binary: &Path) -> io::Result<()> {
    let old = with_suffix(binary, ".old");
    if has_entry(&old)? {
        if has_entry(binary)? {
            fs::remove_file(old)?;
        } else {
            fs::rename(old, binary)?;
        }
    }
    remove_if_exists(&with_suffix(binary, ".new"))
}

fn make_executable(_path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(_path, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

#[doc(hidden)]
pub fn replace_binary_with_hook(
    src: &Path,
    dst: &Path,
    before_copy: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    recover_binary(dst)?;
    let old = with_suffix(dst, ".old");
    let staged = with_suffix(dst, ".new");
    let has_old = has_entry(dst)?;
    let result = (|| {
        before_copy()?;
        let mut input = fs::File::open(src)?;
        let mut output = fs::File::create_new(&staged)?;
        io::copy(&mut input, &mut output)?;
        make_executable(&staged)?;
        output.sync_all()?;
        drop(output);
        replace_binary(&staged, dst, has_old.then_some(old.as_path()))
    })();
    if let Err(error) = result {
        let _ = remove_if_exists(&staged);
        if has_entry(&old)?
            && let Err(restore) = fs::rename(&old, dst)
        {
            return Err(io::Error::other(format!(
                "replacement failed ({error}); restoring {} failed ({restore})",
                old.display()
            )));
        }
        return Err(error);
    }
    if has_old {
        // A running Windows image can hold the backup open until the next invocation.
        let _ = fs::remove_file(old);
    }
    Ok(())
}

pub(super) fn replace_binary(
    staged: &Path,
    destination: &Path,
    backup: Option<&Path>,
) -> io::Result<()> {
    if let Some(backup) = backup {
        fs::rename(destination, backup)?;
    }
    fs::rename(staged, destination)
}

pub fn extract_archive(archive: &Path, destination: &Path) -> io::Result<()> {
    let listing = tar("-tf", archive, None)?;
    let listing = std::str::from_utf8(&listing)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    for path in listing.lines() {
        if path.starts_with('/')
            || path.contains(['\\', ':'])
            || path.chars().any(char::is_control)
            || path.split('/').any(|part| part == "..")
        {
            return Err(io::Error::other(format!("unsafe archive path: {path:?}")));
        }
    }
    // Restrict entries to directories and regular files so extraction cannot follow links
    // or create special files. The verbose listing has one type-prefixed line per entry.
    let detailed = tar("-tvf", archive, None)?;
    let detailed = std::str::from_utf8(&detailed)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if detailed.lines().count() != listing.lines().count()
        || detailed.lines().any(|line| !line.starts_with(['-', 'd']))
    {
        return Err(io::Error::other("archive contains a link or special file"));
    }
    fs::create_dir(destination)?;
    tar("-xf", archive, Some(destination))?;
    Ok(())
}

#[expect(
    clippy::disallowed_methods,
    reason = "解包已签名归档需保留 tar 子进程参数、退出码与输出/错误语义"
)]
fn tar(mode: &str, archive: &Path, destination: Option<&Path>) -> io::Result<Vec<u8>> {
    let mut command = Command::new("tar");
    command.env_remove("TAR_OPTIONS").arg(mode).arg(archive);
    if let Some(destination) = destination {
        command
            .arg("-C")
            .arg(destination)
            .args(["--no-same-owner", "--no-same-permissions"]);
    }
    let output = command.output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "tar {mode}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output.stdout)
}

pub(super) fn stage_release(
    extracted: &Path,
    archive_name: &str,
    staged_release: &Path,
) -> io::Result<()> {
    let package = archive_name
        .strip_suffix(".tar.gz")
        .or_else(|| archive_name.strip_suffix(".zip"))
        .unwrap_or(archive_name);
    let source = if extracted.join(BINARY).is_file() {
        extracted.to_path_buf()
    } else {
        extracted.join(package)
    };
    let bin = staged_release.join("bin");
    fs::create_dir_all(&bin)?;
    // Only an explicitly marked package supports dispatch by executable name.
    // Missing RPC/Host binaries in a legacy package remain a hard error.
    let marker = source.join("KIANA-MULTICALL");
    let multicall = has_entry(&marker)?;
    let with_codex = has_entry(&source.join(CODEX_BINARY))?;
    if multicall && (fs::read(marker)? != b"kiana-rpc\nkiana-host\n" || with_codex) {
        return Err(io::Error::other("invalid multicall release"));
    }
    for name in CODEX_METADATA {
        let file = source.join(name);
        if has_entry(&file)? != with_codex || (with_codex && !file.symlink_metadata()?.is_file()) {
            return Err(io::Error::other(format!(
                "release archive must include {CODEX_BINARY} and {name} together"
            )));
        }
        if with_codex {
            fs::copy(file, bin.join(name))?;
        }
    }
    for binary in BINARIES {
        if binary == CODEX_BINARY && !with_codex {
            continue;
        }
        let source = source.join(binary);
        if multicall && matches!(binary, RPC_BINARY | HOST_BINARY) {
            if has_entry(&source)? {
                return Err(io::Error::other(format!(
                    "duplicate multicall alias {binary}"
                )));
            }
            fs::hard_link(bin.join(BINARY), bin.join(binary))?;
            continue;
        }
        if !source.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
            return Err(io::Error::other(format!("release archive lacks {binary}")));
        }
        let destination = bin.join(binary);
        fs::copy(source, &destination)?;
        make_executable(&destination)?;
    }
    for metadata in ["CHANGELOG.md", "LICENSE", "NOTICE"] {
        if source.join(metadata).is_file() {
            // get_package_dir uses the executable's directory for standalone binaries.
            fs::copy(source.join(metadata), bin.join(metadata))?;
        }
    }
    Ok(())
}

/// The client never writes to the main extraction directory. Copy only its
/// four allowed files, even if the signed archive contains other metadata.
#[expect(
    clippy::disallowed_methods,
    reason = "在 staging 临时目录写下载 archive 与 .optional-client-sha256 marker，随后解压/校验，保留路径与错误文本语义"
)]
pub(super) fn stage_optional_client(
    staging: &Path,
    name: &str,
    bytes: &[u8],
    staged_release: &Path,
) -> io::Result<()> {
    let archive = staging.join(name);
    let extracted = staging.join("compatibility");
    fs::write(&archive, bytes)?;
    extract_archive(&archive, &extracted)?;
    let package = name
        .strip_suffix(".tar.gz")
        .or_else(|| name.strip_suffix(".zip"))
        .ok_or_else(|| io::Error::other("invalid compatibility archive"))?;
    let source = if extracted.join(CODEX_BINARY).is_file() {
        extracted
    } else {
        extracted.join(package)
    };
    let bin = staged_release.join("bin");
    for file in CODEX_METADATA.into_iter().chain([CODEX_BINARY]) {
        let path = source.join(file);
        let target = bin.join(file);
        let metadata = path.symlink_metadata()?;
        if !metadata.is_file() || metadata.len() == 0 || has_entry(&target)? {
            return Err(io::Error::other(format!(
                "invalid compatibility file {file}"
            )));
        }
        fs::copy(path, target)?;
    }
    make_executable(&bin.join(CODEX_BINARY))?;
    fs::write(
        staged_release.join(OPTIONAL_CLIENT_MARKER),
        crate::sha256_hex(bytes),
    )
}

/// Verify the executables and bundled client files before reusing an earlier release.
pub(super) fn validate_release(
    release: &Path,
    staged_release: &Path,
    digest: &str,
) -> io::Result<()> {
    let installed_digest = fs::read_to_string(release.join(".archive-sha256"))?;
    let bin = release.join("bin");
    if installed_digest.trim() != digest || !bin.symlink_metadata()?.is_dir() {
        return Err(io::Error::other(format!(
            "{} contains a different or incomplete build",
            release.display()
        )));
    }
    let staged_bin = staged_release.join("bin");
    let marker = release.join(OPTIONAL_CLIENT_MARKER);
    let staged_marker = staged_release.join(OPTIONAL_CLIENT_MARKER);
    if (has_entry(&marker)? || has_entry(&staged_marker)?)
        && (!marker.symlink_metadata()?.is_file()
            || fs::read_to_string(marker)?.trim() != fs::read_to_string(staged_marker)?.trim())
    {
        return Err(io::Error::other("compatibility client digest mismatch"));
    }
    for name in BINARIES.into_iter().chain(CODEX_METADATA) {
        let installed = bin.join(name);
        let staged = staged_bin.join(name);
        if (name == CODEX_BINARY || CODEX_METADATA.contains(&name))
            && !has_entry(&staged)?
            && !has_entry(&installed)?
        {
            continue;
        }
        let metadata = installed.symlink_metadata();
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;
        let valid_file = metadata.is_ok_and(|meta| {
            #[cfg(unix)]
            if BINARIES.contains(&name) && meta.permissions().mode() & 0o111 == 0 {
                return false;
            }
            meta.is_file()
        });
        if !valid_file || !staged.is_file() || !same_contents(&installed, &staged)? {
            return Err(io::Error::other(format!(
                "{} contains a different or incomplete build",
                installed.display()
            )));
        }
    }
    Ok(())
}

pub(super) fn same_contents(installed: &Path, staged: &Path) -> io::Result<bool> {
    let mut installed = fs::File::open(installed)?;
    let mut staged = fs::File::open(staged)?;
    if installed.metadata()?.len() != staged.metadata()?.len() {
        return Ok(false);
    }
    let mut expected = [0; 8192];
    let mut actual = [0; 8192];
    loop {
        let read = staged.read(&mut expected)?;
        if read == 0 {
            return Ok(installed.read(&mut actual)? == 0);
        }
        installed.read_exact(&mut actual[..read])?;
        if actual[..read] != expected[..read] {
            return Ok(false);
        }
    }
}

#[doc(hidden)]
pub fn prune_releases_with_hook(
    root: &Path,
    keep: usize,
    remove_dir: impl Fn(&Path) -> io::Result<()>,
) -> Vec<String> {
    let mut warnings = Vec::new();
    let releases = root.join("releases");
    let current = crate::install_context::active_release(root);
    let entries = match fs::read_dir(&releases) {
        Ok(entries) => entries,
        Err(error) => return vec![format!("{}: {error}", releases.display())],
    };
    let mut old = Vec::new();
    for entry in entries {
        let candidate = entry.and_then(|entry| {
            let path = entry.path();
            if !entry.file_type()?.is_dir()
                || current
                    .as_ref()
                    .is_some_and(|current| path.canonicalize().is_ok_and(|path| &path == current))
            {
                return Ok(None);
            }
            if path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| super::action::normalize_version(name).ok())
                .is_none()
            {
                return Ok(None);
            }
            Ok(Some((entry.metadata()?.modified()?, path)))
        });
        match candidate {
            Ok(Some(candidate)) => old.push(candidate),
            Ok(None) => {}
            Err(error) => warnings.push(error.to_string()),
        }
    }
    old.sort_unstable_by(|left, right| right.cmp(left));
    let old_to_keep = keep.saturating_sub(usize::from(current.is_some()));
    for (_, path) in old.into_iter().skip(old_to_keep) {
        if let Err(error) = remove_dir(&path) {
            warnings.push(format!("could not prune {}: {error}", path.display()));
        }
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_and_validates_every_file_in_the_bundled_release() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("extracted");
        let staged = temp.path().join("staged");
        let release = temp.path().join("release");
        fs::create_dir(&source).unwrap();
        let files = || BINARIES.into_iter().chain(CODEX_METADATA);
        for name in files() {
            fs::write(source.join(name), name).unwrap();
        }
        for name in files() {
            fs::remove_file(source.join(name)).unwrap();
            assert!(
                stage_release(&source, "test.zip", &temp.path().join("incomplete")).is_err(),
                "{name}"
            );
            fs::write(source.join(name), name).unwrap();
        }
        stage_release(&source, "test.zip", &staged).unwrap();
        stage_release(&source, "test.zip", &release).unwrap();
        fs::write(release.join(".archive-sha256"), "digest").unwrap();
        validate_release(&release, &staged, "digest").unwrap();
        for name in files() {
            let installed = release.join("bin").join(name);
            assert_eq!(fs::read_to_string(&installed).unwrap(), name);
            let mut corrupt = name.as_bytes().to_vec();
            corrupt[0] ^= 1;
            fs::write(&installed, corrupt).unwrap();
            let error = validate_release(&release, &staged, "digest").unwrap_err();
            assert!(error.to_string().contains(name), "{error}");
            fs::copy(staged.join("bin").join(name), installed).unwrap();
        }
    }

    #[test]
    fn legacy_release_requires_only_the_original_three_binaries() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("extracted/test");
        fs::create_dir_all(&source).unwrap();
        for name in [BINARY, RPC_BINARY, HOST_BINARY] {
            fs::write(source.join(name), name).unwrap();
        }
        let staged = temp.path().join("staged");
        let release = temp.path().join("release");
        stage_release(source.parent().unwrap(), "test.zip", &staged).unwrap();
        stage_release(source.parent().unwrap(), "test.zip", &release).unwrap();
        fs::write(release.join(".archive-sha256"), "digest").unwrap();
        validate_release(&release, &staged, "digest").unwrap();
        let extra = release.join("bin").join(CODEX_BINARY);
        fs::write(&extra, "unexpected").unwrap();
        make_executable(&extra).unwrap();
        assert!(validate_release(&release, &staged, "digest").is_err());
    }
}

#[cfg(test)]
mod multicall_tests;
