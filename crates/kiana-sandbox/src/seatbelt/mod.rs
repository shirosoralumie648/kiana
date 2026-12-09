//! 生成 macOS Seatbelt 策略与 `sandbox-exec` 参数，并探测固定的系统可执行文件。
//!
//! 策略生成与命令包装只读取调用方提供的策略和选项，因此也能在 Linux 上验证。

mod args;
mod profile;
#[cfg(target_os = "macos")]
mod scratch;

pub(crate) use args::build_command_with_scratch;
pub use args::{SEATBELT_EXECUTABLE, build_command, probe_seatbelt, probe_seatbelt_at};
pub use profile::{
    SeatbeltProfile, SeatbeltProfileError, SeatbeltProfileOptions, build_profile,
    normalize_seatbelt_path,
};
#[cfg(target_os = "macos")]
pub(crate) use scratch::{SessionScratch, set_scratch_environment};

#[cfg(test)]
mod tests;
