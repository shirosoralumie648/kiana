use super::{environment::child_environment, quote_argument};
use serde_json::{Map, Value};
use std::io::{self, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::Foundation::{HANDLE, NTSTATUS, RtlNtStatusToDosError};
use windows_sys::Win32::System::Console::{
    CTRL_BREAK_EVENT, GenerateConsoleCtrlEvent, GetConsoleCP,
};
use windows_sys::Win32::System::IO::CancelSynchronousIo;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_SUSPENDED,
};

#[link(name = "ntdll")]
unsafe extern "system" {
    // std::process::Child exposes the process handle, while its primary thread handle is private.
    fn NtResumeProcess(process: HANDLE) -> NTSTATUS;
}

/// A pipe a reader thread reads with blocking calls; `interrupt_reader` cancels a blocked read.
///
/// Windows 版只要求 `io::Read`（没有 `AsRawFd`），因为读线程不做 `poll`，而是阻塞在 `read`
/// 上，靠 `CancelSynchronousIo` 打断。
pub trait Pipe: io::Read {}
impl<T: io::Read> Pipe for T {}

/// Read `pipe` until it ends, `on_data` returns false, or `stop` is set; the pipe closes when this returns.
///
/// 与 Unix 不同，这里没有 `poll`：每轮先检查 `stop`，然后阻塞读最多 64 KiB。因此 `stop` 只在
/// 两次读之间生效，命令收尾时必须由 `interrupt_reader` 打断正在阻塞的 `ReadFile`。读到 EOF
/// （`Ok(0)`）、任何读错误或 `on_data` 返回 false 都结束；`pipe` 按值传入，函数返回即关闭。
pub fn read_pipe(mut pipe: impl Pipe, stop: &AtomicBool, mut on_data: impl FnMut(&[u8]) -> bool) {
    let mut buffer = vec![0u8; 64 * 1024];
    while !stop.load(Ordering::SeqCst) {
        match pipe.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(read) => {
                if !on_data(&buffer[..read]) {
                    return;
                }
            }
        }
    }
}

/// Cancel a reader blocked in `ReadFile`, so it sees `stop` and closes its pipe.
///
/// 对目标线程调用 `CancelSynchronousIo`：若它正阻塞在 `ReadFile`（`Read` 的实现），该调用
/// 返回错误，`read_pipe` 随即退出；没有挂起 I/O 时调用无副作用。`JoinHandle` 在 join 前
/// 一直持有线程句柄，所以对已结束但尚未 join 的线程调用也是安全的（前提见 SAFETY 注释）。
fn interrupt_reader(reader: &std::thread::JoinHandle<()>) {
    // SAFETY: the handle of a live or finished thread; cancelling no pending I/O is harmless.
    unsafe {
        CancelSynchronousIo(reader.as_raw_handle() as _);
    }
}

/// Join after the caller has set the stop flag and disconnected message queues.
pub fn join_pipe_thread(thread: std::thread::JoinHandle<()>) {
    while !thread.is_finished() {
        // A thread can enter ReadFile or WriteFile after the first cancellation attempt.
        interrupt_reader(&thread);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let _ = thread.join();
}

pub fn write_stdin(stdin: &mut ChildStdin, bytes: &[u8], stop: &AtomicBool) -> io::Result<()> {
    if !stop.load(Ordering::Relaxed) {
        stdin.write_all(bytes)?;
    }
    Ok(())
}

/// Arguments quoted as libuv quotes them and Node's environment.
///
/// 参数必须先用 `quote_argument` 转义，因为 `raw_arg` 会原样拼进命令行；`env_clear` 后只
/// 写入 `child_environment` 的结果，避免继承多余变量。
pub fn configure(
    command: &mut Command,
    args: &[String],
    env: &Map<String, Value>,
    inherit_env: bool,
) {
    for argument in args {
        command.raw_arg(quote_argument(argument));
    }
    command.env_clear();
    for (key, value) in child_environment(env, inherit_env) {
        command.env(key, value);
    }
}

/// One non-inheritable Job Object owns one command or pseudoconsole process tree.
#[derive(Debug)]
pub struct Job(OwnedHandle);

impl Job {
    pub fn new() -> io::Result<Self> {
        // SAFETY: null pointers request an unnamed, non-inheritable job.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: CreateJobObjectW returned a new owned handle.
        let job = Self(unsafe { OwnedHandle::from_raw_handle(handle) });
        let mut information = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        information.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the handle and the initialized, correctly sized input struct remain live.
        let configured = unsafe {
            SetInformationJobObject(
                job.handle(),
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&information).cast(),
                std::mem::size_of_val(&information) as u32,
            )
        };
        if configured == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    pub fn handle(&self) -> HANDLE {
        self.0.as_raw_handle()
    }

    fn attach(&self, child: &Child) -> io::Result<()> {
        // SAFETY: both handles are live through this call, and the child is still suspended.
        if unsafe { AssignProcessToJobObject(self.handle(), child.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn terminate(&self) -> io::Result<()> {
        // SAFETY: the job is still owned by self.
        if unsafe { TerminateJobObject(self.handle(), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// A targeted console break is the closest Windows counterpart to a catchable signal.
    pub fn interrupt_console(&self, pid: u32) -> io::Result<()> {
        // SAFETY: pid identifies our child group. A zero group would broadcast to the console.
        if pid != 0 && unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, pid) } != 0 {
            Ok(())
        } else {
            Err(crate::sys::synthetic("ENOTSUP"))
        }
    }
}

/// Assign suspended exec children before any user code can run or create descendants.
pub fn spawn(command: &mut Command) -> io::Result<(Child, Job)> {
    let job = Job::new()?;
    // SAFETY: GetConsoleCP has no arguments or memory requirements.
    let console_flags = if unsafe { GetConsoleCP() } == 0 {
        CREATE_NO_WINDOW
    } else {
        CREATE_NEW_PROCESS_GROUP
    };
    let mut child = command
        .creation_flags(console_flags | CREATE_SUSPENDED)
        .spawn()?;
    let resumed = job.attach(&child).and_then(|()| {
        // SAFETY: Child retains the process handle and its primary thread is suspended.
        let status = unsafe { NtResumeProcess(child.as_raw_handle()) };
        if status < 0 {
            // SAFETY: RtlNtStatusToDosError accepts arbitrary NTSTATUS values.
            return Err(io::Error::from_raw_os_error(
                unsafe { RtlNtStatusToDosError(status) } as i32,
            ));
        }
        Ok(())
    });
    if let Err(error) = resumed {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok((child, job))
}

/// Exit codes are unsigned 32-bit values on Windows (an access violation is 3221225477).
///
/// `ExitStatus::code()` 给出的是 i32，这里按 `u32` 重新解释，才能得到 Node 看到的无符号
/// 数值（例如访问冲突 `0xC0000005` → 3221225477）。`code()` 为 `None` 的分支只是防御性
/// 兜底，返回 1。
pub fn exit_code(status: ExitStatus) -> i64 {
    i64::from(status.code().unwrap_or(1) as u32)
}
