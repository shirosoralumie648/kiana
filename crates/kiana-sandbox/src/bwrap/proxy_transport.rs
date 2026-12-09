//! A TCP listener created inside a private network namespace and owned by the host.
//! No connection to the host network exists inside that namespace.

use std::io;
use std::mem::size_of;
use std::net::{SocketAddrV4, TcpListener};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixDatagram;
use std::sync::{Arc, Mutex};

use tokio::{io::unix::AsyncFd, sync::watch, task::JoinSet};

use crate::proxy::{ManagedProxy, ProxyDenial};
use crate::spawn::SpawnOptions;

const MAX_CONNECTIONS: usize = 32;
const MAX_DENIALS: usize = 32;
pub(crate) type DenialLog = Arc<Mutex<Vec<ProxyDenial>>>;

pub(crate) struct ProxyTransport {
    receiver: UnixDatagram,
}

pub(crate) struct ChildNetwork {
    sender: UnixDatagram,
    address: libc::sockaddr_in,
    uid_map: String,
    gid_map: String,
}

impl ProxyTransport {
    pub(crate) fn prepare(endpoint: SocketAddrV4) -> io::Result<(Self, ChildNetwork)> {
        // Check exit supervision before starting a workload.
        drop(pidfd(std::process::id())?);
        let (receiver, sender) = UnixDatagram::pair()?;
        // SAFETY: getuid and getgid have no preconditions.
        let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
        let child = ChildNetwork {
            sender,
            address: libc::sockaddr_in {
                sin_family: libc::AF_INET as libc::sa_family_t,
                sin_port: endpoint.port().to_be(),
                sin_addr: libc::in_addr {
                    s_addr: u32::from_ne_bytes(endpoint.ip().octets()),
                },
                sin_zero: [0; 8],
            },
            uid_map: format!("{uid} {uid} 1\n"),
            gid_map: format!("{gid} {gid} 1\n"),
        };
        Ok((Self { receiver }, child))
    }

    pub(crate) fn serve(
        self,
        proxy: Arc<ManagedProxy>,
        pid: u32,
        stop: watch::Receiver<()>,
    ) -> io::Result<DenialLog> {
        let listener = TcpListener::from(receive_listener(&self.receiver)?);
        let listener = tokio::net::TcpListener::from_std(listener)?;
        // The listener and every accepted stream are in the child netns. The
        // readiness FD for the supervisor closes this transport on process exit.
        let supervisor = match pidfd(pid) {
            Ok(fd) => {
                // SAFETY: this freshly opened descriptor is registered once and owned by AsyncFd.
                unsafe { AsyncFd::register_with_interest(fd, tokio::io::Interest::READABLE) }?
            }
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) => {
                return Ok(DenialLog::default());
            }
            Err(error) => return Err(error),
        };
        let denials = DenialLog::default();
        tokio::spawn(run_proxy(
            listener,
            proxy,
            supervisor,
            stop,
            denials.clone(),
        ));
        Ok(denials)
    }
}

async fn run_proxy(
    listener: tokio::net::TcpListener,
    proxy: Arc<ManagedProxy>,
    supervisor: AsyncFd<OwnedFd>,
    mut stop: watch::Receiver<()>,
    denials: DenialLog,
) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _ = stop.changed() => break,
            _ = supervisor.readable() => break,
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
            accepted = listener.accept(), if connections.len() < MAX_CONNECTIONS => {
                let Ok((client, _)) = accepted else { break };
                let proxy = proxy.clone();
                let denials = denials.clone();
                connections.spawn(async move {
                    let _ = proxy.serve_with_denials(client, |denial| {
                        if let Ok(mut entries) = denials.lock()
                            && entries.len() < MAX_DENIALS
                        {
                            entries.push(denial.clone());
                        }
                    }).await;
                });
            }
        }
    }
}

fn pidfd(pid: u32) -> io::Result<OwnedFd> {
    // SAFETY: pidfd_open with flags 0 returns a new descriptor or an error.
    owned(unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0u32) as RawFd })
}

