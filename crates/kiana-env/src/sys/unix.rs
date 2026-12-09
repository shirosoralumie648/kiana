//! `sys/unix.rs`：Linux、macOS 与 Android 的平台层。
//!
//! TS 源：packages/env/daemon/src/sys/unix.rs（原 daemon 本身就是 Rust；逐字移植）。
//! 覆盖：`pre_exec` 设置（`setsid` / 信号屏蔽）、进程组与 `kill(-pgid)`、pty、`/proc` 读取、`stat` 语义。
//! Linux, macOS and Android.
//!
//! 注：上方覆盖列表中的 `pty` 与 `/proc` 读取，在本仓库里位于 `pty.rs` 的 `unix` 子模块
//! （见其中的 `set_size`/`foreground`/`process_name`）；本文件只保留 `sys` 层被
//! `fs`/`exec`/`watch`/`main` 共用的部分。
//!
//! # 为什么单独成文件
//! Linux、macOS、Android 共享 POSIX/libc，平台差异集中在 errno 编号与少量 API（`/proc`、
//! Termux 路径）上；把这些差异隔离在这里，上层不必为它们单独写 `#[cfg]`。errno 一律用
//! `libc::` 常量而不是硬编码数字，因为同一错误在不同 Unix 上的编号并不相同。
//!
//! # 进程与并发模型
//! - `configure` 在 `pre_exec`（fork 之后、exec 之前）里调用 `setsid()`，子进程因此成为新会话
//!   与新进程组的组长，进程组 id 等于 pid；`kill_tree` 用 `kill(-pid, SIGKILL)` 一次杀掉整组。
//! - `read_pipe` 在读线程里把 fd 设为非阻塞并每 100ms `poll` 一次，所以 `stop` 标志最多延迟
//!   约一个轮询周期生效。
//! - 所有 `fcntl`/`poll`/`kill`/signal 调用都直接走 `libc`，每个 `unsafe` 块都注明了前提。
//!
//! # 调用方
//! `fs.rs`（打开、定位读、目录、时间与 inode）、`exec.rs`（shell、环境、管道、进程组与退出码）、
//! `pty.rs`（`path_exists`、`exit_code`）、`watch.rs`（`path_identity`/`mtime`/`PATH_SEPARATOR`）、
//! `main.rs`（`tmpdir`/`home`/`cwd` 等 `hello` 数据与 `opendir`）。
//!
//! # 注意事项
//! - 这里只实现守护进程用到的子集，不追求覆盖 libuv 的全部行为；
//! - `open_reader` 的 `O_NONBLOCK` 主要用于让 FIFO 打开不阻塞；普通文件的定位读本身是同步的；
//! - 路径一律以 UTF-8 `String` 传递，非 UTF-8 文件名只在 `raw_name` 里以原始字节出现。

use super::{OpenMode, ShellConfig, path_exists};
use crate::errors::{Failure, diagnostic_value};
use serde_json::{Map, Value, json};
use std::ffi::{CString, OsStr};
use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};

/// libuv's name for an OS error.
///
/// 覆盖 libuv 表里的 25 个错误名（spec §2.2.9）；没有 `raw_os_error()`（例如 `io::Error::other`）
/// 或表里没有的 errno 都返回 `UNKNOWN`。用 `libc::` 常量匹配而不是硬编码数字，跨 Unix 平台
/// 才不会因 errno 编号不同而错位。
pub fn os_error_name(error: &io::Error) -> &'static str {
    let Some(errno) = error.raw_os_error() else {
        return "UNKNOWN";
    };
    match errno {
        libc::EPERM => "EPERM",
        libc::ENOENT => "ENOENT",
        libc::EIO => "EIO",
        libc::EBADF => "EBADF",
        libc::EAGAIN => "EAGAIN",
        libc::ENOMEM => "ENOMEM",
        libc::EACCES => "EACCES",
        libc::EBUSY => "EBUSY",
        libc::EEXIST => "EEXIST",
        libc::EXDEV => "EXDEV",
        libc::ENOTDIR => "ENOTDIR",
        libc::EISDIR => "EISDIR",
        libc::EINVAL => "EINVAL",
        libc::ENFILE => "ENFILE",
        libc::EMFILE => "EMFILE",
        libc::ETXTBSY => "ETXTBSY",
        libc::EFBIG => "EFBIG",
        libc::ENOSPC => "ENOSPC",
        libc::EROFS => "EROFS",
        libc::EMLINK => "EMLINK",
        libc::ENAMETOOLONG => "ENAMETOOLONG",
        libc::ENOTEMPTY => "ENOTEMPTY",
        libc::ELOOP => "ELOOP",
        libc::ENOSYS => "ENOSYS",
        libc::ENOTSUP => "ENOTSUP",
        _ => "UNKNOWN",
    }
}

