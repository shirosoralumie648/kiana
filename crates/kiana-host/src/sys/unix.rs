//! Unix descriptor, random-byte, and session-file operations for the host process.

use std::fs::{self, File, OpenOptions};
use std::io::{self, PipeWriter};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

use tokio::io::AsyncReadExt;
use tokio::net::unix::pipe;

pub(super) const STDIN: RawFd = libc::STDIN_FILENO;
pub(super) const STDOUT: RawFd = libc::STDOUT_FILENO;
pub(super) const STDERR: RawFd = libc::STDERR_FILENO;

pub(super) fn duplicate(fd: RawFd) -> io::Result<File> {
    // SAFETY: fcntl returns a newly owned descriptor on success.
    let fd = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the descriptor is valid and belongs to this File.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn replace_fd(from: RawFd, to: RawFd) -> io::Result<()> {
    // SAFETY: dup2 only accesses the supplied descriptor numbers.
    if unsafe { libc::dup2(from, to) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) struct ConsoleRedirect;

impl ConsoleRedirect {
    pub(super) fn new(writer: PipeWriter) -> io::Result<Self> {
        let null = File::open("/dev/null")?;
        let previous = [duplicate(STDIN)?, duplicate(STDOUT)?, duplicate(STDERR)?];
        let replacements = [
            (STDIN, null.as_raw_fd()),
            (STDOUT, writer.as_raw_fd()),
            (STDERR, writer.as_raw_fd()),
        ];
        for (index, (to, from)) in replacements.into_iter().enumerate() {
            if let Err(error) = replace_fd(from, to) {
                for ((to, _), file) in replacements[..index].iter().zip(previous) {
                    let _ = replace_fd(file.as_raw_fd(), *to);
                }
                return Err(error);
            }
        }
        Ok(Self)
    }
}

impl Drop for ConsoleRedirect {
    fn drop(&mut self) {
        if let Ok(null) = File::options().write(true).open("/dev/null") {
            let _ = replace_fd(null.as_raw_fd(), STDOUT);
            let _ = replace_fd(null.as_raw_fd(), STDERR);
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) fn fill_random(mut bytes: &mut [u8]) -> io::Result<()> {
    while !bytes.is_empty() {
        // SAFETY: the output buffer is valid for the requested length.
        let count =
            unsafe { libc::syscall(libc::SYS_getrandom, bytes.as_mut_ptr(), bytes.len(), 0_u32) };
        if count > 0 {
            bytes = &mut bytes[count as usize..];
        } else if count == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "getrandom returned no entropy",
            ));
        } else {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub(super) fn fill_random(bytes: &mut [u8]) -> io::Result<()> {
    // SAFETY: the BSD-family OS CSPRNG writes exactly the requested size.
    unsafe { libc::arc4random_buf(bytes.as_mut_ptr().cast(), bytes.len()) };
    Ok(())
}

pub(crate) fn create_session_file(path: &Path) -> io::Result<()> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    Ok(())
}

pub(crate) fn same_file(left: &Path, right: &Path) -> bool {
    fs::metadata(left)
        .ok()
        .zip(fs::metadata(right).ok())
        .is_some_and(|(a, b)| a.dev() == b.dev() && a.ino() == b.ino())
}

pub(crate) struct ShutdownSignals {
    reader: pipe::Receiver,
    _writer: pipe::Sender,
    previous_term: libc::sigaction,
    previous_interrupt: libc::sigaction,
}

static SIGNAL_WRITER: AtomicI32 = AtomicI32::new(-1);

impl ShutdownSignals {
    pub(crate) fn install() -> io::Result<Self> {
        let (writer, reader) = pipe::pipe()?;
        // SAFETY: initialize the signal handler, flags, and mask before installing.
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        action.sa_sigaction = wake_for_signal as *const () as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART;
        // SAFETY: the destination is a valid signal mask.
        unsafe { libc::sigemptyset(&mut action.sa_mask) };
        SIGNAL_WRITER
            .compare_exchange(-1, writer.as_raw_fd(), Ordering::Relaxed, Ordering::Relaxed)
            .map_err(|_| io::Error::other("host signals already installed"))?;
        let (previous_term, previous_interrupt) = install_signals(&action).inspect_err(|_| {
            SIGNAL_WRITER.store(-1, Ordering::Relaxed);
        })?;
        Ok(Self {
            reader,
            _writer: writer,
            previous_term,
            previous_interrupt,
        })
    }

    pub(crate) async fn recv(&mut self) -> io::Result<u8> {
        self.reader.read_u8().await
    }
}

impl Drop for ShutdownSignals {
    fn drop(&mut self) {
        let _ = change_signal_action(libc::SIGTERM, &self.previous_term);
        let _ = change_signal_action(libc::SIGINT, &self.previous_interrupt);
        SIGNAL_WRITER.store(-1, Ordering::Relaxed);
    }
}

extern "C" fn wake_for_signal(signal: libc::c_int) {
    let fd = SIGNAL_WRITER.load(Ordering::Relaxed);
    if fd >= 0 {
        let code: u8 = 128 + signal as u8;
        // SAFETY: write is async-signal-safe. This nonblocking pipe needs one byte.
        unsafe { libc::write(fd, std::ptr::from_ref(&code).cast(), 1) };
    }
}

fn install_signals(action: &libc::sigaction) -> io::Result<(libc::sigaction, libc::sigaction)> {
    let previous_term = change_signal_action(libc::SIGTERM, action)?;
    let previous_interrupt = change_signal_action(libc::SIGINT, action).inspect_err(|_| {
        let _ = change_signal_action(libc::SIGTERM, &previous_term);
    })?;
    Ok((previous_term, previous_interrupt))
}

fn change_signal_action(
    signal: libc::c_int,
    action: &libc::sigaction,
) -> io::Result<libc::sigaction> {
    let mut previous = std::mem::MaybeUninit::uninit();
    // SAFETY: sigaction initializes previous on success.
    if unsafe { libc::sigaction(signal, action, previous.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the preceding call succeeded.
    Ok(unsafe { previous.assume_init() })
}

const TERM_GRACE: Duration = Duration::from_millis(125);
const KILL_GRACE: Duration = Duration::from_millis(250);
const REAP_POLL: Duration = Duration::from_millis(2);

pub(crate) struct ProcessGroup {
    leader: libc::pid_t,
    isolated_session: bool,
    reaped: bool,
}

impl ProcessGroup {
    pub(crate) fn isolate() -> io::Result<Self> {
        // SAFETY: these calls only query or change this process's session and group.
        let (leader, isolated_session) = unsafe {
            let pid = libc::getpid();
            let isolated_session = libc::setsid() >= 0 || libc::getsid(0) == pid;
            if !isolated_session && libc::getpgrp() != pid {
                return Err(io::Error::last_os_error());
            }
            (pid, isolated_session)
        };
        #[cfg(target_os = "linux")]
        // SAFETY: subreaper status applies only to this process and its descendants.
        if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            leader,
            isolated_session,
            reaped: false,
        })
    }

    pub(crate) fn reap(&mut self) {
        if std::mem::replace(&mut self.reaped, true) {
            return;
        }
        if self.isolated_session {
            terminate_group(self.leader);
        } else {
            // A launcher may have set a process group without starting a new
            // session. In that case only the host's children are ours to signal.
            for child in members(self.leader, false) {
                // SAFETY: group enumeration is disabled, so only children are listed.
                unsafe { libc::kill(child, libc::SIGTERM) };
            }
        }
        let deadline = Instant::now() + TERM_GRACE;
        while self.reap_and_check() && Instant::now() < deadline {
            std::thread::sleep(REAP_POLL);
        }
        kiana_core::shell::kill_tracked_detached_children();

        let deadline = Instant::now() + KILL_GRACE;
        loop {
            // SIGKILL cannot be blocked or ignored. Send it to the surviving
            // members individually so the host can flush and return its exit code.
            for pid in members(self.leader, self.isolated_session) {
                // SAFETY: members lists only our descendants and omits the leader.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
            if !self.reap_and_check() || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(REAP_POLL);
        }
    }

    fn reap_and_check(&self) -> bool {
        loop {
            // SAFETY: waitpid only reaps this process's own children.
            let pid = unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) };
            if pid == 0 {
                return true;
            }
            if pid < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return !members(self.leader, self.isolated_session).is_empty();
            }
        }
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        self.reap();
    }
}

fn terminate_group(group: libc::pid_t) {
    let mut previous = std::mem::MaybeUninit::uninit();
    // SAFETY: a zeroed sigaction is a valid base and its mask is initialized below.
    let mut ignore: libc::sigaction = unsafe { std::mem::zeroed() };
    ignore.sa_sigaction = libc::SIG_IGN;
    // SAFETY: the signal disposition structures point to valid, aligned memory. The
    // host is a group member, so ignore only this synchronous broadcast and restore
    // the disposition before waiting or doing any other cleanup.
    unsafe {
        libc::sigemptyset(&mut ignore.sa_mask);
        if libc::sigaction(libc::SIGTERM, &ignore, previous.as_mut_ptr()) == 0 {
            libc::killpg(group, libc::SIGTERM);
            libc::sigaction(libc::SIGTERM, previous.as_ptr(), std::ptr::null_mut());
        }
    }
}

#[cfg(target_os = "linux")]
fn members(_: libc::pid_t, _: bool) -> Vec<libc::pid_t> {
    // A subreaper adopts each orphaned descendant, including separate process groups.
    fs::read_dir("/proc/self/task")
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|task| fs::read_to_string(task.path().join("children")).ok())
        .flat_map(|list| {
            list.split_whitespace()
                .filter_map(|pid| pid.parse().ok())
                .collect::<Vec<_>>()
        })
        .collect()
}

