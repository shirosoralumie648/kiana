//! OS-specific sidecar shutdown and descendant cleanup using process groups or Job Objects.

use std::{io, process::ExitStatus};

use tokio::process::{Child, Command};

#[cfg(unix)]
pub(super) struct ProcessGroup(Option<i32>);

#[cfg(unix)]
impl ProcessGroup {
    pub(super) fn configure(command: &mut Command) {
        command.process_group(0);
        #[cfg(target_os = "linux")]
        {
            let parent = std::process::id();
            // SAFETY: between fork and exec we only use direct system calls
            // and construct errno values. Check the race where the extension
            // host died before we could register its death signal.
            unsafe {
                command.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM, 0, 0, 0) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    if libc::getppid() as u32 != parent {
                        return Err(io::Error::from_raw_os_error(libc::ESRCH));
                    }
                    Ok(())
                });
            }
        }
    }

    pub(super) fn attach(child: &Child) -> io::Result<Self> {
        Ok(Self(child.id().and_then(|id| i32::try_from(id).ok())))
    }

    pub(super) fn request_shutdown(&self) -> bool {
        self.0.filter(|id| *id > 1).is_some_and(|id| {
            // SAFETY: id is a positive child PID and SIGTERM is a valid signal.
            unsafe { libc::kill(id, libc::SIGTERM) == 0 }
        })
    }

    pub(super) fn terminate(&mut self) {
        if let Some(id) = self.0.take().filter(|id| *id > 1) {
            // SAFETY: the negated child PID addresses its dedicated process group.
            unsafe { libc::kill(-id, libc::SIGKILL) };
        }
    }
}

#[cfg(windows)]
pub(super) struct ProcessGroup(std::os::windows::io::OwnedHandle);

#[cfg(windows)]
impl ProcessGroup {
    pub(super) fn configure(command: &mut Command) {
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }

    pub(super) fn attach(child: &Child) -> io::Result<Self> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::System::JobObjects::*;

        // SAFETY: both optional pointer arguments may be null for an unnamed job.
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: CreateJobObjectW returned a valid handle owned by this call.
        let job = unsafe { OwnedHandle::from_raw_handle(raw.cast()) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let child = child
            .raw_handle()
            .ok_or_else(|| io::Error::other("Missing host process handle"))?;
        // SAFETY: the job is live and the buffer has the type and size required by the class.
        if unsafe {
            SetInformationJobObject(
                job.as_raw_handle().cast(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                std::mem::size_of_val(&limits) as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the job is owned locally and the live Child owns the process handle.
        if unsafe { AssignProcessToJobObject(job.as_raw_handle().cast(), child.cast()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(job))
    }

    pub(super) fn request_shutdown(&self) -> bool {
        // The hidden child has no console to receive a Ctrl+C event.
        false
    }

    pub(super) fn terminate(&mut self) {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;
        // SAFETY: self owns the job handle for the duration of this call.
        unsafe { TerminateJobObject(self.0.as_raw_handle().cast(), 1) };
    }
}

impl ProcessGroup {
    #[cfg(not(unix))]
    pub(super) async fn wait(&mut self, child: &mut Child) -> io::Result<ExitStatus> {
        child.wait().await
    }

    #[cfg(unix)]
    pub(super) async fn wait(&mut self, child: &mut Child) -> io::Result<ExitStatus> {
        use std::time::Duration;
        use tokio::signal::unix::{SignalKind, signal};

        let Some(pid) = self.0.filter(|pid| *pid > 1) else {
            return child.wait().await;
        };
        let mut exits = signal(SignalKind::child())?;
        loop {
            let abnormal = {
                // SAFETY: zeroed siginfo_t supplies writable storage and a no-status sentinel.
                let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
                // SAFETY: WNOWAIT leaves our specific child unreaped and keeps its PID reserved.
                if unsafe {
                    libc::waitid(
                        libc::P_PID,
                        pid as libc::id_t,
                        &mut info,
                        libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                    )
                } < 0
                {
                    let error = io::Error::last_os_error();
                    if error.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    if error.raw_os_error() == Some(libc::ECHILD) {
                        self.0 = None;
                    }
                    return Err(error);
                }
                // SAFETY: successful waitid supplies either an exit notification or the zero sentinel.
                (unsafe { info.si_pid() } != 0).then(|| {
                    // SAFETY: the notification supplies the exit code or terminating signal.
                    info.si_code != libc::CLD_EXITED || unsafe { info.si_status() } != 0
                })
            };
            if let Some(abnormal) = abnormal {
                if abnormal {
                    // SAFETY: the unreaped leader still reserves the process group ID.
                    unsafe { libc::kill(-pid, libc::SIGKILL) };
                }
                self.0 = None;
                return child.wait().await;
            }
            // Periodically recheck if SIGCHLD was delivered before the listener subscribed.
            let _ = tokio::time::timeout(Duration::from_millis(25), exits.recv()).await;
        }
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        self.terminate();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::{process::Stdio, time::Duration};

    use tokio::io::AsyncReadExt;

    use super::*;

    #[tokio::test]
    async fn abnormal_exit_closes_descendants_in_the_process_group() {
        for exit in ["exit 7", "kill -TERM $$"] {
            let mut command = Command::new("/bin/sh");
            command
                .args(["-c", &format!("sleep 5 & {exit}")])
                .stdout(Stdio::piped())
                .kill_on_drop(true);
            ProcessGroup::configure(&mut command);
            let mut child = command.spawn().unwrap();
            let mut group = ProcessGroup::attach(&child).unwrap();
            let mut stdout = child.stdout.take().unwrap();

            assert!(!group.wait(&mut child).await.unwrap().success());
            assert!(group.0.is_none());
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(2), stdout.read(&mut [0]))
                    .await
                    .expect("descendant still holds the sidecar's stdout")
                    .unwrap(),
                0,
            );
        }
    }
}
