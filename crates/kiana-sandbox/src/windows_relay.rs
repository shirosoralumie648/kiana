//! Windows process supervision with kernel-owned process and job handles.

use std::io;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::ptr;

use windows_sys::Win32::Foundation::{
    ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, GetExitCodeProcess, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME,
    WaitForSingleObject,
};

use crate::{ExecutionStatus, RelayedChild, SandboxError, SpawnOptions, spawn};

pub(crate) struct WindowsRelay {
    process: OwnedHandle,
    _job: OwnedHandle,
}

impl WindowsRelay {
    pub(crate) fn outcome(&self) -> ExecutionStatus {
        match self.exit_code() {
            Ok(Some(code)) => ExecutionStatus::ConfirmedExit { code, signal: None },
            Ok(None) => ExecutionStatus::Unconfirmed {
                reason: "the supervised Windows command is still running".to_owned(),
            },
            Err(error) => ExecutionStatus::Unconfirmed {
                reason: format!("could not read the supervised Windows command status: {error}"),
            },
        }
    }

    fn exit_code(&self) -> io::Result<Option<i32>> {
        let handle = self.process.as_raw_handle();
        let mut code = 0;
        // SAFETY: The process handle remains open; GetExitCodeProcess writes one DWORD.
        unsafe {
            match WaitForSingleObject(handle, 0) {
                WAIT_TIMEOUT => Ok(None),
                WAIT_OBJECT_0 if GetExitCodeProcess(handle, &mut code) != 0 => {
                    Ok(Some(i32::from_ne_bytes(code.to_ne_bytes())))
                }
                _ => Err(io::Error::last_os_error()),
            }
        }
    }
}

pub(crate) fn spawn_relayed(
    program: &str,
    args: &[String],
    options: &SpawnOptions,
) -> Result<RelayedChild, SandboxError> {
    let job = create_job().map_err(relay_error)?;
    let mut command = spawn::configured_command(program, args, options)?;
    command
        .creation_flags(spawn::windows_creation_flags(options) | CREATE_SUSPENDED)
        .kill_on_drop(true);
    let mut child = command.spawn().map_err(SandboxError::Spawn)?;
    match attach_and_resume(&child, &job) {
        Ok(process) => Ok(RelayedChild::new(
            child,
            WindowsRelay { process, _job: job },
        )),
        Err(error) => {
            // The primary thread never ran on this path. Kill the process even
            // when assignment failed and closing the job cannot reach it.
            let _ = child.start_kill();
            Err(relay_error(error))
        }
    }
}

fn create_job() -> io::Result<OwnedHandle> {
    // SAFETY: A null security descriptor and name create a private non-inheritable job.
    let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    if job.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateJobObjectW returned a valid owned job handle.
    let job = unsafe { OwnedHandle::from_raw_handle(job) };
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: The pointer and length describe the initialized structure for this class.
    let applied = unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            ptr::from_ref(&info).cast(),
            std::mem::size_of_val(&info) as u32,
        )
    };
    if applied == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

fn attach_and_resume(child: &tokio::process::Child, job: &OwnedHandle) -> io::Result<OwnedHandle> {
    let pid = child.id().ok_or_else(|| io::Error::other("missing pid"))?;
    let raw = child
        .raw_handle()
        .ok_or_else(|| io::Error::other("missing process handle"))?;
    // SAFETY: Tokio retains the handle for the lifetime of this borrow. Clone
    // it so status is available after Tokio reaps and releases its own handle.
    let process = unsafe { BorrowedHandle::borrow_raw(raw) }.try_clone_to_owned()?;
    // SAFETY: Both handles are alive and the process is still suspended.
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), raw) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let thread_id = primary_thread_id(pid)?;
    // SAFETY: OpenThread returns a new, non-inheritable handle to the suspended thread.
    let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, thread_id) };
    if thread.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful OpenThread returned a handle owned by this call.
    let thread = unsafe { OwnedHandle::from_raw_handle(thread) };
    // SAFETY: the live handle refers to the newly launched, suspended thread.
    if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
        return Err(io::Error::last_os_error());
    }
    Ok(process)
}

fn primary_thread_id(pid: u32) -> io::Result<u32> {
    // SAFETY: A thread-only snapshot does not dereference a pointer.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: The successful snapshot call transferred ownership of the handle.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry = THREADENTRY32 {
        dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    // SAFETY: entry points to a THREADENTRY32 with the requested size initialized.
    let mut found = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) };
    while found != 0 {
        if entry.th32OwnerProcessID == pid {
            return Ok(entry.th32ThreadID);
        }
        entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        // SAFETY: Same layout and lifetime as Thread32First above.
        found = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) };
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
        return Err(io::Error::other("suspended command thread was not found"));
    }
    Err(error)
}

fn relay_error(error: io::Error) -> SandboxError {
    SandboxError::Relay(format!("could not set up Windows job supervision: {error}"))
}
