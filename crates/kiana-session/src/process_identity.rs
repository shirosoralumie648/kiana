//! Process identity for durable leases and recovery records.

pub(crate) fn current_process_start_token() -> Option<String> {
    process_start_token(std::process::id())
}

fn process_start_token(pid: u32) -> Option<String> {
    kiana_core::process::process_start_time(pid).map(|time| time.to_string())
}

/// A missing token (old metadata or a restricted process probe) leaves a live PID protected.
pub(crate) fn process_is_alive(pid: u32, expected_token: Option<&str>) -> bool {
    pid != 0
        && pid != u32::MAX
        && pid_may_exist(pid)
        && expected_token
            .is_none_or(|expected| process_start_token(pid).is_none_or(|actual| actual == expected))
}

#[cfg(unix)]
fn pid_may_exist(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: A positive PID and signal 0 only query existence and permissions.
    let result = unsafe { libc::kill(pid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[cfg(windows)]
fn pid_may_exist(pid: u32) -> bool {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};

    const SYNCHRONIZE: u32 = 0x0010_0000;
    const ERROR_INVALID_PARAMETER: i32 = 87;
    const WAIT_OBJECT_0: u32 = 0;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> RawHandle;
        fn WaitForSingleObject(handle: RawHandle, milliseconds: u32) -> u32;
    }

    // SAFETY: Arguments are values and success returns a new, non-inheritable handle.
    let handle = unsafe { OpenProcess(SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        return std::io::Error::last_os_error().raw_os_error() != Some(ERROR_INVALID_PARAMETER);
    }
    // SAFETY: OpenProcess returned a valid handle owned by this call.
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    // SAFETY: the process handle remains open through the zero-timeout wait.
    let result = unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) };
    result != WAIT_OBJECT_0
}

#[cfg(not(any(unix, windows)))]
fn pid_may_exist(_pid: u32) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_process_is_live_with_or_without_a_known_token() {
        let pid = std::process::id();
        assert!(process_is_alive(pid, None));
        if let Some(token) = current_process_start_token() {
            assert!(process_is_alive(pid, Some(&token)));
            assert!(!process_is_alive(pid, Some(&format!("{token}0"))));
        } else {
            assert!(process_is_alive(pid, Some("unavailable-fingerprint")));
        }
    }

    #[test]
    fn invalid_pids_are_never_treated_as_active() {
        assert!(!process_is_alive(0, None));
        assert!(!process_is_alive(u32::MAX, None));
    }
}
