//! Process hardening at application entry and at the sandbox launch boundary.

use std::ffi::OsStr;
use std::io;

/// Suppress core dumps, and on Linux disable same-user debugger attachment.
pub fn disable_process_dumping() -> io::Result<()> {
    disable_core_dumps()?;
    #[cfg(target_os = "linux")]
    // SAFETY: PR_SET_DUMPABLE accepts a scalar flag and does not retain pointers.
    if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    #[cfg(target_os = "macos")]
    // SAFETY: PT_DENY_ATTACH applies to the current process and ignores addr and data.
    if unsafe { libc::ptrace(libc::PT_DENY_ATTACH, 0, std::ptr::null_mut(), 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn disable_core_dumps() -> io::Result<()> {
    #[cfg(unix)]
    {
        let limits = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: setrlimit reads this rlimit during the call.
        if unsafe { libc::setrlimit(libc::RLIMIT_CORE, &limits) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Clear dynamic-loader overrides and suppress process dumps at application entry.
///
/// # Safety
///
/// Call before creating threads. No signal handler or foreign code may access
/// the environment concurrently with this call.
#[expect(
    clippy::disallowed_methods,
    reason = "pre-main 安全硬化，必须在创建任何线程前按 R09 清除动态加载器环境变量"
)]
pub unsafe fn pre_main_hardening() -> io::Result<()> {
    for (name, _) in std::env::vars_os() {
        if is_loader_env(&name) {
            // SAFETY: The caller guarantees exclusive access to the environment.
            unsafe { std::env::remove_var(name) };
        }
    }
    disable_process_dumping()
}

fn is_loader_env(name: &OsStr) -> bool {
    let name = name.as_encoded_bytes();
    name.starts_with(b"LD_") || name.starts_with(b"DYLD_") || name.starts_with(b"__XPC_DYLD_")
}

pub(crate) fn is_injection_env(name: &OsStr) -> bool {
    let bytes = name.as_encoded_bytes();
    is_loader_env(name)
        || bytes.starts_with(b"BASH_FUNC_")
        || matches!(
            bytes,
            b"BASH_ENV"
                | b"ENV"
                | b"BASH_XTRACEFD"
                | b"SHELLOPTS"
                | b"BASHOPTS"
                | b"WSL_INTEROP"
                | b"SSH_AUTH_SOCK"
        )
}
