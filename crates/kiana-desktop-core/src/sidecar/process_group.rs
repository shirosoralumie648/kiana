//! OS-specific sidecar shutdown and descendant cleanup using process groups or Job Objects.

use std::{io, process::ExitStatus};

use tokio::process::{Child, Command};

#[cfg(unix)]
pub(super) struct ProcessGroup(Option<i32>);

#[cfg(unix)]
impl ProcessGroup {
    pub(super) fn configure(command: &mut Command) {
        command.process_group(0);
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
    pub(super) async fn wait(&mut self, child: &mut Child) -> io::Result<ExitStatus> {
        let status = child.wait().await?;
        // The child has been reaped. Its numeric PID may now identify an unrelated group.
        #[cfg(unix)]
        {
            self.0 = None;
        }
        Ok(status)
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        self.terminate();
    }
}
