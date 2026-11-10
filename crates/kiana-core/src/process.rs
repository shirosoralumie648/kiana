//! 进程存活与启动时间指纹。
//!
//! `kill(pid, 0)` 只能回答“这个 pid 现在是否存在”，无法区分 pid 复用：旧持有者崩溃后，
//! 新进程可能拿到同一个 pid，让陈旧 claim 被误判为仍然存活。Linux 上读取
//! `/proc/<pid>/stat` 的 starttime（第 22 字段）可以唯一标识一次进程启动；比较
//! `pid + starttime` 是 job/claim 存活判断的可靠做法。
//!
//! 非 Linux 没有 `/proc`：`process_start_time` 返回 `None`，调用方退回 `pid_exists`
//! （macOS/Windows 的语义见各自平台实现）。
//!
//! TS 源：`reference_project/oh-my-pi/packages/coding-agent/src/session/session-storage.ts`
//! 的 lease pid/owner 存活检查；Kiana 的 `cron/store.rs` 原实现已上移到本模块。

/// 读取 `/proc/<pid>/stat` 的 starttime（clock ticks since boot）。
#[cfg(target_os = "linux")]
pub fn process_start_time(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // comm 可能包含空格/括号；以最后一个 ')' 为界，其后从 state（第 3 字段）开始。
    let close = stat.rfind(')')?;
    let fields: Vec<&str> = stat[close + 1..].split_whitespace().collect();
    // fields[0] = state（字段 3），starttime 是字段 22 → 下标 19。
    fields.get(19)?.parse::<u64>().ok()
}

/// 非 Linux 平台没有 `/proc`。
#[cfg(not(target_os = "linux"))]
pub fn process_start_time(_pid: u32) -> Option<u64> {
    None
}

/// pid 是否存在（`kill(pid, 0)`；`EPERM` 表示存在但无权限）。
#[cfg(unix)]
pub fn pid_exists(pid: u32) -> bool {
    if pid == 0 || pid > i32::MAX as u32 {
        return false;
    }
    // SAFETY: `kill` 只读取 pid，不保留指针。
    let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// 非 Unix 平台无法可靠探测，保守返回 true（调用方应优先使用持久化指纹）。
#[cfg(not(unix))]
pub fn pid_exists(_pid: u32) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_process_is_alive_and_has_a_start_time_on_linux() {
        let pid = std::process::id();
        assert!(pid_exists(pid));
        #[cfg(target_os = "linux")]
        assert!(process_start_time(pid).is_some());
    }

    #[test]
    fn invalid_pids_are_not_alive() {
        assert!(!pid_exists(0));
        assert!(!pid_exists(u32::MAX));
    }
}
