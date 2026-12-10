//! Saves an exported diagnostics archive to the user's filesystem.

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

use kiana_session_core::work_protocol::errors::{ErrorCode, ProtocolError};

const MAX_ARCHIVE_BYTES: usize = 16 * 1024 * 1024;

pub(super) fn save(archive: &[u8]) -> Result<PathBuf, ProtocolError> {
    validate_archive(archive).map_err(ProtocolError::new)?;
    let home = std::env::home_dir()
        .filter(|path| path.is_absolute())
        .ok_or_else(|| ProtocolError::new(ErrorCode::NotFound))?;
    save_to_home(&home, archive).map_err(|_| ProtocolError::new(ErrorCode::Invalid))
}

fn validate_archive(archive: &[u8]) -> Result<(), ErrorCode> {
    if (22..=MAX_ARCHIVE_BYTES).contains(&archive.len()) && archive.starts_with(b"PK\x03\x04") {
        Ok(())
    } else {
        Err(ErrorCode::InvalidParams)
    }
}

fn save_to_home(home: &Path, archive: &[u8]) -> io::Result<PathBuf> {
    save_to_directory(&home.join("Downloads"), archive)
        .or_else(|_| save_to_directory(home, archive))
}

fn save_to_directory(directory: &Path, archive: &[u8]) -> io::Result<PathBuf> {
    let directory = directory.canonicalize()?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    for counter in 0..1000 {
        let name = if counter == 0 {
            "kiana-diagnostics.zip".to_owned()
        } else {
            format!("kiana-diagnostics ({counter}).zip")
        };
        let path = directory.join(name);
        let mut file = match options.open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let written = file.write_all(archive).and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = written {
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        return Ok(path);
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "diagnostics filenames already in use",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_to_downloads_without_overwriting_and_falls_back_to_home() {
        let home =
            std::env::temp_dir().join(format!("kiana-diagnostics-test-{}", std::process::id()));
        fs::create_dir(&home).unwrap();
        let downloads = home.join("Downloads");
        let archive = b"PK\x03\x04fixture bytes in a ZIP";
        assert_eq!(validate_archive(archive), Ok(()));
        assert_eq!(
            validate_archive(b"not a zip"),
            Err(ErrorCode::InvalidParams)
        );

        let fallback = save_to_home(&home, archive).unwrap();
        assert_eq!(
            fallback.parent(),
            Some(home.canonicalize().unwrap().as_path())
        );
        fs::create_dir(&downloads).unwrap();
        let first = save_to_home(&home, archive).unwrap();
        assert_eq!(
            first,
            downloads
                .canonicalize()
                .unwrap()
                .join("kiana-diagnostics.zip")
        );
        let second = save_to_home(&home, b"different bytes").unwrap();
        assert_eq!(second, first.with_file_name("kiana-diagnostics (1).zip"));
        assert_eq!(fs::read(&first).unwrap(), archive);
        assert_eq!(fs::read(&second).unwrap(), b"different bytes");
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt, symlink};
            assert_eq!(
                fs::metadata(&first).unwrap().permissions().mode() & 0o777,
                0o600
            );
            let existing_link = first.with_file_name("kiana-diagnostics (2).zip");
            symlink(&first, &existing_link).unwrap();
            let third = save_to_home(&home, archive).unwrap();
            assert_eq!(third, first.with_file_name("kiana-diagnostics (3).zip"));
            assert_eq!(fs::read_link(existing_link).unwrap(), first);
        }
        fs::remove_dir_all(home).unwrap();
    }
}