impl ChildNetwork {
    pub(crate) fn enter(&self) -> io::Result<()> {
        // SAFETY: This runs in the newly forked, single-threaded child. The
        // combined unshare makes the private network namespace belong to the
        // child user namespace, so it can enable loopback without host privileges.
        check(unsafe { libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) })?;
        write_proc(c"/proc/self/uid_map", self.uid_map.as_bytes())?;
        write_proc(c"/proc/self/setgroups", b"deny\n")?;
        write_proc(c"/proc/self/gid_map", self.gid_map.as_bytes())?;
        let listener = tcp_socket()?;
        enable_loopback(&listener)?;
        // SAFETY: address is the complete IPv4 sockaddr; the socket is live.
        check(unsafe {
            libc::bind(
                listener.as_raw_fd(),
                std::ptr::from_ref(&self.address).cast(),
                size_of::<libc::sockaddr_in>() as libc::socklen_t,
            )
        })?;
        // SAFETY: the socket was just bound and is owned by this process.
        check(unsafe { libc::listen(listener.as_raw_fd(), MAX_CONNECTIONS as i32) })?;
        send_listener(&self.sender, &listener)
    }
}

fn write_proc(path: &std::ffi::CStr, bytes: &[u8]) -> io::Result<()> {
    // SAFETY: path is an absolute, NUL-terminated procfs filename.
    let file = owned(unsafe { libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC) })?;
    // SAFETY: bytes points to an initialized buffer and the descriptor is open.
    match unsafe { libc::write(file.as_raw_fd(), bytes.as_ptr().cast(), bytes.len()) } {
        n if n == bytes.len() as isize => Ok(()),
        n if n < 0 => Err(io::Error::last_os_error()),
        _ => Err(io::Error::from(io::ErrorKind::WriteZero)),
    }
}

fn tcp_socket() -> io::Result<OwnedFd> {
    // SAFETY: the fixed arguments request a new IPv4 TCP socket.
    owned(unsafe {
        libc::socket(
            libc::AF_INET,
            libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            0,
        )
    })
}

fn enable_loopback(socket: &OwnedFd) -> io::Result<()> {
    // SAFETY: all-zero is a valid representation for ifreq and its integer union.
    let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
    request.ifr_name[0] = b'l' as libc::c_char;
    request.ifr_name[1] = b'o' as libc::c_char;
    // SAFETY: SIOCGIFFLAGS writes the flags for the provided local interface.
    check(unsafe { libc::ioctl(socket.as_raw_fd(), libc::SIOCGIFFLAGS, &mut request) })?;
    // SAFETY: after SIOCGIFFLAGS the flags field is initialized.
    request.ifr_ifru.ifru_flags = unsafe { request.ifr_ifru.ifru_flags } | libc::IFF_UP as i16;
    // SAFETY: SIOCSIFFLAGS only changes lo in the freshly isolated netns.
    check(unsafe { libc::ioctl(socket.as_raw_fd(), libc::SIOCSIFFLAGS, &request) })
}

