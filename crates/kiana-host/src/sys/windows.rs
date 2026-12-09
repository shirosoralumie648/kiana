//! Windows handle, random-byte, and session-file operations for the host process.

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, PipeWriter};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tokio::signal::windows::{CtrlC, ctrl_c};
use windows_sys::Win32::Foundation::{
    DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_MORE_DATA, HANDLE, HANDLE_FLAG_INHERIT,
    INVALID_HANDLE_VALUE, SetHandleInformation,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ID_INFO, FileIdInfo, GetFileInformationByHandle,
    GetFileInformationByHandleEx,
};
use windows_sys::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_TERMINATE, TerminateProcess,
};

pub(super) const STDIN: STD_HANDLE = STD_INPUT_HANDLE;
pub(super) const STDOUT: STD_HANDLE = STD_OUTPUT_HANDLE;
pub(super) const STDERR: STD_HANDLE = STD_ERROR_HANDLE;

pub(super) fn duplicate(which: STD_HANDLE) -> io::Result<File> {
    // SAFETY: these functions return raw handles without writing Rust memory.
    let (process, handle) = unsafe { (GetCurrentProcess(), GetStdHandle(which)) };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    if handle.is_null() {
        return Err(io::Error::other("standard handle is unavailable"));
    }
    let mut copy = null_mut();
    // SAFETY: the destination is valid, and a successful call returns a new handle.
    if unsafe {
        DuplicateHandle(
            process,
            handle,
            process,
            &mut copy,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the duplicate is valid and its ownership passes to this File.
    Ok(unsafe { File::from_raw_handle(copy) })
}

fn set_handle(which: STD_HANDLE, handle: HANDLE) -> io::Result<()> {
    // SAFETY: a standard handle slot borrows `handle`; its owner outlives that slot.
    if unsafe { SetStdHandle(which, handle) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) struct ConsoleRedirect {
    _null_input: File,
    _writer: PipeWriter,
}

impl ConsoleRedirect {
    pub(super) fn new(writer: PipeWriter) -> io::Result<Self> {
        let null = File::open("NUL")?;
        let replacements = [
            (STDIN, null.as_raw_handle()),
            (STDOUT, writer.as_raw_handle()),
            (STDERR, writer.as_raw_handle()),
        ];
        // SAFETY: this reads the original handles without taking ownership.
        let previous = replacements.map(|(which, _)| unsafe { GetStdHandle(which) });
        for (index, (which, handle)) in replacements.into_iter().enumerate() {
            if let Err(error) = set_handle(which, handle) {
                for ((which, _), handle) in replacements[..index].iter().zip(previous) {
                    let _ = set_handle(*which, handle);
                }
                return Err(error);
            }
        }
        for handle in previous {
            if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
                // SAFETY: clearing the flag cannot invalidate the handle. Console
                // pseudo-handles may reject this; redirected pipe handles support it.
                unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
            }
        }
        Ok(Self {
            _null_input: null,
            _writer: writer,
        })
    }
}

impl Drop for ConsoleRedirect {
    fn drop(&mut self) {
        // Late console records must not reach the original protocol output.
        let _ = set_handle(STDIN, null_mut());
        let _ = set_handle(STDOUT, null_mut());
        let _ = set_handle(STDERR, null_mut());
    }
}

#[link(name = "bcrypt", kind = "raw-dylib")]
unsafe extern "system" {
    #[link_name = "BCryptGenRandom"]
    fn bcrypt_gen_random(algorithm: HANDLE, buffer: *mut u8, size: u32, flags: u32) -> i32;
}

pub(super) fn fill_random(bytes: &mut [u8]) -> io::Result<()> {
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 2;
    let size = u32::try_from(bytes.len()).map_err(io::Error::other)?;
    // SAFETY: the destination can hold `size` bytes; the system-preferred RNG
    // flag requires a null algorithm handle.
    let status = unsafe {
        bcrypt_gen_random(
            null_mut(),
            bytes.as_mut_ptr(),
            size,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err(io::Error::other(format!(
            "BCryptGenRandom failed: 0x{status:08x}"
        )));
    }
    Ok(())
}

pub(crate) fn create_session_file(path: &Path) -> io::Result<()> {
    File::options().write(true).create_new(true).open(path)?;
    Ok(())
}

pub(crate) fn same_file(left: &Path, right: &Path) -> bool {
    file_identity(left)
        .zip(file_identity(right))
        .is_some_and(|(left, right)| left == right)
}

pub(crate) fn workspace_path(canonical: PathBuf) -> PathBuf {
    let Some(Component::Prefix(prefix)) = canonical.components().next() else {
        return canonical;
    };
    let mut wide = canonical.as_os_str().encode_wide().collect::<Vec<_>>();
    match prefix.kind() {
        Prefix::VerbatimDisk(_) => {
            wide.drain(..4);
        }
        Prefix::VerbatimUNC(_, _) => {
            wide.splice(..8, [u16::from(b'\\'); 2]);
        }
        _ => return canonical,
    }
    let ordinary = PathBuf::from(OsString::from_wide(&wide));
    // Retain verbatim paths whose spelling is meaningful to the filesystem,
    // such as names ending in a space. Trust entries use the ordinary spelling
    // when it still resolves to the same canonical path.
    if ordinary.canonicalize().is_ok_and(|path| path == canonical) {
        ordinary
    } else {
        canonical
    }
}

fn file_identity(path: &Path) -> Option<(u64, [u8; 16])> {
    let file = File::options().access_mode(0).open(path).ok()?;
    let mut info = FILE_ID_INFO::default();
    // SAFETY: the file handle is live and the destination matches FileIdInfo.
    let result = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&mut info as *mut FILE_ID_INFO).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if result != 0 {
        return Some((info.VolumeSerialNumber, info.FileId.Identifier));
    }
    // Some filesystems implement only the older file information API.
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: info is valid output storage and the file is still live.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return None;
    }
    let index = (u128::from(info.nFileIndexHigh) << 32) | u128::from(info.nFileIndexLow);
    Some((u64::from(info.dwVolumeSerialNumber), index.to_le_bytes()))
}

pub(crate) struct ShutdownSignals(CtrlC);

impl ShutdownSignals {
    pub(crate) fn install() -> io::Result<Self> {
        ctrl_c().map(Self)
    }

    pub(crate) async fn recv(&mut self) -> io::Result<u8> {
        self.0
            .recv()
            .await
            .map(|()| 130)
            .ok_or_else(|| io::Error::other("Ctrl+C receiver closed"))
    }
}

// The host joins the job so its children are assigned atomically at creation.
// Keep the sole handle until the OS exits the host. Closing it during graceful
// shutdown would terminate the host itself before it could return its exit code.
static HOST_JOB: Mutex<Option<OwnedHandle>> = Mutex::new(None);

pub(crate) struct ProcessGroup {
    reaped: bool,
}

impl ProcessGroup {
    pub(crate) fn isolate() -> io::Result<Self> {
        let mut job = HOST_JOB.lock().unwrap_or_else(|error| error.into_inner());
        if job.is_none() {
            *job = Some(create_job()?);
        }
        Ok(Self { reaped: false })
    }

    pub(crate) fn reap(&mut self) {
        if std::mem::replace(&mut self.reaped, true) {
            return;
        }
        let job = HOST_JOB.lock().unwrap_or_else(|error| error.into_inner());
        let Some(job) = &*job else {
            return;
        };
        // SAFETY: this retrieves only the host's own PID.
        let host = unsafe { GetCurrentProcessId() };
        let deadline = Instant::now() + Duration::from_millis(250);
        while let Ok(pids) = job_processes(job) {
            let mut children = pids.into_iter().filter(|&pid| pid != host).peekable();
            if children.peek().is_none() {
                break;
            }
            for child in children {
                terminate_member(job, child);
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        self.reap();
    }
}

fn create_job() -> io::Result<OwnedHandle> {
    // SAFETY: the unnamed job has default security and is not inheritable.
    let raw = unsafe { CreateJobObjectW(null(), null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the job handle is valid and ownership transfers here.
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: the job and the correctly sized limit information are valid.
    if unsafe {
        SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: GetCurrentProcess returns a valid pseudo-handle for the running host.
    if unsafe { AssignProcessToJobObject(raw, GetCurrentProcess()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

fn job_processes(job: &OwnedHandle) -> io::Result<Vec<u32>> {
    let header = std::mem::offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList)
        / std::mem::size_of::<usize>();
    let mut buffer = vec![0_usize; header + 16];
    loop {
        let bytes =
            u32::try_from(std::mem::size_of_val(buffer.as_slice())).map_err(io::Error::other)?;
        let list = buffer
            .as_mut_ptr()
            .cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
        // SAFETY: the aligned buffer is valid storage for the header and trailing PID slots.
        let result = unsafe {
            QueryInformationJobObject(
                job.as_raw_handle(),
                JobObjectBasicProcessIdList,
                list.cast(),
                bytes,
                null_mut(),
            )
        };
        if result != 0 {
            // SAFETY: a successful query populated the header.
            let count = unsafe { (*list).NumberOfProcessIdsInList } as usize;
            buffer.truncate(header + count);
            return Ok(buffer[header..]
                .iter()
                .filter_map(|&pid| u32::try_from(pid).ok())
                .collect());
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_MORE_DATA as i32) {
            return Err(error);
        }
        buffer.resize(buffer.len() * 2, 0);
    }
}

fn terminate_member(job: &OwnedHandle, pid: u32) {
    // SAFETY: OpenProcess returns an owned handle or null.
    let raw = unsafe {
        OpenProcess(
            PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        )
    };
    if raw.is_null() {
        return;
    }
    // SAFETY: the successful OpenProcess call transferred ownership of raw.
    let process = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut member = 0;
    // SAFETY: both handles and the destination flag are valid. Confirm membership
    // before terminating so a reused PID cannot refer to an unrelated process.
    unsafe {
        if IsProcessInJob(process.as_raw_handle(), job.as_raw_handle(), &mut member) != 0
            && member != 0
        {
            TerminateProcess(process.as_raw_handle(), 137);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn ordinary_workspace_path_round_trips_to_the_same_directory() {
        let dir = tempfile::tempdir().unwrap();
        let canonical = dir.path().canonicalize().unwrap();
        let path = workspace_path(canonical.clone());
        assert!(matches!(
            path.components().next(),
            Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::UNC(_, _))
        ));
        assert_eq!(path.canonicalize().unwrap(), canonical);
    }

    #[test]
    fn isolated_job_reaps_members_and_preserves_the_host_exit() {
        const PROBE: &str = "KIANA_TEST_HOST_WINDOWS_JOB";
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args([
            "--exact",
            "sys::windows::tests::isolated_job_reaps_members_and_preserves_the_host_exit",
        ]);
        match std::env::var(PROBE).as_deref() {
            Ok("member") => std::thread::sleep(Duration::from_secs(10)),
            Ok("host") => {
                let mut group = ProcessGroup::isolate().unwrap();
                let mut child = command.env(PROBE, "member").spawn().unwrap();
                assert!(child.try_wait().unwrap().is_none());
                group.reap();
                let deadline = Instant::now() + Duration::from_secs(2);
                loop {
                    if let Some(status) = child.try_wait().unwrap() {
                        assert_eq!(status.code(), Some(137));
                        break;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "Windows job member survived cleanup"
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            _ => {
                let output = command.env(PROBE, "host").output().unwrap();
                assert!(output.status.success(), "{output:?}");
            }
        }
    }
}
