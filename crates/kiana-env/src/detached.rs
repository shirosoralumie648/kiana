//! A private, same-user FIFO rendezvous keeps the daemon independent of its SSH relay.

use crate::frame::{Frame, PING};
use crate::output::Output;
use crate::session_loop::{self, PING_INTERVAL, Seen, now_ms};
use crate::signals::TerminationSignals;
use crate::{Server, sys};
use serde_json::json;
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(25);
const STARTUP_GRACE: Duration = Duration::from_secs(5);
const READY: u8 = 1;

#[expect(
    clippy::disallowed_methods,
    reason = "kiana-env 不依赖 kiana-core；脱离终端重启自身需保留 setsid/stdio 与参数语义"
)]
pub(super) fn launch(token: &str, silence_ms: u64, grace_ms: u64) -> io::Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg("--detached-worker")
        .arg(silence_ms.to_string())
        .arg(grace_ms.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // SAFETY: setsid runs in the child before exec and does not touch shared Rust state.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn()?;
    let mut directory = String::new();
    let mut startup = BufReader::new(child.stdout.take().expect("piped worker startup"));
    startup.read_line(&mut directory)?;
    drop(startup);
    if directory.is_empty() {
        let status = child.wait()?;
        return Err(io::Error::other(format!(
            "detached worker failed to start ({status})"
        )));
    }
    let result = relay(token, Path::new(directory.trim_end_matches('\n')));
    let _ = child.try_wait();
    result
}

pub(super) fn relay(token: &str, session: &Path) -> io::Result<()> {
    private_directory(session)?;
    let mut connection = Directory::create(&session.join("pending-"))?;
    for name in ["in", "out"] {
        make_fifo(&connection.0.join(name))?;
    }

    // Keep the input open long enough for the worker to open its end. The output's
    // reader must exist before publishing, so the worker can reject abandoned relays.
    let anchor = open_fifo(&connection.0.join("in"), false)?;
    let input = open_fifo(&connection.0.join("in"), true)?;
    let mut output = open_fifo(&connection.0.join("out"), false)?;
    connection.publish()?;
    let started = Instant::now();
    loop {
        let mut ready = [0];
        match output.read(&mut ready) {
            Ok(1) if ready[0] == READY => break,
            Ok(1) => return Err(io::Error::other("detached worker refused the attachment")),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
        if started.elapsed() >= STARTUP_GRACE {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "session did not accept the attachment",
            ));
        }
        thread::sleep(POLL);
    }
    drop(anchor);
    session_loop::handshake(&mut io::stdout().lock(), token)?;
    let stop = Arc::new(AtomicBool::new(false));
    let mut output = Pipe {
        file: output,
        stop: stop.clone(),
    };
    thread::Builder::new()
        .name("kiana-env-relay-in".into())
        .spawn(move || {
            let mut input = Pipe { file: input, stop };
            let _ = io::copy(&mut io::stdin().lock(), &mut input);
        })?;
    let mut stdout = io::stdout().lock();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = output.read(&mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        stdout.write_all(&buffer[..count])?;
        stdout.flush()?;
    }
}

fn private_directory(path: &Path) -> io::Result<()> {
    let directory = fs::symlink_metadata(path)?;
    // SAFETY: geteuid has no pointer arguments or preconditions.
    let uid = unsafe { libc::geteuid() };
    if !directory.is_dir() || directory.uid() != uid || directory.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unsafe session directory",
        ));
    }
    Ok(())
}

fn make_fifo(path: &Path) -> io::Result<()> {
    let path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid session path"))?;
    // SAFETY: path is NUL-terminated and valid for this call.
    if unsafe { libc::mkfifo(path.as_ptr(), 0o600) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn open_fifo(path: &Path, write: bool) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(!write)
        .write(write)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    if !file.metadata()?.file_type().is_fifo() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid session pipe",
        ));
    }
    Ok(file)
}

struct Pipe {
    file: File,
    stop: Arc<AtomicBool>,
}

impl Pipe {
    fn retry(
        &mut self,
        event: libc::c_short,
        mut action: impl FnMut(&mut File) -> io::Result<usize>,
    ) -> io::Result<usize> {
        while !self.stop.load(Ordering::Relaxed) {
            match action(&mut self.file) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                other => return other,
            }
            let mut request = libc::pollfd {
                fd: self.file.as_raw_fd(),
                events: event,
                revents: 0,
            };
            // SAFETY: the descriptor remains open and poll can access one initialized entry.
            let ready = unsafe { libc::poll(&mut request, 1, POLL.as_millis() as libc::c_int) };
            if ready < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }
        Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "session attachment closed",
        ))
    }
}

impl Read for Pipe {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.retry(libc::POLLIN, |file| file.read(bytes))
    }
}

