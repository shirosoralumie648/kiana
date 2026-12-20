//! Binds restricted Unix sockets and removes a socket only while its lease still owns the path.

use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use tokio::net::UnixListener;

use crate::EventFeed;

use super::security::{Endpoint, RateSource};
use super::{DaemonConfig, DaemonServer, DaemonTask};

impl DaemonServer {
    /// Bind an owner-only Unix socket and start serving HTTP/1. Use `Host: localhost` in requests.
    /// The socket's parent must be owned by the current effective user and inaccessible to other
    /// users, so they cannot access the socket between creation and its `0o600` permission check.
    /// The socket path must be absent, and is removed when the listener exits.
    pub fn bind_unix(self, path: impl AsRef<Path>) -> io::Result<DaemonTask> {
        let (listener, lease) = bind_private_socket(path.as_ref())?;
        self.print_pairing_code();
        Ok(tokio::spawn(async move {
            let _lease = lease;
            self.serve_listener(Endpoint::Unix, || async {
                let (stream, _) = listener.accept().await?;
                Ok((stream, RateSource::Unix))
            })
            .await
        }))
    }
}

/// Bind and start an event-feed daemon on a private Unix socket, without opening a TCP listener.
pub fn bind_daemon_unix(
    feed: EventFeed,
    config: DaemonConfig,
    path: impl AsRef<Path>,
) -> io::Result<DaemonTask> {
    DaemonServer::new(feed, config).bind_unix(path)
}

pub(super) struct SocketLease {
    path: PathBuf,
    device: u64,
    inode: u64,
}

impl Drop for SocketLease {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path).is_ok_and(|metadata| {
            metadata.file_type().is_socket()
                && metadata.dev() == self.device
                && metadata.ino() == self.inode
        }) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn bind_private_socket(path: &Path) -> io::Result<(UnixListener, SocketLease)> {
    let (listener, lease) = bind_private_listener(path)?;
    listener.set_nonblocking(true)?;
    Ok((UnixListener::from_std(listener)?, lease))
}

pub(super) fn bind_private_listener(
    path: &Path,
) -> io::Result<(std::os::unix::net::UnixListener, SocketLease)> {
    let name = path.file_name().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "Unix socket needs a file name")
    })?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .canonicalize()?;
    let parent_metadata = fs::metadata(&parent)?;
    // SAFETY: geteuid takes no arguments and has no caller preconditions.
    let uid = unsafe { libc::geteuid() };
    if !parent_metadata.is_dir()
        || parent_metadata.uid() != uid
        || parent_metadata.mode() & 0o077 != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Unix socket requires a private directory owned by the current user",
        ));
    }

    let path = parent.join(name);
    let listener = std::os::unix::net::UnixListener::bind(&path)?;
    let metadata = fs::symlink_metadata(&path)?;
    if !metadata.file_type().is_socket() || metadata.uid() != uid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Unix socket failed the ownership check",
        ));
    }
    let lease = SocketLease {
        path,
        device: metadata.dev(),
        inode: metadata.ino(),
    };
    fs::set_permissions(&lease.path, Permissions::from_mode(0o600))?;
    let metadata = fs::symlink_metadata(&lease.path)?;
    if metadata.mode() & 0o7777 != 0o600
        || metadata.dev() != lease.device
        || metadata.ino() != lease.inode
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Unix socket failed the mode check",
        ));
    }
    Ok((listener, lease))
}