fn send_listener(channel: &UnixDatagram, listener: &OwnedFd) -> io::Result<()> {
    let mut byte = 0u8;
    let mut control = [0usize; 4];
    let mut iov = listener_message_iov(&mut byte);
    let mut message = listener_message(&mut iov, &mut control);
    // SAFETY: control has room and alignment for one cmsghdr and its RawFd.
    unsafe {
        let cmsg = libc::CMSG_FIRSTHDR(&message);
        (*cmsg).cmsg_level = libc::SOL_SOCKET;
        (*cmsg).cmsg_type = libc::SCM_RIGHTS;
        (*cmsg).cmsg_len = libc::CMSG_LEN(size_of::<RawFd>() as u32) as _;
        libc::CMSG_DATA(cmsg)
            .cast::<RawFd>()
            .write_unaligned(listener.as_raw_fd());
        message.msg_controllen = libc::CMSG_SPACE(size_of::<RawFd>() as u32) as _;
        if libc::sendmsg(channel.as_raw_fd(), &message, libc::MSG_NOSIGNAL) != 1 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn receive_listener(channel: &UnixDatagram) -> io::Result<OwnedFd> {
    let mut byte = 0u8;
    let mut control = [0usize; 4];
    let mut iov = listener_message_iov(&mut byte);
    let mut message = listener_message(&mut iov, &mut control);
    // SAFETY: recvmsg has writable payload and control buffers. The connected
    // datagram peer belongs only to the trusted pre-exec hook and sends one FD.
    unsafe {
        if libc::recvmsg(
            channel.as_raw_fd(),
            &mut message,
            libc::MSG_DONTWAIT | libc::MSG_CMSG_CLOEXEC,
        ) != 1
        {
            return Err(io::Error::last_os_error());
        }
        let cmsg = libc::CMSG_FIRSTHDR(&message);
        if cmsg.is_null()
            || (*cmsg).cmsg_level != libc::SOL_SOCKET
            || (*cmsg).cmsg_type != libc::SCM_RIGHTS
            || (*cmsg).cmsg_len != libc::CMSG_LEN(size_of::<RawFd>() as u32) as _
        {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        owned(libc::CMSG_DATA(cmsg).cast::<RawFd>().read_unaligned())
    }
}

fn listener_message_iov(byte: &mut u8) -> libc::iovec {
    libc::iovec {
        iov_base: std::ptr::from_mut(byte).cast(),
        iov_len: 1,
    }
}

fn listener_message(iov: &mut libc::iovec, control: &mut [usize; 4]) -> libc::msghdr {
    // SAFETY: unused msghdr fields are valid when zeroed.
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = iov;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = size_of::<[usize; 4]>() as _;
    message
}

fn owned(fd: RawFd) -> io::Result<OwnedFd> {
    check(fd)?;
    // SAFETY: callers only pass newly allocated descriptors or a negative errno result.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn check(result: i32) -> io::Result<()> {
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn set_proxy_environment(options: &mut SpawnOptions, endpoint: SocketAddrV4) {
    let env = options.env.get_or_insert_with(|| {
        std::env::vars_os()
            .filter(|(key, _)| {
                key.to_str()
                    .is_some_and(crate::env_policy::is_default_allowed_env_name)
            })
            .collect()
    });
    env.retain(|(key, _)| {
        key.to_str().is_some_and(|name| {
            !name.to_ascii_uppercase().ends_with("_PROXY")
                && !crate::env_policy::is_sensitive_env_name(name)
        })
    });
    let http = format!("http://{endpoint}");
    for key in [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        env.push((key.into(), http.clone().into()));
    }
    for key in ["NO_PROXY", "no_proxy"] {
        env.push((key.into(), "".into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn descriptor_transfer_retains_identity_and_close_on_exec() {
        let (receiver, sender) = UnixDatagram::pair().unwrap();
        let file = std::fs::File::open("/dev/null").unwrap();
        let original = file.metadata().unwrap();
        send_listener(&sender, &file.into()).unwrap();
        let received = receive_listener(&receiver).unwrap();
        // SAFETY: this command observes the flags of the received descriptor.
        let flags = unsafe { libc::fcntl(received.as_raw_fd(), libc::F_GETFD) };
        assert_eq!(flags & libc::FD_CLOEXEC, libc::FD_CLOEXEC);
        let actual = std::fs::File::from(received).metadata().unwrap();
        assert_eq!(
            (actual.dev(), actual.ino()),
            (original.dev(), original.ino())
        );
    }

    #[test]
    fn replaces_all_proxy_settings_and_drops_sensitive_explicit_environment() {
        let mut options = SpawnOptions {
            env: Some(vec![
                (
                    "HTTPS_PROXY".into(),
                    "http://host:old-password@example.net".into(),
                ),
                ("No_PrOxY".into(), "example.net".into()),
                ("GITHUB_TOKEN".into(), "secret".into()),
                ("PATH".into(), "/bin".into()),
            ]),
            ..Default::default()
        };
        set_proxy_environment(&mut options, SocketAddrV4::new(Ipv4Addr::LOCALHOST, 18423));
        let env = options.env.unwrap();
        assert_eq!(
            env.iter().find(|(k, _)| k == "HTTPS_PROXY").unwrap().1,
            "http://127.0.0.1:18423"
        );
        assert_eq!(env.iter().find(|(k, _)| k == "NO_PROXY").unwrap().1, "");
        assert!(
            !env.iter()
                .any(|(k, _)| k == "GITHUB_TOKEN" || k == "No_PrOxY")
        );
        assert!(env.iter().any(|(k, v)| k == "PATH" && v == "/bin"));
    }
}