impl Write for Pipe {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.retry(libc::POLLOUT, |file| file.write(bytes))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Directory(PathBuf);

impl Directory {
    fn create(prefix: &Path) -> io::Result<Self> {
        let prefix = prefix
            .to_str()
            .filter(|value| !value.contains('\n'))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid session directory path",
                )
            })?;
        Ok(Self(PathBuf::from(sys::mkdtemp(prefix)?)))
    }

    fn publish(&mut self) -> io::Result<()> {
        let name = self
            .0
            .file_name()
            .and_then(|value| value.to_str())
            .and_then(|value| value.strip_prefix("pending-"))
            .expect("pending directory created by this relay");
        let destination = self.0.with_file_name(format!("attach-{name}"));
        fs::rename(&self.0, &destination)?;
        self.0 = destination;
        Ok(())
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Attachment {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
    last_seen: Arc<AtomicU64>,
}

impl Attachment {
    fn start(server: &Arc<Server>, input: File, mut output: File) -> io::Result<Self> {
        output.write_all(&[READY])?;
        let stop = Arc::new(AtomicBool::new(false));
        let mut reader = Pipe {
            file: input,
            stop: stop.clone(),
        };
        let mut writer = Pipe {
            file: output,
            stop: stop.clone(),
        };
        let server = server.clone();
        let attachment = server.output.attach();
        let last_seen = Arc::new(AtomicU64::new(now_ms()));
        let seen = last_seen.clone();
        let connection_stop = stop.clone();
        let spawned = thread::Builder::new()
            .name("kiana-env-attachment".into())
            .spawn(move || {
                thread::scope(|scope| {
                    let output = &server.output;
                    let reader_stop = connection_stop.clone();
                    let _ = scope.spawn(move || {
                        let _ = output.run(&mut BufWriter::with_capacity(1 << 20, &mut writer));
                        reader_stop.store(true, Ordering::Relaxed);
                    });
                    let mut input = BufReader::with_capacity(
                        1 << 20,
                        Seen {
                            inner: &mut reader,
                            last_seen: seen,
                        },
                    );
                    let _ = session_loop::serve_frames(&server, &mut input, attachment);
                    connection_stop.store(true, Ordering::Relaxed);
                    output.disconnect();
                });
            });
        spawned.map(|thread| Self {
            stop,
            thread,
            last_seen,
        })
    }

    fn stop(self, server: &Server) {
        self.stop.store(true, Ordering::Relaxed);
        server.output.disconnect();
        let _ = self.thread.join();
        for id in server.output.watchers() {
            if let Some(control) = server.control(id) {
                control.cancel(false);
            }
        }
    }
}

pub(super) fn worker(silence_ms: u64, grace_ms: u64) -> io::Result<()> {
    let signals = TerminationSignals::block()?;
    let session = fs::canonicalize(sys::tmpdir())
        .and_then(|base| Directory::create(&base.join("kiana-env-")))
        .or_else(|_| Directory::create(Path::new("/tmp/kiana-env-")))?;
    let server = Server::new(
        Output::detachable(),
        Some(session.0.to_string_lossy().into_owned()),
        silence_ms,
        Some(grace_ms),
    );
    {
        let server = server.clone();
        let directory = session.0.clone();
        signals.listen(move |result| {
            let _ = fs::remove_dir_all(directory);
            session_loop::shutdown_on_signal(&server, result);
        })?;
    }
    {
        let mut stdout = io::stdout().lock();
        writeln!(stdout, "{}", session.0.display())?;
        stdout.flush()?;
    }
    let result = accept_connections(&server, &session.0, Duration::from_millis(grace_ms));
    drop(session);
    session_loop::begin_shutdown(&server, |_| {});
    session_loop::wait_for_shutdown(&server, || true);
    result
}

fn next_connection(session: &Path) -> io::Result<Option<(File, File)>> {
    for entry in fs::read_dir(session)? {
        let entry = entry?;
        if !entry.file_name().as_encoded_bytes().starts_with(b"attach-") {
            continue;
        }
        let path = entry.path();
        if private_directory(&path).is_err() {
            continue;
        }
        let connection = Directory(path);
        let input = open_fifo(&connection.0.join("in"), false);
        let output = open_fifo(&connection.0.join("out"), true);
        if let (Ok(input), Ok(output)) = (input, output) {
            return Ok(Some((input, output)));
        }
    }
    Ok(None)
}

fn accept_connections(server: &Arc<Server>, session: &Path, grace: Duration) -> io::Result<()> {
    let mut attachment: Option<Attachment> = None;
    let mut detached_since = Instant::now();
    let mut retention = grace.max(STARTUP_GRACE);
    let mut last_ping = Instant::now();
    loop {
        if let Some(current) = &attachment {
            let silent = now_ms().saturating_sub(current.last_seen.load(Ordering::Relaxed));
            if current.thread.is_finished() || silent >= server.silence_ms {
                attachment.take().expect("current attachment").stop(server);
                detached_since = Instant::now();
            } else if last_ping.elapsed() >= PING_INTERVAL {
                server.output.control(Frame::new(PING, 0, json!({})));
                last_ping = Instant::now();
            }
        }
        if attachment.is_none() && detached_since.elapsed() >= retention {
            return Ok(());
        }
        match next_connection(session) {
            Ok(Some((input, output))) => {
                if let Some(previous) = attachment.take() {
                    previous.stop(server);
                    detached_since = Instant::now();
                }
                match Attachment::start(server, input, output) {
                    Ok(current) => {
                        attachment = Some(current);
                        last_ping = Instant::now();
                        retention = grace;
                    }
                    Err(_) => server.output.disconnect(),
                }
            }
            Ok(None) => thread::sleep(POLL),
            Err(error) => {
                if let Some(previous) = attachment.take() {
                    previous.stop(server);
                }
                return Err(error);
            }
        }
    }
}