/// POSIX 路径分隔符。`watch.rs` 用它拼目录前缀、`main.rs` 在 `hello.separator` 里上报。
pub const PATH_SEPARATOR: &str = "/";

/// 定位读（pread）：从 `offset` 开始读，不改变文件游标。
///
/// 可能短读，`fs::pread` 会在循环里补齐；`main.rs` 的 `scanLines` 则自己推进偏移。
pub fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    file.read_at(buffer, offset)
}

/// Modification time as seconds and nanoseconds since the epoch.
///
/// 与 `identity` 一起构成 watch 快照里用于比较的字段：目录不比较 mtime，文件比较
/// `(秒, 纳秒)` 以发现同一秒内的修改。
pub fn mtime(metadata: &Metadata) -> (i64, i64) {
    (metadata.mtime(), metadata.mtime_nsec())
}

/// Device and inode, which identify a file across renames.
///
/// rename 前后 `dev`/`ino` 不变，可用于确认同一对象；watch 只用它判断同一路径是否被替换、
/// 祖先是否变化。watch 的快照以路径为键、事件仍是路径集合，不区分移动与删除 + 新建。
pub fn identity(metadata: &Metadata) -> (u64, u64) {
    (metadata.dev(), metadata.ino())
}

/// Node's `os.tmpdir()`; Termux's Node falls back to `$PREFIX/tmp`.
///
/// 依次取第一个**非空**的 `TMPDIR`、`TMP`、`TEMP`；都没有时 Android 用 `$PREFIX/tmp`
/// （默认 `/data/data/com.termux/files/usr`），其他系统用 `/tmp`。只去掉一个尾 `/`，
/// 所以根目录 `"/"` 保持不变。`main.rs::serve` 启动时调用一次，结果用于 `hello.tmpdir`
/// 与 spill 文件所在的临时目录。
pub fn tmpdir() -> String {
    let configured = ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()));
    let mut path = configured.unwrap_or_else(|| {
        if cfg!(target_os = "android") {
            format!(
                "{}/tmp",
                std::env::var("PREFIX")
                    .unwrap_or_else(|_| "/data/data/com.termux/files/usr".into())
            )
        } else {
            "/tmp".into()
        }
    });
    if path.len() > 1 && path.ends_with('/') {
        path.pop();
    }
    path
}

/// 远端用户主目录：只读 `HOME`，没有时返回空串（`hello.home` 原样上报）。
pub fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

/// `mkdtemp(3)` of `prefix`, as libuv calls it: six random characters from `[A-Za-z0-9]`.
///
/// 模板是 `prefix + "XXXXXX"`，交给 libc 原地替换并创建目录；`CString` 构造失败（前缀含
/// 内嵌 NUL）时返回 `EINVAL`，与 libuv 一致。成功返回实际创建的路径，调用方无需再检查
/// 目录是否存在——`fs::mkdtemp` 与 `exec.rs` 的 spill 目录都依赖这个“创建即成功”的语义。
pub fn mkdtemp(prefix: &str) -> io::Result<String> {
    let mut template = prefix.as_bytes().to_vec();
    template.extend_from_slice(b"XXXXXX");
    let template =
        CString::new(template).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    let mut buffer = template.into_bytes_with_nul();
    // SAFETY: `buffer` is a NUL-terminated, writable template that mkdtemp fills in place.
    let created = unsafe { libc::mkdtemp(buffer.as_mut_ptr().cast()) };
    if created.is_null() {
        return Err(io::Error::last_os_error());
    }
    buffer.pop();
    Ok(OsStr::from_bytes(&buffer).to_string_lossy().into_owned())
}

