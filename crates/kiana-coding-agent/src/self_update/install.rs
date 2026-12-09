use std::fs;
use std::io;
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

fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub(super) fn recover_binary(binary: &Path) -> io::Result<()> {
    let old = with_suffix(binary, ".old");
    if old.try_exists()? {
        if binary.try_exists()? {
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
    replace_binary(src, dst, before_copy, false)
}

fn replace_binary(
    src: &Path,
    dst: &Path,
    before_copy: impl FnOnce() -> io::Result<()>,
    keep_backup: bool,
) -> io::Result<()> {
    recover_binary(dst)?;
    let old = with_suffix(dst, ".old");
    let staged = with_suffix(dst, ".new");
    let has_old = dst.try_exists()?;
    if has_old {
        fs::rename(dst, &old)?;
    }
    let result = (|| {
        before_copy()?;
        let mut input = fs::File::open(src)?;
        let mut output = fs::File::create_new(&staged)?;
        io::copy(&mut input, &mut output)?;
        make_executable(&staged)?;
        output.sync_all()?;
        drop(output);
        fs::rename(&staged, dst)
    })();
    if let Err(error) = result {
        let _ = remove_if_exists(&staged);
        if has_old && let Err(restore) = fs::rename(&old, dst) {
            return Err(io::Error::other(format!(
                "replacement failed ({error}); restoring {} failed ({restore})",
                old.display()
            )));
        }
        return Err(error);
    }
    if has_old && !keep_backup {
        // A running Windows image can hold the backup open until the next invocation.
        let _ = fs::remove_file(old);
    }
    Ok(())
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
    fs::copy(source.join(BINARY), bin.join(BINARY))?;
    make_executable(&bin.join(BINARY))?;
    if source.join(RPC_BINARY).is_file() {
        fs::copy(source.join(RPC_BINARY), bin.join(RPC_BINARY))?;
        make_executable(&bin.join(RPC_BINARY))?;
    }
    if source.join(HOST_BINARY).is_file() {
        fs::copy(source.join(HOST_BINARY), bin.join(HOST_BINARY))?;
        make_executable(&bin.join(HOST_BINARY))?;
    }
    for metadata in ["CHANGELOG.md", "LICENSE", "NOTICE"] {
        if source.join(metadata).is_file() {
            // get_package_dir uses the executable's directory for standalone binaries.
            fs::copy(source.join(metadata), bin.join(metadata))?;
        }
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn activate(root: &Path, version: &str, staging: &Path) -> io::Result<()> {
    use std::os::unix::fs::symlink;
    let current = root.join("current");
    if current
        .symlink_metadata()
        .is_ok_and(|meta| !meta.file_type().is_symlink())
    {
        return Err(io::Error::other("current must be a symlink"));
    }
    let next = staging.join("current");
    symlink(Path::new("releases").join(version), &next)?;
    let bin = root.join("bin");
    fs::create_dir_all(&bin)?;
    let launcher = bin.join(BINARY);
    let launcher_target = Path::new("../current/bin").join(BINARY);
    let regular_launcher = match launcher.symlink_metadata() {
        Ok(metadata) if metadata.is_file() => true,
        Ok(metadata)
            if metadata.file_type().is_symlink()
                && fs::read_link(&launcher)? == launcher_target =>
        {
            false
        }
        Ok(_) => return Err(io::Error::other("unexpected bin/kiana launcher")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    let created = launcher.symlink_metadata().is_err() && !regular_launcher;
    if created {
        symlink(&launcher_target, &launcher)?;
    }
    let previous = staging.join("previous-current");
    let next_launcher = staging.join("launcher");
    if regular_launcher {
        symlink(&launcher_target, &next_launcher)?;
        if let Ok(target) = fs::read_link(&current) {
            symlink(target, &previous)?;
        }
    }
    if let Err(error) = fs::rename(next, &current) {
        if created {
            let _ = fs::remove_file(launcher);
        }
        return Err(error);
    }
    if regular_launcher && let Err(error) = fs::rename(next_launcher, launcher) {
        if previous.symlink_metadata().is_ok() {
            fs::rename(previous, current)?;
        } else {
            fs::remove_file(current)?;
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn recover_current(root: &Path) -> io::Result<()> {
    let current = root.join("current");
    let old = root.join(STAGING_DIR).join("previous-current");
    if !current.try_exists()? && old.try_exists()? {
        fs::rename(old, current)?;
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn activate(root: &Path, version: &str, staging: &Path) -> io::Result<()> {
    let current = root.join("current");
    let release = root.join("releases").join(version);
    let next = staging.join("current");
    let previous = staging.join("previous-current");
    let source = release.join("bin").join(BINARY);
    let bin = root.join("bin");
    fs::create_dir_all(&bin)?;

    let old = current.symlink_metadata();
    if old.as_ref().is_ok_and(|meta| meta.is_file()) {
        // The PowerShell installer uses a version file and a stable .cmd launcher.
        let old_version = fs::read_to_string(&current)?;
        super::action::normalize_version(&old_version).map_err(io::Error::other)?;
        return switch_version_file(&next, &current, version);
    }
    if old.as_ref().is_ok_and(|meta| {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
    }) {
        return Err(io::Error::other(
            "current must be a junction, symlink, or version file",
        ));
    }

    let release_path = release.canonicalize()?;
    let junction = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command",
            "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:UPDATE_LINK -Target $env:UPDATE_TARGET | Out-Null"])
        .env("UPDATE_LINK", &next)
        .env("UPDATE_TARGET", release_path)
        .output();
    let has_current = old.is_ok();
    let can_switch = junction.is_ok_and(|out| out.status.success());
    if has_current {
        fs::rename(&current, &previous)?;
    }
    let switched = if can_switch {
        fs::rename(&next, &current)
    } else {
        switch_version_file(&next, &current, version)
    };
    if let Err(error) = switched {
        if has_current {
            fs::rename(&previous, &current)?;
        }
        return Err(error);
    }

    if let Err(error) = replace_binary(&source, &bin.join(BINARY), || Ok(()), !can_switch) {
        if can_switch {
            fs::remove_dir(&current)?;
        } else {
            fs::remove_file(&current)?;
        }
        if has_current {
            fs::rename(previous, current)?;
        }
        return Err(error);
    }
    if has_current {
        let _ = fs::remove_dir(previous);
    }
    Ok(())
}

#[cfg(windows)]
fn switch_version_file(staged: &Path, current: &Path, version: &str) -> io::Result<()> {
    fs::write(staged, format!("{version}\r\n"))?;
    fs::rename(staged, current)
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
