//! Read transcript ownership without creating, opening for write or migrating a session.

use serde_json::Value;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;

pub(crate) fn open_regular(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::other("Expected a regular file"));
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("Expected a regular file"));
    }
    Ok(file)
}

/// Keep the discovery limit in sync with SessionManager. Ignore malformed
/// leading lines, but do not look past a valid entry that is not a header.
pub(crate) fn read_header(path: &Path) -> io::Result<Value> {
    let reader = BufReader::new(open_regular(path)?.take(1024 * 1024));
    for line in reader.lines() {
        let line = line?;
        let Ok(value) = serde_json::from_str::<Value>(line.trim_start_matches('\u{feff}')) else {
            continue;
        };
        if value["type"] == "session" {
            return Ok(value);
        }
        break;
    }
    Err(io::Error::other("Invalid session header"))
}

pub(crate) fn belongs_to(header: &Value, cwd: &Path) -> bool {
    header["cwd"]
        .as_str()
        .filter(|s| !s.is_empty())
        .is_some_and(|path| {
            let cwd = cwd.to_string_lossy();
            kiana_core::paths::resolve_path(path, &cwd, &Default::default())
                == kiana_core::paths::resolve_path(&cwd, &cwd, &Default::default())
        })
}
