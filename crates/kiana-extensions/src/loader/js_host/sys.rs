// 平台查询与小工具。全部同步、可能阻塞（读 `/proc`、读文件系统），在 JS 调用栈里直接执行。
// 约定：只读查询失败一律降级为默认值（`0`/`"unknown"`/空串/"localhost"），不抛错；写
// stdout/stderr 的错误被忽略。本模块唯一的 unsafe 是 `os_release` 里的 `uname` 块，
// 安全前提见该函数内注释。

use std::io::Write as _;
use std::time::Instant;

use base64::Engine as _;

/// `os.homedir()`：Unix 读 `HOME`，Windows 读 `USERPROFILE` 再退 `HOMEDRIVE`+`HOMEPATH`，
/// 都取不到时返回当前目录，再失败返回 `/`。空字符串视为未设置。
pub fn home_dir() -> String {
    #[cfg(unix)]
    {
        if let Ok(home) = std::env::var("HOME")
            && !home.is_empty()
        {
            return home;
        }
    }
    #[cfg(windows)]
    {
        if let Ok(home) = std::env::var("USERPROFILE")
            && !home.is_empty()
        {
            return home;
        }
        if let (Ok(drive), Ok(path)) = (std::env::var("HOMEDRIVE"), std::env::var("HOMEPATH")) {
            return format!("{drive}{path}");
        }
    }
    std::env::current_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "/".to_owned())
}

/// `os.hostname()`：Unix 优先读 `/proc/sys/kernel/hostname`，再退环境变量
/// `HOSTNAME`/`COMPUTERNAME`，最后返回 `"localhost"`。
pub fn hostname() -> String {
    #[cfg(unix)]
    {
        if let Ok(mut host) = std::fs::read_to_string("/proc/sys/kernel/hostname") {
            let trimmed = host.trim_end().to_owned();
            if !trimmed.is_empty() {
                return trimmed;
            }
            host.clear();
        }
    }
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "localhost".to_owned())
}

/// `os.release()`：Unix 优先读 `/proc/sys/kernel/osrelease`，读不到时用 `uname(2)`；
/// 非 Unix 平台返回空串。
pub fn os_release() -> String {
    #[cfg(unix)]
    {
        if let Ok(mut release) = std::fs::read_to_string("/proc/sys/kernel/osrelease") {
            let trimmed = release.trim_end().to_owned();
            if !trimmed.is_empty() {
                return trimmed;
            }
            release.clear();
        }
        // SAFETY: `utsname` 是纯 POD 的 C 结构体，全零是合法初值；成功返回时 `uname`
        // 会填写它的全部字段。
        let mut uts: libc::utsname = unsafe { std::mem::zeroed() };
        // SAFETY: `uname` fills the caller-provided struct.
        if unsafe { libc::uname(&mut uts) } == 0 {
            // SAFETY: `uts.release` 是 `uname` 填好的 NUL 结尾 C 字符串，`uts` 在本作用域
            // 仍然存活，`CStr` 不越过它。
            let release = unsafe { std::ffi::CStr::from_ptr(uts.release.as_ptr()) };
            return release.to_string_lossy().into_owned();
        }
    }
    String::new()
}

/// `os.freemem()`：Linux 用 `/proc/meminfo` 的 `MemAvailable`，其它平台 0。
pub fn free_memory() -> f64 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(meminfo) = std::fs::read_to_string("/proc/meminfo") {
            for line in meminfo.lines() {
                if let Some(rest) = line.strip_prefix("MemAvailable:")
                    && let Some(value) = rest.split_whitespace().next()
                    && let Ok(kib) = value.parse::<f64>()
                {
                    return kib * 1024.0;
                }
            }
        }
    }
    0.0
}

/// `os.cpus()[i].model`：Linux 读 `/proc/cpuinfo`，其它平台 `"unknown"`。
pub fn cpu_model() -> String {
    #[cfg(target_os = "linux")]
    {
        if let Ok(cpuinfo) = std::fs::read_to_string("/proc/cpuinfo") {
            for line in cpuinfo.lines() {
                if let Some((key, value)) = line.split_once(':')
                    && key.trim() == "model name"
                {
                    return value.trim().to_owned();
                }
            }
        }
    }
    "unknown".to_owned()
}