#[cfg(target_os = "macos")]
fn members(leader: libc::pid_t, include_group: bool) -> Vec<libc::pid_t> {
    let mut members = list_processes(libc::proc_listchildpids, leader);
    if include_group {
        members.extend(
            list_processes(libc::proc_listpgrppids, leader)
                .into_iter()
                .filter(|&pid| {
                    // SAFETY: getpgid only queries process identity. Recheck membership
                    // to avoid targeting a process that recycled a vanished member's PID.
                    pid != leader && unsafe { libc::getpgid(pid) } == leader
                }),
        );
    }
    members.sort_unstable();
    members.dedup();
    members
}

#[cfg(target_os = "macos")]
fn list_processes(
    list: unsafe extern "C" fn(libc::pid_t, *mut libc::c_void, libc::c_int) -> libc::c_int,
    id: libc::pid_t,
) -> Vec<libc::pid_t> {
    let mut pids = vec![0; 32];
    loop {
        let Ok(bytes) = libc::c_int::try_from(std::mem::size_of_val(pids.as_slice())) else {
            return Vec::new();
        };
        // SAFETY: the libproc wrappers output a count of PIDs and write at most `bytes`.
        let count = unsafe { list(id, pids.as_mut_ptr().cast(), bytes) }.max(0) as usize;
        if count < pids.len() {
            pids.truncate(count);
            pids.retain(|&pid| pid > 0);
            return pids;
        }
        pids.resize(pids.len() * 2, 0);
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
#[expect(
    clippy::disallowed_methods,
    reason = "非 Linux/macOS 平台用 /bin/ps 枚举进程组成员，需保留 ps 参数与输出解析"
)]
fn members(leader: libc::pid_t, include_group: bool) -> Vec<libc::pid_t> {
    use std::process::{Command, Stdio};

    let Ok(probe) = Command::new("/bin/ps")
        .args(["-axo", "pid=,ppid=,pgid="])
        .stdout(Stdio::piped())
        .spawn()
    else {
        return Vec::new();
    };
    let probe_pid = probe.id() as libc::pid_t;
    let Ok(output) = probe.wait_with_output() else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace().filter_map(|part| part.parse().ok());
            let (pid, parent, group) = (fields.next()?, fields.next()?, fields.next()?);
            (pid > 0
                && pid != leader
                && pid != probe_pid
                && (parent == leader || (include_group && group == leader)))
                .then_some(pid)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    fn run_isolated(name: &str) -> bool {
        const PROBE: &str = "KIANA_TEST_HOST_GROUP_CHILD";
        if std::env::var_os(PROBE).is_some() {
            return true;
        }
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name])
            .env(PROBE, "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        false
    }

    fn sigterm_disposition() -> libc::sighandler_t {
        let mut action = std::mem::MaybeUninit::<libc::sigaction>::uninit();
        // SAFETY: sigaction writes the current disposition into the output buffer.
        unsafe {
            assert_eq!(
                libc::sigaction(libc::SIGTERM, std::ptr::null(), action.as_mut_ptr()),
                0
            );
            action.assume_init().sa_sigaction
        }
    }

    #[test]
    fn isolated_group_escalates_to_sigkill_and_reaps_term_ignoring_child() {
        if !run_isolated(
            "sys::unix::tests::isolated_group_escalates_to_sigkill_and_reaps_term_ignoring_child",
        ) {
            return;
        }
        let mut group = ProcessGroup::isolate().unwrap();
        let mut child = Command::new("sh")
            .args(["-c", "trap '' TERM; echo ready; exec sleep 30"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert_eq!(ready.trim(), "ready");
        let previous = sigterm_disposition();
        let start = Instant::now();
        group.reap();
        assert!(start.elapsed() >= TERM_GRACE);
        assert_eq!(sigterm_disposition(), previous);
        assert_eq!(child.wait().unwrap_err().raw_os_error(), Some(libc::ECHILD));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn isolated_process_group_reaps_a_detached_descendant() {
        if !run_isolated("sys::unix::tests::isolated_process_group_reaps_a_detached_descendant") {
            return;
        }
        let mut group = ProcessGroup::isolate().unwrap();
        let mut child = Command::new("sh")
            .args(["-c", "setsid sleep 30 & echo $!; wait"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut pid = String::new();
        output.read_line(&mut pid).unwrap();
        let pid: libc::pid_t = pid.trim().parse().unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        // SAFETY: getsid only queries the test child's process attributes.
        while unsafe { libc::getsid(pid) } != pid && Instant::now() < deadline {
            std::thread::yield_now();
        }
        // SAFETY: the PID came from the isolated test process's own child.
        let detached = unsafe { libc::getsid(pid) } == pid;
        group.reap();
        let _ = child.wait();
        // SAFETY: signal zero checks whether the test descendant still exists.
        let found = unsafe { libc::kill(pid, 0) };
        assert!(detached);
        assert_eq!(found, -1, "detached process {pid} survived host cleanup");
    }
}
