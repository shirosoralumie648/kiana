//! 切换三个独立发布程序的启动入口，由自更新安装流程在安装锁内调用。
//!
//! # 切换与进程中断恢复
//! 先在暂存区准备新入口和发布指针，写下 `pending` 后才改动生效目录。
//! 暂存指针仍存在时，恢复流程逐一还原旧入口并删除本次新增项。指针移到
//! `current` 后即提交，后续清理暂存文件不会撤回新版本。Windows 旧版
//! 目录联接需要先移走，提交前中断时一并恢复。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::install::{
    BINARIES, STAGING_DIR, has_entry, recover_binary, remove_if_exists, replace_binary,
};

const PENDING: &str = "pending";
const NEXT_CURRENT: &str = "current";
const PREVIOUS_CURRENT: &str = "previous-current";
const CREATE: &str = "create-launcher";
const ADDITIONS: &str = "planned-additions";
const REPLACE: &str = "replace-launcher";
const BACKUP: &str = "previous-launcher";
#[cfg(windows)]
const SCRIPTS: [&str; 3] = ["kiana.cmd", "kiana-rpc.cmd", "kiana-host.cmd"];

pub(super) fn recover(root: &Path) -> io::Result<()> {
    let staging = root.join(STAGING_DIR);
    if has_entry(&staging)? {
        let metadata = staging.symlink_metadata()?;
        if !metadata.is_dir() || is_reparse_point(&metadata) {
            return Err(io::Error::other("expected a self-update staging directory"));
        }
        rollback(root, &staging)?;
    }
    let bin = root.join("bin");
    let current_bin = current_bin(root)?;
    for binary in BINARIES {
        recover_binary(&bin.join(binary))?;
        if let Some(current_bin) = &current_bin {
            recover_binary(&current_bin.join(binary))?;
        }
    }
    Ok(())
}

fn current_bin(root: &Path) -> io::Result<Option<PathBuf>> {
    let current = root.join("current");
    #[cfg(windows)]
    if current
        .symlink_metadata()
        .is_ok_and(|metadata| metadata.is_file() && !is_reparse_point(&metadata))
    {
        let value = fs::read_to_string(&current)?;
        let version = super::action::normalize_version(&value).map_err(io::Error::other)?;
        return Ok(Some(root.join("releases").join(version).join("bin")));
    }
    Ok(current.is_dir().then(|| current.join("bin")))
}

pub(super) fn activate(root: &Path, version: &str, staging: &Path) -> io::Result<()> {
    let bin = root.join("bin");
    fs::create_dir_all(&bin)?;
    let metadata = bin.symlink_metadata()?;
    if !metadata.is_dir() || is_reparse_point(&metadata) {
        return Err(io::Error::other("bin must be a directory"));
    }

    for directory in [CREATE, ADDITIONS, REPLACE, BACKUP] {
        fs::create_dir(staging.join(directory))?;
    }
    let current = root.join("current");
    let version_file = prepare_current(&current, &staging.join(NEXT_CURRENT), root, version)?;
    prepare_launchers(
        &bin,
        staging,
        &root.join("releases").join(version),
        version_file,
    )?;
    fs::File::create_new(staging.join(PENDING))?.sync_all()?;
    for name in launcher_names() {
        let destination = bin.join(name);
        let replacement = staging.join(REPLACE).join(name);
        let addition = staging.join(CREATE).join(name);
        if has_entry(&replacement)? {
            replace_binary(
                &replacement,
                &destination,
                Some(&staging.join(BACKUP).join(name)),
            )?;
        } else if has_entry(&addition)? {
            fs::rename(addition, destination)?;
        }
    }
    #[cfg(windows)]
    if has_entry(&current)? && is_reparse_point(&current.symlink_metadata()?) {
        fs::rename(&current, staging.join(PREVIOUS_CURRENT))?;
    }
    fs::rename(staging.join(NEXT_CURRENT), current)
}

pub(super) fn rollback(root: &Path, staging: &Path) -> io::Result<()> {
    let current = root.join("current");
    let previous = staging.join(PREVIOUS_CURRENT);
    if !has_entry(&current)? && has_entry(&previous)? {
        fs::rename(&previous, &current)?;
    }
    let pending = staging.join(PENDING);
    if !has_entry(&pending)? || !has_entry(&staging.join(NEXT_CURRENT))? {
        return Ok(());
    }
    for name in launcher_names() {
        let destination = root.join("bin").join(name);
        let backup = staging.join(BACKUP).join(name);
        if has_entry(&backup)? {
            if has_entry(&destination)? {
                // Windows can move a running image away, but cannot overwrite it.
                fs::rename(&destination, staging.join(REPLACE).join(name))?;
            }
            fs::rename(backup, &destination)?;
        }
    }
    for name in launcher_names() {
        let addition = staging.join(CREATE).join(name);
        // Keep an independent marker so removing a new entry can be retried.
        if has_entry(&staging.join(ADDITIONS).join(name))? && !has_entry(&addition)? {
            let destination = root.join("bin").join(name);
            if has_entry(&destination)? {
                fs::rename(destination, addition)?;
            }
        }
    }
    remove_if_exists(&pending)
}