/// Open a regular file for positional reads, without blocking on FIFOs and, with `no_follow`, without following a
/// final symbolic link.
///
/// `O_NONBLOCK` 防止打开没有写端的 FIFO 时一直阻塞；`O_NOFOLLOW` 只作用于最后一个路径组件，
/// 不同系统用 `ELOOP` 或 `EMLINK` 报告“遇到链接”，两者都翻译成 `SYMLINK`，让客户端能区分
/// “拒绝跟随链接”和普通打开失败。文件类型（目录/非普通文件）由 `fs::open_reader` 在打开后复核。
pub fn open_reader(path: &str, no_follow: bool) -> Result<File, Failure> {
    let mut flags = libc::O_NONBLOCK;
    if no_follow {
        flags |= libc::O_NOFOLLOW;
    }
    OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)
        .map_err(|error| {
            if no_follow && matches!(error.raw_os_error(), Some(libc::ELOOP) | Some(libc::EMLINK)) {
                Failure::new("SYMLINK", "Refusing to follow a symbolic link").path(path)
            } else {
                Failure::io(&error, "open", path)
            }
        })
}

/// Open a file in one of Node's write modes.
///
/// 与 Node 的 `fs.open` 对齐：`Read`/`ReadWrite`（`r`/`r+`）**不创建**文件，缺失就是 `ENOENT`；
/// `Write`（`w`）创建并截断；`Append`（`a`）创建且写入只追加。父目录不会自动创建——需要时
/// 由 `fs::write` 先按 Node 的递归 `mkdir` 建好。
pub fn open(path: &str, mode: OpenMode) -> io::Result<File> {
    let mut options = OpenOptions::new();
    match mode {
        OpenMode::Read => options.read(true),
        OpenMode::Write => options.write(true).create(true).truncate(true),
        OpenMode::Append => options.append(true).create(true),
        OpenMode::ReadWrite => options.read(true).write(true),
    };
    options.open(path)
}

/// `std::fs::canonicalize`：解析符号链接与 `..`，返回绝对路径。
///
/// 结果要与 Node 的 `realpath` 对齐；Unix 的 canonicalize 已经是最终形式，Windows 版还要
/// 额外去掉 `\\?\` 扩展前缀。
pub fn realpath(path: &str) -> io::Result<String> {
    std::fs::canonicalize(path).map(|resolved| resolved.to_string_lossy().into_owned())
}

/// 转发 `std::fs::rename`：同一文件系统内是原子替换，目标已存在会被替换。
///
/// 跨设备时内核返回 `EXDEV`，由 `fs.rs` 经 `error_name` 上报；这里不做复制回退。
pub fn rename(from: &str, to: &str) -> io::Result<()> {
    std::fs::rename(from, to)
}

/// 转发 `std::fs::remove_file`：只删除非目录项（目录会失败）。
///
/// 错误码由平台 errno 经 `error_name` 翻译；`fs.rs` 的 `rm` 先用 `symlink_metadata` 区分
/// 目录与文件，只有非目录才走到这里。
pub fn remove_file(path: &str) -> io::Result<()> {
    std::fs::remove_file(path)
}

/// A pipe a reader thread can poll, so that it stops when the command settles.
///
/// `exec::spawn_reader` 用 `impl sys::Pipe + Send + 'static` 接收 stdout/stderr；Unix 额外要求
/// `AsRawFd`，因为 `read_pipe` 要 `poll` 这个 fd，而 Windows 版是阻塞读、只需要 `io::Read`。
pub trait Pipe: io::Read + std::os::fd::AsRawFd {}
impl<T: io::Read + std::os::fd::AsRawFd> Pipe for T {}

