//! 在空闲等待窗口里测量 Kiana 进程本身的单核 CPU 百分比。
//!
//! 用进程累计 CPU 时间（Unix 上是 `getrusage` 的用户态加内核态）除以墙钟时间。
//! 不支持的平台返回 `None`，`/status` 显示 `n/a`，检查器显示 `暂无数据`。

use std::time::{Duration, Instant};

/// 太短的窗口容易被瞬时调度噪声放大，不记录。
pub(crate) const MIN_IDLE_WINDOW: Duration = Duration::from_secs(1);

/// 进程到目前为止累计消耗的 CPU 秒数。
pub(crate) fn process_cpu_seconds() -> Option<f64> {
    #[cfg(unix)]
    {
        // SAFETY: rusage 的时间和计数字段均允许零值，只有 getrusage 成功后才读取。
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        // SAFETY: `getrusage` 只写入调用方提供的结构体。
        if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 {
            return None;
        }
        let user = usage.ru_utime.tv_sec as f64 + usage.ru_utime.tv_usec as f64 / 1_000_000.0;
        let system = usage.ru_stime.tv_sec as f64 + usage.ru_stime.tv_usec as f64 / 1_000_000.0;
        Some(user + system)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// 单核 CPU 百分比；墙钟时间非正或数值无效时返回 `None`。
pub(crate) fn cpu_percent(cpu_seconds: f64, wall_seconds: f64) -> Option<f64> {
    (wall_seconds > 0.0 && cpu_seconds.is_finite() && wall_seconds.is_finite())
        .then(|| cpu_seconds / wall_seconds * 100.0)
}

/// 记录空闲窗口起点的 CPU 时间，窗口结束时算出百分比。
#[derive(Debug, Clone, Copy)]
pub(crate) struct IdleCpuSampler {
    started: Instant,
    cpu_start: Option<f64>,
}

impl IdleCpuSampler {
    pub(crate) fn start() -> Self {
        Self {
            started: Instant::now(),
            cpu_start: process_cpu_seconds(),
        }
    }

    pub(crate) fn finish(&self) -> Option<f64> {
        let cpu_start = self.cpu_start?;
        let cpu_end = process_cpu_seconds()?;
        cpu_percent(cpu_end - cpu_start, self.started.elapsed().as_secs_f64())
    }

    /// 窗口至少持续 `minimum` 才计算，否则丢弃这次采样。
    pub(crate) fn finish_after(&self, minimum: Duration) -> Option<f64> {
        (self.started.elapsed() >= minimum)
            .then(|| self.finish())
            .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_percent_scales_to_single_core() {
        assert_eq!(cpu_percent(0.05, 2.0), Some(2.5));
        assert_eq!(cpu_percent(2.0, 1.0), Some(200.0));
        assert_eq!(cpu_percent(0.0, 1.0), Some(0.0));
    }

    #[test]
    fn cpu_percent_rejects_empty_or_invalid_windows() {
        assert_eq!(cpu_percent(0.01, 0.0), None);
        assert_eq!(cpu_percent(0.01, -1.0), None);
        assert_eq!(cpu_percent(f64::NAN, 1.0), None);
        assert_eq!(cpu_percent(0.01, f64::INFINITY), None);
    }

    #[test]
    fn finish_after_requires_a_long_enough_window() {
        let sampler = IdleCpuSampler::start();
        assert_eq!(sampler.finish_after(Duration::from_secs(60)), None);
    }

    #[cfg(unix)]
    #[test]
    fn sampler_reports_a_percentage_for_a_real_window() {
        let sampler = IdleCpuSampler::start();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let percent = sampler.finish().expect("unix CPU time should be available");
        assert!(percent >= 0.0 && percent.is_finite());
    }
}