fn launcher_names() -> impl Iterator<Item = &'static str> {
    #[cfg(windows)]
    return BINARIES.into_iter().chain(SCRIPTS);
    #[cfg(not(windows))]
    BINARIES.into_iter()
}

fn staged_launcher(staging: &Path, name: &str, replace: bool) -> io::Result<PathBuf> {
    if replace {
        Ok(staging.join(REPLACE).join(name))
    } else {
        fs::File::create_new(staging.join(ADDITIONS).join(name))?;
        Ok(staging.join(CREATE).join(name))
    }
}

#[cfg(unix)]
fn is_reparse_point(_metadata: &fs::Metadata) -> bool {
    false
}

#[cfg(unix)]
fn prepare_current(current: &Path, next: &Path, _root: &Path, version: &str) -> io::Result<bool> {
    use std::os::unix::fs::symlink;
    if has_entry(current)? && !current.symlink_metadata()?.file_type().is_symlink() {
        return Err(io::Error::other("current must be a symlink"));
    }
    symlink(Path::new("releases").join(version), next)?;
    Ok(false)
}

#[cfg(unix)]
fn prepare_launchers(bin: &Path, staging: &Path, _release: &Path, _: bool) -> io::Result<()> {
    use std::os::unix::fs::symlink;
    for name in BINARIES {
        let launcher = bin.join(name);
        let target = Path::new("../current/bin").join(name);
        let replace = match launcher.symlink_metadata() {
            Ok(metadata) if metadata.is_file() => true,
            Ok(metadata)
                if metadata.file_type().is_symlink() && fs::read_link(&launcher)? == target =>
            {
                continue;
            }
            Ok(_) => {
                return Err(io::Error::other(format!(
                    "unexpected launcher: {}",
                    launcher.display()
                )));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error),
        };
        symlink(target, staged_launcher(staging, name, replace)?)?;
    }
    Ok(())
}

#[cfg(windows)]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(windows)]
fn prepare_current(current: &Path, next: &Path, root: &Path, version: &str) -> io::Result<bool> {
    if has_entry(current)? {
        let metadata = current.symlink_metadata()?;
        if metadata.is_file() && !is_reparse_point(&metadata) {
            // The PowerShell installer uses a version file and stable .cmd launchers.
            super::action::normalize_version(&fs::read_to_string(current)?)
                .map_err(io::Error::other)?;
            fs::write(next, format!("{version}\r\n"))?;
            return Ok(true);
        }
        if !is_reparse_point(&metadata) {
            return Err(io::Error::other(
                "current must be a junction, symlink, or version file",
            ));
        }
    }

    let release = root.join("releases").join(version).canonicalize()?;
    let junction = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command",
            "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:UPDATE_LINK -Target $env:UPDATE_TARGET | Out-Null"])
        .env("UPDATE_LINK", next)
        .env("UPDATE_TARGET", release)
        .output();
    if !junction.is_ok_and(|out| out.status.success()) {
        fs::write(next, format!("{version}\r\n"))?;
    }
    Ok(false)
}

