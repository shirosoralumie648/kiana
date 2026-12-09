//! Linux's AF_ALG interface supplies native SHA-256 and HMAC-SHA-256.

use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

pub(super) type Digest = [u8; 32];

pub(super) fn sha256(parts: &[&[u8]]) -> io::Result<Digest> {
    digest(b"sha256", None, parts)
}

pub(super) fn hmac_sha256(key: &Digest, parts: &[&[u8]]) -> io::Result<Digest> {
    digest(b"hmac(sha256)", Some(key), parts)
}

fn digest(name: &[u8], key: Option<&Digest>, parts: &[&[u8]]) -> io::Result<Digest> {
    // SAFETY: the returned fd is checked before taking exclusive ownership.
    let socket =
        owned(unsafe { libc::socket(libc::AF_ALG, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0) })?;
    let mut address = libc::sockaddr_alg {
        salg_family: libc::AF_ALG as libc::sa_family_t,
        salg_type: [0; 14],
        salg_feat: 0,
        salg_mask: 0,
        salg_name: [0; 64],
    };
    address.salg_type[..4].copy_from_slice(b"hash");
    address.salg_name[..name.len()].copy_from_slice(name);
    // SAFETY: address points to a fully initialized Linux sockaddr_alg of the given length.
    check(unsafe {
        libc::bind(
            socket.as_raw_fd(),
            (&raw const address).cast(),
            size_of::<libc::sockaddr_alg>() as libc::socklen_t,
        )
    })?;
    if let Some(key) = key {
        // SAFETY: key remains readable for the duration of setsockopt.
        check(unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::SOL_ALG,
                libc::ALG_SET_KEY,
                key.as_ptr().cast(),
                key.len() as libc::socklen_t,
            )
        })?;
    }
    // SAFETY: no peer address is needed, so both address arguments are null.
    let operation = owned(unsafe {
        libc::accept4(
            socket.as_raw_fd(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            libc::SOCK_CLOEXEC,
        )
    })?;
    for part in parts {
        for chunk in part.chunks(64 * 1024) {
            send(&operation, chunk, libc::MSG_MORE)?;
        }
    }
    // An empty message without MSG_MORE finalizes the buffered digest.
    send(&operation, &[], 0)?;
    let mut digest = [0; 32];
    File::from(operation).read_exact(&mut digest)?;
    Ok(digest)
}

fn send(socket: &OwnedFd, mut bytes: &[u8], flags: libc::c_int) -> io::Result<()> {
    loop {
        // SAFETY: bytes is valid for length bytes, and send never retains the pointer.
        let sent = unsafe {
            libc::send(
                socket.as_raw_fd(),
                bytes.as_ptr().cast(),
                bytes.len(),
                flags,
            )
        };
        if sent < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        if sent as usize == bytes.len() {
            return Ok(());
        }
        if sent == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        bytes = &bytes[sent as usize..];
    }
}

fn check(result: libc::c_int) -> io::Result<()> {
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn owned(fd: libc::c_int) -> io::Result<OwnedFd> {
    check(fd)?;
    // SAFETY: both callers pass a newly allocated descriptor on success.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}
