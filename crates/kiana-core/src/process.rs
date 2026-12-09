//! 进程存活与启动时间指纹。在同一平台比较 PID 与启动指纹可以检测 PID 复用。

/// 读取进程启动时间（自系统启动起的时钟节拍数）。
#[cfg(target_os = "linux")]
pub fn process_start_time(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // 进程名可能含有空格和括号。最后一个右括号之后从第 3 个字段开始。
    let (_, fields) = stat.rsplit_once(')')?;
    fields.split_whitespace().nth(19)?.parse().ok()
}

/// 读取进程启动时间（自 Unix 纪元起的微秒数）。
#[cfg(target_os = "macos")]
pub fn process_start_time(pid: u32) -> Option<u64> {
    use std::mem::{MaybeUninit, size_of};

    let pid = i32::try_from(pid).ok().filter(|&pid| pid > 0)?;
    let mut info = MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: the buffer is valid for exactly the number of bytes passed to proc_pidinfo.
    let read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if read != size {
        return None;
    }
    // SAFETY: proc_pidinfo reported writing the complete proc_bsdinfo structure.
    let info = unsafe { info.assume_init() };
    info.pbi_start_tvsec
        .checked_mul(1_000_000)?
        .checked_add(info.pbi_start_tvusec)
}

/// Windows 启动指纹为 FILETIME（从 1601-01-01 UTC 起的 100 纳秒节拍数）。
#[cfg(windows)]
pub use windows::{pid_exists, process_start_time};

/// 查询进程是否存在。进程存在但当前用户无权发信号时仍返回 true。
#[cfg(unix)]
pub fn pid_exists(pid: u32) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    if pid == 0 {
        return false;
    }
    // SAFETY: pid is positive and signal 0 only queries the process.
    let result = unsafe { libc::kill(pid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn process_start_time(_pid: u32) -> Option<u64> {
    None
}

#[cfg(not(any(unix, windows)))]
pub fn pid_exists(pid: u32) -> bool {
    pid == std::process::id()
}

#[cfg(windows)]
mod windows {
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const WAIT_TIMEOUT: u32 = 258;
    const ERROR_ACCESS_DENIED: i32 = 5;

    #[derive(Clone, Copy, Default)]
    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    // Bind the Kernel32 functions used here without introducing a dependency or lockfile change.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> RawHandle;
        fn WaitForSingleObject(handle: RawHandle, milliseconds: u32) -> u32;
        fn GetProcessTimes(
            handle: RawHandle,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
    }

    fn open_process(pid: u32, access: u32) -> io::Result<OwnedHandle> {
        if pid == 0 || pid == u32::MAX {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // SAFETY: these are value arguments and the returned handle is owned by this call.
        let handle = unsafe { OpenProcess(access, 0, pid) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: OpenProcess succeeded and returned a new, non-inherited handle.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }

    fn is_running(handle: &OwnedHandle) -> bool {
        // SAFETY: the owned process handle stays open through the nonblocking wait.
        unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }

    /// 查询进程是否存在，访问受保护的进程被拒绝时仍视其为存在。
    pub fn pid_exists(pid: u32) -> bool {
        match open_process(pid, SYNCHRONIZE) {
            Ok(handle) => is_running(&handle),
            Err(error) => error.raw_os_error() == Some(ERROR_ACCESS_DENIED),
        }
    }

    /// 读取仍在运行的进程的 Windows FILETIME 启动指纹。
    pub fn process_start_time(pid: u32) -> Option<u64> {
        let handle = open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE).ok()?;
        let [mut creation, mut exit, mut kernel, mut user] = [FileTime::default(); 4];
        // SAFETY: the handle and the four distinct writable FILETIME buffers are valid.
        let success = unsafe {
            GetProcessTimes(
                handle.as_raw_handle(),
                &mut creation,
                &mut exit,
                &mut kernel,
                &mut user,
            )
        };
        (success != 0 && is_running(&handle))
            .then_some((u64::from(creation.high) << 32) | u64::from(creation.low))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_process_is_alive_and_has_a_stable_start_time() {
        let pid = std::process::id();
        assert!(pid_exists(pid));
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        {
            let start_time = process_start_time(pid).expect("current process start time");
            assert_eq!(process_start_time(pid), Some(start_time));
        }
    }

    #[test]
    fn invalid_pids_are_not_alive() {
        for pid in [0, u32::MAX] {
            assert!(!pid_exists(pid));
            assert_eq!(process_start_time(pid), None);
        }
    }
}