/// Read `pipe` until it ends, `on_data` returns false, or `stop` is set; the pipe closes when this returns.
///
/// 分三步：
/// 1. 用 `fcntl` 在原有标志上追加 `O_NONBLOCK`，避免后续 `read` 阻塞住轮询；
/// 2. 循环 `poll(POLLIN, 100ms)`：`stop` 为 true 时退出，超时或 `EINTR` 重新检查，
///    其他 `poll` 错误直接返回；
/// 3. 一次最多读 64 KiB 交给 `on_data`：返回 false、读到 EOF（`Ok(0)`）或其他读错误都结束，
///    `WouldBlock`/`Interrupted` 则继续。
///
/// `stop` 以 `SeqCst` 读取，命令收尾时 `exec.rs` 置位，读线程最多一个轮询周期后退出；
/// `on_data` 返回 false 表示下游通道已关闭（例如客户端断开），停止读取以免无人消费的输出堆积。
/// `pipe` 按值传入，函数返回时被 drop，fd 随之关闭。
pub fn read_pipe(mut pipe: impl Pipe, stop: &AtomicBool, mut on_data: impl FnMut(&[u8]) -> bool) {
    let fd = pipe.as_raw_fd();
    // SAFETY: fcntl on a descriptor this thread owns.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags == -1 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) == -1 {
            return;
        }
    }
    let mut buffer = vec![0u8; 64 * 1024];
    while !stop.load(Ordering::SeqCst) {
        let mut poll = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        let ready = unsafe { libc::poll(&mut poll, 1, 100) };
        if ready == 0
            || (ready < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted)
        {
            continue;
        }
        if ready < 0 {
            return;
        }
        match pipe.read(&mut buffer) {
            Ok(0) => return,
            Ok(read) => {
                if !on_data(&buffer[..read]) {
                    return;
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => return,
        }
    }
}

/// The program an argv command runs; `Command` searches `PATH` like `execvp`, as libuv does.
///
/// Unix 上 `Command::spawn` 交给 `execvp`，`PATH` 查找由它完成，所以这里原样返回程序名；
/// `cwd` 与 `env` 只是为与 Windows 版保持同一签名（Windows 必须自己搜索）。返回类型是
/// `Result`，但 Unix 分支不会失败。
pub fn resolve_program(
    program: &str,
    _cwd: &str,
    _env: &Map<String, Value>,
) -> Result<String, Failure> {
    Ok(program.to_string())
}

fn executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.mode() & 0o111 != 0)
}

fn find_shell(name: &str) -> Option<String> {
    let search = std::env::var_os("PATH")?;
    std::env::split_paths(&search)
        .map(|directory| directory.join(name))
        .find(|path| executable(path))
        .and_then(|path| std::path::absolute(path).ok())
        .and_then(|path| path.into_os_string().into_string().ok())
}

/// Node's shell resolution: a configured shell, `/bin/bash`, a `PATH` search for Bash, or `sh`.
///
/// 顺序固定：显式 `shellPath`（`path_exists` 跟随符号链接，必须存在）→ `/bin/bash` → `PATH`
/// 下第一个可执行的 Bash → `"sh"`。显式路径不存在时返回 `shell_unavailable`
/// （消息里带原路径）；后两级只是回退，若 `sh` 也不存在，错误会在 `Command::spawn` 时以
/// `spawn_error` 出现。探测只读守护进程自己的 `PATH`，无需启动外部工具。
pub fn shell_config(shell_path: Option<&str>) -> Result<ShellConfig, Failure> {
    let shell = |program: &str| ShellConfig {
        program: program.into(),
        args: vec!["-c".into()],
        command_on_stdin: false,
    };
    if let Some(configured) = shell_path {
        if path_exists(configured) {
            return Ok(shell(configured));
        }
        return Err(Failure::new(
            "shell_unavailable",
            format!(
                "Custom shell path not found: {}. Verify the path on the remote host or omit shellPath to auto-detect bash or sh.",
                diagnostic_value(configured)
            ),
        ));
    }
    if executable(Path::new("/bin/bash")) {
        return Ok(shell("/bin/bash"));
    }
    Ok(shell(&find_shell("bash").unwrap_or_else(|| "sh".into())))
}

/// Shell used for plain string execution, reported without running user startup scripts.
pub fn default_shell() -> Value {
    let Ok(config) = shell_config(None) else {
        return Value::Null;
    };
    let program = config.program;
    let name = Path::new(&program)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let path = if Path::new(&program).is_absolute() {
        Some(program.clone())
    } else {
        find_shell(&program).or_else(|| {
            (program == "sh" && executable(Path::new("/bin/sh"))).then(|| "/bin/sh".into())
        })
    };
    path.map_or(Value::Null, |path| json!({ "name": name, "path": path }))
}