#[cfg(windows)]
fn prepare_launchers(
    bin: &Path,
    staging: &Path,
    release: &Path,
    version_file: bool,
) -> io::Result<()> {
    for (binary, script) in BINARIES.into_iter().zip(SCRIPTS) {
        let executable = bin.join(binary);
        let direct = has_entry(&executable)?;
        if direct && !executable.symlink_metadata()?.is_file() {
            return Err(io::Error::other(format!(
                "unexpected launcher: {}",
                executable.display()
            )));
        }
        if direct || !version_file {
            let next = staged_launcher(staging, binary, direct)?;
            fs::copy(release.join("bin").join(binary), &next)?;
            fs::OpenOptions::new().write(true).open(next)?.sync_all()?;
        }
        if version_file {
            let launcher = bin.join(script);
            let expected = cmd_launcher(binary);
            if has_entry(&launcher)? {
                if fs::read_to_string(&launcher)? != expected {
                    return Err(io::Error::other(format!(
                        "unexpected launcher: {}",
                        launcher.display()
                    )));
                }
            } else if !direct {
                fs::write(staged_launcher(staging, script, false)?, expected)?;
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
fn cmd_launcher(binary: &str) -> String {
    format!(
        "@echo off\r\nsetlocal\r\nset \"kiana_version=\"\r\n\
         set /p \"kiana_version=\" < \"%~dp0..\\current\"\r\n\
         if not defined kiana_version exit /b 1\r\n\
         \"%~dp0..\\releases\\%kiana_version%\\bin\\{binary}\" %*\r\n\
         exit /b %errorlevel%\r\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_all_three_launchers() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let installed = root.join("bin");
        let release = root.join("releases/2.0.0/bin");
        let staging = root.join(STAGING_DIR);
        fs::create_dir(&installed).unwrap();
        fs::create_dir(&staging).unwrap();
        fs::create_dir_all(&release).unwrap();
        #[cfg(windows)]
        fs::write(root.join("current"), "1.0.0\r\n").unwrap();
        for name in BINARIES {
            fs::write(installed.join(name), "old").unwrap();
            fs::write(release.join(name), name).unwrap();
        }
        activate(root, "2.0.0", &staging).unwrap();
        recover(root).unwrap();
        for name in BINARIES {
            assert_eq!(fs::read_to_string(installed.join(name)).unwrap(), name);
        }
        assert_eq!(
            crate::install_context::active_release(root),
            root.join("releases/2.0.0").canonicalize().ok()
        );
    }

    #[cfg(windows)]
    #[test]
    fn creates_companion_cmd_launchers_for_powershell_install() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let staging = root.join(STAGING_DIR);
        let release = root.join("releases/2.0.0/bin");
        fs::create_dir_all(&release).unwrap();
        fs::create_dir(&staging).unwrap();
        fs::write(root.join("current"), "1.0.0\r\n").unwrap();
        for binary in BINARIES {
            fs::write(release.join(binary), binary).unwrap();
        }
        activate(root, "2.0.0", &staging).unwrap();
        for (exe, script) in BINARIES.into_iter().zip(SCRIPTS) {
            assert_eq!(
                fs::read_to_string(root.join("bin").join(script)).unwrap(),
                cmd_launcher(exe)
            );
        }
        assert_eq!(
            fs::read_to_string(root.join("current")).unwrap(),
            "2.0.0\r\n"
        );
    }

    #[test]
    fn recovers_all_three_launchers_after_interruption() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let installed = root.join("bin");
        let staging = root.join(STAGING_DIR);
        #[cfg(windows)]
        let active = {
            fs::write(root.join("current"), "1.0.0\r\n").unwrap();
            root.join("releases/1.0.0/bin")
        };
        #[cfg(unix)]
        let active = root.join("current/bin");
        fs::create_dir(&installed).unwrap();
        fs::create_dir_all(&active).unwrap();
        fs::create_dir(&staging).unwrap();
        for directory in [CREATE, ADDITIONS, REPLACE, BACKUP] {
            fs::create_dir(staging.join(directory)).unwrap();
        }
        fs::write(staging.join(PENDING), []).unwrap();
        fs::write(staging.join(NEXT_CURRENT), []).unwrap();
        for name in BINARIES {
            fs::write(installed.join(name), "new").unwrap();
            fs::write(staging.join(BACKUP).join(name), name).unwrap();
            fs::write(active.join(format!("{name}.old")), name).unwrap();
            fs::write(active.join(format!("{name}.new")), "interrupted").unwrap();
        }
        recover(root).unwrap();
        recover(root).unwrap();
        for name in BINARIES {
            assert_eq!(fs::read_to_string(installed.join(name)).unwrap(), name);
            assert_eq!(fs::read_to_string(active.join(name)).unwrap(), name);
            assert!(!active.join(format!("{name}.old")).exists());
            assert!(!active.join(format!("{name}.new")).exists());
        }
    }

    #[test]
    fn removes_only_new_launchers_when_activation_does_not_commit() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let installed = root.join("bin");
        let staging = root.join(STAGING_DIR);
        fs::create_dir(&installed).unwrap();
        fs::create_dir(&staging).unwrap();
        for directory in [CREATE, ADDITIONS, REPLACE, BACKUP] {
            fs::create_dir(staging.join(directory)).unwrap();
        }
        fs::write(staging.join(PENDING), []).unwrap();
        fs::write(staging.join(NEXT_CURRENT), []).unwrap();
        let [original, added, pending] = BINARIES;
        fs::write(installed.join(original), original).unwrap();
        fs::write(installed.join(added), added).unwrap();
        fs::write(staged_launcher(&staging, pending, false).unwrap(), pending).unwrap();
        fs::write(staging.join(ADDITIONS).join(added), []).unwrap();
        rollback(root, &staging).unwrap();
        rollback(root, &staging).unwrap();
        assert!(installed.join(original).exists());
        assert!(!installed.join(added).exists());
        assert!(!installed.join(pending).exists());
    }
}