/// `os.cpus().length`：`available_parallelism` 失败时按 1 个 CPU 返回。
pub fn cpu_count() -> f64 {
    std::thread::available_parallelism()
        .map(|count| count.get() as f64)
        .unwrap_or(1.0)
}

/// `os.totalmem()`：Linux 读 `/proc/meminfo` 的 `MemTotal`（kB 换算成字节），其它平台 0。
pub fn total_memory() -> f64 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(meminfo) = std::fs::read_to_string("/proc/meminfo") {
            for line in meminfo.lines() {
                if let Some(rest) = line.strip_prefix("MemTotal:")
                    && let Some(value) = rest.split_whitespace().next()
                    && let Ok(kib) = value.parse::<f64>()
                {
                    return kib * 1024.0;
                }
            }
        }
    }
    0.0
}

/// Routes extension stream writes into diagnostics and preserves protocol stdout.
pub fn write_fd(fd: i32, text: &str) {
    tracing::debug!(target: "kiana_extensions::output", fd, extension_output = ?text);
}

/// `console.*`：TUI 模式下全部走 stderr（设计 §7.4 第 8 条）。
///
/// `level` 参数当前没有参与输出（函数末尾 `let _ = level`）；写 stderr 的错误同样被忽略。
pub fn write_log(level: &str, text: &str) {
    let mut stderr = std::io::stderr();
    let _ = writeln!(stderr, "{text}");
    let _ = stderr.flush();
    let _ = level;
}

/// 单调时钟毫秒（`performance.now()`）。
///
/// 基准是进程内**首次调用**时创建的 `Instant`（`OnceLock`），所以返回值从接近 0 开始；
/// 它不是 Unix 时间，也不能跨进程比较。
pub fn monotonic_ms() -> f64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let start = START.get_or_init(Instant::now);
    start.elapsed().as_secs_f64() * 1000.0
}

/// `node:zlib` 的同步后端：`gunzip`/`gzip`/`inflate`/`deflate`/`inflate-raw`/
/// `deflate-raw`/`base64`。
///
/// 压缩错误以 `String` 返回（调用点把它转成 JS 异常，文案是 flate2 的英文描述）。
/// `base64` 是解码操作：输入字节先按 UTF-8 解释（非 UTF-8 会变成空串，于是得到空 `Vec`），
/// 合法 UTF-8 但不是合法 base64 时返回解码错误字符串。
pub fn zlib_op(operation: &str, input: &[u8], max_bytes: u64) -> Result<Vec<u8>, String> {
    fn decompressed(mut decoder: impl std::io::Read, limit: u64) -> Result<Vec<u8>, String> {
        use std::io::Read as _;
        let mut output = Vec::new();
        decoder
            .by_ref()
            .take(limit)
            .read_to_end(&mut output)
            .map_err(|error| error.to_string())?;
        if decoder.read(&mut [0]).map_err(|error| error.to_string())? != 0 {
            return Err(format!("decompressed output exceeds {limit} bytes"));
        }
        Ok(output)
    }
    match operation {
        "gunzip" => decompressed(flate2::read::GzDecoder::new(input), max_bytes),
        "gzip" => {
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            encoder
                .write_all(input)
                .map_err(|error| error.to_string())?;
            encoder.finish().map_err(|error| error.to_string())
        }
        "inflate" => decompressed(flate2::read::ZlibDecoder::new(input), max_bytes),
        "deflate" => {
            let mut encoder =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            encoder
                .write_all(input)
                .map_err(|error| error.to_string())?;
            encoder.finish().map_err(|error| error.to_string())
        }
        "inflate-raw" => decompressed(flate2::read::DeflateDecoder::new(input), max_bytes),
        "deflate-raw" => {
            let mut encoder =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            encoder
                .write_all(input)
                .map_err(|error| error.to_string())?;
            encoder.finish().map_err(|error| error.to_string())
        }
        "base64" => Ok(base64::engine::general_purpose::STANDARD
            .decode(std::str::from_utf8(input).unwrap_or_default())
            .map_err(|error| error.to_string())?),
        other => Err(format!("unknown zlib operation: {other}")),
    }
}
