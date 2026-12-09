//! Publishes verified releases and restores or completes an interrupted installation.

use std::{
    fs::{self, File, OpenOptions, Permissions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use kiana_json::js_object::stringify;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use super::{UpdateError, UpdateManifest, UpdateStageStatus, Version};

pub(super) fn install(
    manifest: UpdateManifest,
    artifact: Vec<u8>,
    target: &Path,
    health_check: impl FnOnce(&Path) -> bool,
) -> Result<(), UpdateError> {
    let files = InstallFiles::lock(target)?;
    if files.has_backup()? {
        return Err(UpdateError::PendingBackup);
    }
    if let Some(installed) = files.installed_release()?
        && Version::update_status(&manifest.version, &installed.version)?
            == UpdateStageStatus::AlreadyUpToDate
    {
        return if installed.matches(target)? {
            Ok(())
        } else {
            Err(UpdateError::Digest)
        };
    }

    let mut original = open_regular(target)?;
    let permissions = original.metadata()?.permissions();
    let candidate =
        files.stage_file(Some(permissions.clone()), |file| file.write_all(&artifact))?;
    let release = InstalledRelease {
        version: manifest.version,
        sha256: manifest.sha256,
    };
    let marker = files.stage_file(None, |file| {
        let json = stringify(&serde_json::json!({
            "version": release.version,
            "sha256": release.sha256,
        }));
        file.write_all(json.as_bytes())
    })?;
    let backup = files.stage_file(Some(permissions), |file| {
        io::copy(&mut original, file).map(|_| ())
    })?;
    drop(original);
    backup
        .persist_noclobber(&files.backup)
        .map_err(|error| error.error)?;
    files.sync_parent()?;

    if let Err(error) = publish(candidate, target) {
        files.discard_backup()?;
        return Err(error.into());
    }
    let mut rollback = PendingInstall {
        files: &files,
        active: true,
    };
    let result = (|| {
        files.sync_parent()?;
        if !health_check(target) {
            return Err(UpdateError::HealthCheck);
        }
        if !release.matches(target)? {
            return Err(UpdateError::Digest);
        }
        publish(marker, &files.version)?;
        Ok(())
    })();
    if let Err(error) = result {
        rollback.restore()?;
        return Err(error);
    }

    // 在清除备份前先持久化健康检查通过的提交记录。进程中断后按摘要区分提交与回滚。
    rollback.active = false;
    files.sync_parent()?;
    files.discard_backup()?;
    Ok(())
}

pub(super) fn recover(target: &Path) -> Result<bool, UpdateError> {
    let files = InstallFiles::lock(target)?;
    if !files.has_backup()? {
        return Ok(false);
    }
    drop(open_regular(&files.backup)?);
    if let Some(installed) = files.installed_release()?
        && installed.matches(target)?
    {
        files.discard_backup()?;
    } else {
        files.restore_backup().map_err(UpdateError::Rollback)?;
    }
    Ok(true)
}

struct InstallFiles<'a> {
    target: &'a Path,
    parent: &'a Path,
    backup: PathBuf,
    version: PathBuf,
    _lock: File,
    #[cfg(unix)]
    directory: File,
}

impl<'a> InstallFiles<'a> {
    fn lock(target: &'a Path) -> io::Result<Self> {
        let name = target
            .file_name()
            .ok_or_else(|| io::Error::other("Missing update target filename"))?;
        let parent = target
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        if !parent.symlink_metadata()?.is_dir() {
            return Err(io::Error::other("Update requires a real target directory"));
        }
        #[cfg(unix)]
        let directory = {
            use std::os::unix::fs::OpenOptionsExt;
            OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(parent)?
        };
        let side_file = |suffix| {
            let mut name = name.to_os_string();
            name.push(suffix);
            parent.join(name)
        };
        let lock_path = side_file(".update-lock");
        let lock = regular_options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        require_regular(&lock)?;
        lock.try_lock().map_err(io::Error::from)?;
        Ok(Self {
            target,
            parent,
            backup: side_file(".update-backup"),
            version: side_file(".update-version"),
            _lock: lock,
            #[cfg(unix)]
            directory,
        })
    }

    fn has_backup(&self) -> io::Result<bool> {
        match self.backup.symlink_metadata() {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn installed_release(&self) -> Result<Option<InstalledRelease>, UpdateError> {
        let file = match open_regular(&self.version) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let release: InstalledRelease = serde_json::from_reader(file).map_err(io::Error::other)?;
        Version::parse(&release.version)?;
        release.digest()?;
        Ok(Some(release))
    }

    fn stage_file(
        &self,
        permissions: Option<Permissions>,
        write: impl FnOnce(&mut File) -> io::Result<()>,
    ) -> io::Result<NamedTempFile> {
        let mut temp = tempfile::Builder::new()
            .prefix(".kiana-update.")
            .tempfile_in(self.parent)?;
        write(temp.as_file_mut())?;
        if let Some(permissions) = permissions {
            temp.as_file().set_permissions(permissions)?;
        }
        temp.as_file().sync_all()?;
        Ok(temp)
    }

    fn restore_backup(&self) -> io::Result<()> {
        fs::rename(&self.backup, self.target)?;
        self.sync_parent()
    }

    fn discard_backup(&self) -> io::Result<()> {
        fs::remove_file(&self.backup)?;
        self.sync_parent()
    }

    fn sync_parent(&self) -> io::Result<()> {
        #[cfg(unix)]
        return self.directory.sync_all();
        #[cfg(not(unix))]
        Ok(())
    }
}

#[derive(Deserialize)]
struct InstalledRelease {
    version: String,
    sha256: String,
}

impl InstalledRelease {
    fn digest(&self) -> Result<[u8; 32], UpdateError> {
        let mut digest = [0; 32];
        hex::decode_to_slice(&self.sha256, &mut digest).map_err(|_| UpdateError::Digest)?;
        Ok(digest)
    }

    fn matches(&self, target: &Path) -> Result<bool, UpdateError> {
        let mut file = match open_regular(target) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        let mut hash = Sha256::new();
        let mut buffer = [0; 16 * 1024];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hash.update(&buffer[..read]);
        }
        Ok(hash.finalize()[..] == self.digest()?)
    }
}

struct PendingInstall<'a> {
    files: &'a InstallFiles<'a>,
    active: bool,
}

impl PendingInstall<'_> {
    fn restore(&mut self) -> Result<(), UpdateError> {
        self.active = false;
        self.files.restore_backup().map_err(UpdateError::Rollback)
    }
}

impl Drop for PendingInstall<'_> {
    fn drop(&mut self) {
        if self.active {
            let _ = self.restore();
        }
    }
}

#[cfg(not(windows))]
fn publish(file: NamedTempFile, target: &Path) -> io::Result<()> {
    file.persist(target).map(drop).map_err(|error| error.error)
}

#[cfg(windows)]
fn publish(file: NamedTempFile, target: &Path) -> io::Result<()> {
    let (_file, name) = file.keep().map_err(|error| error.error)?;
    let mut temp = tempfile::TempPath::try_from_path(name)?;
    fs::rename(&temp, target)?;
    temp.disable_cleanup(true);
    Ok(())
}

fn open_regular(path: &Path) -> io::Result<File> {
    let file = regular_options().read(true).open(path)?;
    require_regular(&file)?;
    Ok(file)
}

fn require_regular(file: &File) -> io::Result<()> {
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::other("Update requires a regular file"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::other("Update does not follow reparse points"));
        }
    }
    Ok(())
}

fn regular_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options
}