/// An available login shell declared by the remote user's environment.
pub fn login_shell() -> Option<String> {
    let shell = std::env::var("SHELL").ok()?;
    let path = Path::new(&shell);
    (path.is_absolute() && executable(path)).then_some(shell)
}

pub fn login_shell_config(shell_path: Option<&str>) -> Result<ShellConfig, Failure> {
    let detected = login_shell();
    login_bash_config(shell_path.or(detected.as_deref()))
}

/// The normal Bash/sh execution shell, in login mode, also suitable for argv forwarding.
pub fn login_bash_config(shell_path: Option<&str>) -> Result<ShellConfig, Failure> {
    let mut config = shell_config(shell_path)?;
    config.args = vec!["-lc".into()];
    Ok(config)
}

/// Arguments, environment and process setup as libuv applies them.
///
/// 环境处理：`inherit_env` 为 false 时先 `env_clear`，否则保留守护进程环境；随后逐条写入请求
/// 的 `env`，只接受 JSON 字符串值，非字符串值被忽略。
///
/// `pre_exec` 在 fork 之后、exec 之前的子进程里运行，此处只能调用 async-signal-safe 的函数：
/// 恢复默认信号处置，建立独立会话，并在 exec 前清空信号掩码。Linux 另外设置父进程死亡信号。
pub fn configure(
    command: &mut Command,
    args: &[String],
    env: &Map<String, Value>,
    inherit_env: bool,
) {
    command.args(args);
    if !inherit_env {
        command.env_clear();
    }
    for (key, value) in env {
        if let Some(value) = value.as_str() {
            command.env(key, value);
        }
    }
    configure_child(command, false);
}

mod process;
pub use process::*;

/// A process killed by a signal has no exit code; report 128 + the signal, as the shell does.
///
/// 正常退出取 `code()`；被信号杀死时取 `128 + signal`（`SIGKILL` → 137，`SIGTERM` → 143），
/// 这样客户端看到的结果与 Node 的 `exitCode` 一致。`signal()` 也为 `None` 时按 128 处理。
pub fn exit_code(status: ExitStatus) -> i64 {
    i64::from(
        status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)),
    )
}

/// The bytes of a file name, which libuv sorts directory listings by.
///
/// `fs::dir_entry` 在与 UTF-8 解码结果不同时把原始字节放进条目的 `raw` 字段，供按 libuv
/// 的字节序处理目录名；合法 UTF-8 名字不需要额外字段。
pub fn raw_name(name: &OsStr) -> Option<Vec<u8>> {
    Some(name.as_bytes().to_vec())
}

/// Windows only: the per-drive working directories of the `=C:` variables.
///
/// Unix 没有盘符概念，返回空表，`hello.driveCwds` 因此是 `{}`；与 Windows 版保持同一签名，
/// `main.rs` 因此无需条件编译。
pub fn drive_cwds() -> Map<String, Value> {
    Map::new()
}

/// 转发 `std::fs::read_dir`，返回惰性迭代器。
///
/// `main.rs` 的 `opendir` 把迭代器存进目录句柄，`readdir` 每次按 `max` 取一页，因而保持
/// 文件系统返回的顺序；错误由调用方包装成 `Failure::io(..., "opendir")`。
pub fn read_dir(path: &str) -> io::Result<std::fs::ReadDir> {
    std::fs::read_dir(path)
}

/// Device and inode of `path`; the metadata already has them.
///
/// Unix 的 `dev`/`ino` 就在 `lstat`/`stat` 得到的 `Metadata` 里，不需要再打开路径；
/// `path` 与 `follow` 参数是为 Windows 版保留的同一签名。`follow` 的语义已经体现在调用方
/// 传入的 metadata 来自 `stat` 还是 `lstat`。
pub fn path_identity(_path: &str, metadata: &Metadata, _follow: bool) -> (u64, u64) {
    identity(metadata)
}

#[cfg(test)]
mod tests;
