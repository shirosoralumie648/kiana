//! 请求字段解析、文件句柄管理和协议操作分发。

use crate::errors::Failure;
use crate::exec::Control;
mod process;
use crate::{DirHandle, FileHandle, Handle, Serial, Server, frame, fs, list, scan, sys};
pub(super) use process::FEATURES;
use serde_json::{Value, json};
use std::fs::File;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// 线协议版本，`hello` 回复原样上报；协议文档把当前版本定为 1。
pub(super) const PROTOCOL: u64 = 1;
/// `scanLines` 每次定位读取的块大小（64 KiB）。它同时是扫描的内存上界和取消检查的粒度：
/// 每读完一块才检查一次 `Control::aborted`。
pub(super) const SCAN_CHUNK: usize = 64 * 1024;
/// Open handles per connection, beyond which opening fails with `EMFILE`.
/// 上限按连接（即每个 daemon 进程）计算；`Server::insert` 在插入前检查，达到上限时返回
/// `EMFILE: too many open files`。
pub(super) const MAX_HANDLES: usize = 4096;

/// 取必填的字符串字段。
///
/// 字段缺失、`json` 不是对象，或值不是字符串，都返回 `EINVAL`，消息为
/// `missing field <key>`，让客户端能直接定位坏请求。
pub(super) fn field<'a>(json: &'a Value, key: &str) -> Result<&'a str, Failure> {
    json[key]
        .as_str()
        .ok_or_else(|| Failure::new("EINVAL", format!("missing field {key}")))
}

/// 取必填的非负整数字段（`u64`）。
///
/// 负数、小数、字符串、缺失都返回 `EINVAL`，消息为 `missing or invalid field <key>`。
/// 这是有意的严格解析：例如句柄 id 不接受 `"3"` 这样的字符串。
pub(super) fn number(json: &Value, key: &str) -> Result<u64, Failure> {
    json[key]
        .as_u64()
        .ok_or_else(|| Failure::new("EINVAL", format!("missing or invalid field {key}")))
}

/// 取可选布尔标志；字段缺失或不是布尔值一律视为 `false`，不报错。
///
/// 只有 JSON 的 `true` 才算真：任何非布尔值（包括字符串 `"yes"`）都按假处理
/// （测试 `request_helpers_report_the_field_names` 锁定）。依据是 `Value::as_bool()`
/// 只对 JSON 布尔值返回 `Some`，其他 JSON 类型一律返回 `None`。
pub(super) fn flag(json: &Value, key: &str) -> bool {
    json[key].as_bool().unwrap_or(false)
}

pub(super) fn target(json: &Value) -> Result<u32, Failure> {
    u32::try_from(number(json, "target")?)
        .map_err(|_| Failure::new("EINVAL", "target exceeds the request ID range"))
}

pub(super) fn resume_from_seq(json: &Value) -> Result<u64, Failure> {
    match json
        .get("resumeFromSeq")
        .or_else(|| json.get("resume_from_seq"))
    {
        Some(value) => value
            .as_u64()
            .ok_or_else(|| Failure::new("EINVAL", "resumeFromSeq must be a non-negative integer")),
        None => Ok(0),
    }
}

impl Server {
    /// 从请求 JSON 的 `handle` 字段取出文件句柄。
    ///
    /// 错误：
    /// - `handle` 缺失或不是 `u64`：`EINVAL`（由 `number` 产生）；
    /// - id 不存在：`EBADF` "unknown handle"；
    /// - id 对应目录句柄：`EBADF` "not a file handle"。
    ///
    /// 返回的 `Arc` 让调用方脱离 `handles` 锁继续操作；即使随后 `close` 删除了映射，
    /// 文件也会活到最后一个 `Arc` 释放。
    pub(super) fn file(&self, json: &Value) -> Result<Arc<FileHandle>, Failure> {
        match self
            .handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&number(json, "handle")?)
        {
            Some(Handle::File(file)) => Ok(file.clone()),
            Some(Handle::Dir(_)) => Err(Failure::new("EBADF", "not a file handle")),
            None => Err(Failure::new("EBADF", "unknown handle")),
        }
    }

    /// 把一个句柄登记到当前连接的表里，返回新 id。
    ///
    /// - 达到 `MAX_HANDLES`（4096）后不再插入，返回 `EMFILE`；检查与插入在同一把锁内，
    ///   并发登记不会超过上限。
    /// - id 由 `next_handle` 单调递增分配，不复用，旧 id 不会指向后来的新资源。
    pub(super) fn insert(&self, handle: Handle) -> Result<u64, Failure> {
        let mut handles = self
            .handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if handles.len() >= MAX_HANDLES {
            return Err(Failure::new("EMFILE", "EMFILE: too many open files"));
        }
        let id = self.next_handle.fetch_add(1, Ordering::Relaxed);
        handles.insert(id, handle);
        Ok(id)
    }

    /// 用 `FileHandle` 包装打开的文件并登记；`path` 只用于后续错误消息。
    pub(super) fn insert_file(&self, file: File, path: &str) -> Result<u64, Failure> {
        self.insert(Handle::File(Arc::new(FileHandle {
            file,
            path: path.to_string(),
            failed: AtomicBool::new(false),
            serial: Mutex::new(Serial::default()),
        })))
    }

    /// 执行一个请求，返回 `(JSON, payload)`；错误以 `Failure` 返回，由 `respond` 转成 ERROR 帧。
    ///
    /// 输入：`id` 是请求 id（只有 `exec`/`watch`/`pty` 用它标记事件帧），`json` 是请求 JSON，
    /// `payload` 是帧尾原始字节（`write` 的文件内容或 `writeChunk` 的数据；`ptyWrite` 在
    /// `serve_frames` 里直接处理，不会进到这里），`control` 是该请求的取消状态。
    /// `json` 为 `Null` 表示帧里的 JSON 解析失败（`frame::read_frame` 的选择），统一回
    /// `EINVAL "invalid JSON"`；未知 `op` 回 `EINVAL "unknown operation ..."`。
    ///
    /// 本函数是阻塞的：`dispatch` 返回时操作才结束。`exec`/`pty`/`watch` 在返回前已经把
    /// 过程中产生的事件投递到 `Output`，`respond` 再决定终局帧的排队方式。
    pub(super) fn dispatch(
        &self,
        id: u32,
        json: &Value,
        payload: Vec<u8>,
        control: &Control,
    ) -> Result<(Value, Vec<u8>), Failure> {
        // 解析失败时 frame 层给的是 Null；客户端也可能显式发 null，这里一并按坏 JSON 处理。
        if json.is_null() {
            return Err(Failure::new("EINVAL", "invalid JSON"));
        }
        // 缺少 op 或 op 不是字符串时得到空串，最终落到下面的未知操作分支。
        let op = json["op"].as_str().unwrap_or_default();
        // 大多数操作的回复只有 JSON，没有 payload；用这个闭包统一补空 Vec。
        let plain = |value: Result<Value, Failure>| value.map(|value| (value, Vec::new()));
        match op {
            "hello" | "status" => plain(Ok(self.info(op))),
            "lstat" => plain(fs::lstat(field(json, "path")?)),
            "lstatBatch" => plain(fs::lstat_batch(json)),
            "realpath" => plain(fs::realpath(field(json, "path")?)),
            // 语义等同 Node 的 writeFile/appendFile：append=false 时截断后重写，true 时追加。
            // parents 缺省为 true（自动创建父目录），因此不能用 `flag`（它默认 false）。
            "write" => {
                let path = field(json, "path")?;
                let parents = json["parents"].as_bool().unwrap_or(true);
                let file = fs::write(path, flag(json, "append"), parents, &payload)?;
                // 不 keep 时 file 在此被丢弃并关闭，回复空对象。
                if !flag(json, "keep") {
                    return plain(Ok(json!({})));
                }
                // keep=true 时把已写完的文件留给 writeChunk。若句柄表已满，insert_file 返回
                // EMFILE，但内容已经写入（写不可回滚），客户端需同时处理“写成功但没拿到句柄”。
                plain(Ok(json!({ "handle": self.insert_file(file, path)? })))
            }
            // 追加到 write 返回的句柄。failed 是粘性毒化标记：某次写失败后，后续块不再尝试，
            // 直接返回 EBADF，避免失败块之后的内容被写入而形成难以发现的缺口。
            "writeChunk" => {
                let handle = self.file(json)?;
                if handle.failed.load(Ordering::SeqCst) {
                    return Err(Failure::new("EBADF", "an earlier write failed"));
                }
                (&handle.file).write_all(&payload).map_err(|error| {
                    handle.failed.store(true, Ordering::SeqCst);
                    Failure::io(&error, "write", &handle.path)
                })?;
                plain(Ok(json!({})))
            }
            "truncate" => plain(fs::truncate(field(json, "path")?, number(json, "size")?)),
            "fsync" => plain(fs::fsync(field(json, "path")?)),
            "rename" => plain(fs::rename(field(json, "path")?, field(json, "to")?)),
            "copy" => plain(fs::copy(
                field(json, "path")?,
                field(json, "to")?,
                flag(json, "recursive"),
                flag(json, "overwrite"),
                &|| control.aborted.load(Ordering::SeqCst),
            )),
            "mkdir" => plain(fs::mkdir(field(json, "path")?, flag(json, "recursive"))),
            "rm" => plain(fs::rm(
                field(json, "path")?,
                flag(json, "recursive"),
                flag(json, "force"),
            )),
            "mkdtemp" => plain(fs::mkdtemp(field(json, "path")?)),
            "open" => {
                let path = field(json, "path")?;
                if json["mode"].as_str() == Some("read") {
                    // Node's `open(path, "r")`: any kind of file, blocking; reads report what the file is.
                    // mode "read" 打开任何类型的文件，读操作可能阻塞（例如 FIFO 等到写端），
                    // 因此这个分支会占住一个 worker 线程。即使 fstat 失败也仍返回 handle，
                    // 并附 statError，让客户端看到“文件已打开但无法取元数据”。
                    let file = sys::open(path, sys::OpenMode::Read)
                        .map_err(|error| Failure::io(&error, "open", path))?;
                    let stat = match file.metadata() {
                        Ok(metadata) => json!({ "stat": fs::info(path, &metadata) }),
                        Err(error) => {
                            json!({ "statError": Failure::io(&error, "fstat", path).to_json() })
                        }
                    };
                    let mut result = stat;
                    result["handle"] = json!(self.insert_file(file, path)?);
                    return plain(Ok(result));
                }
                // 默认分支是 openBinaryReader：非阻塞打开、只接受普通文件，返回 info 供客户端
                // 判断文件种类；noFollow 拒绝最终路径是符号链接的情况。
                let (file, info) = fs::open_reader(path, flag(json, "noFollow"))?;
                plain(Ok(
                    json!({ "handle": self.insert_file(file, path)?, "info": info }),
                ))
            }
            "pread" => {
                let handle = self.file(json)?;
                // 限制单次响应 payload，保证加上 JSON 帧头后不超过 MAX_FRAME；客户端需分批读。
                let length = number(json, "length")?.min(frame::MAX_PAYLOAD as u64) as usize;
                // offset 缺失或不是 u64 时，从文件当前偏移读一次（会推进共享偏移）；
                // 给出 offset 时用定位读，不改变文件偏移。
                let bytes = match json["offset"].as_u64() {
                    Some(offset) => fs::pread(&handle.file, &handle.path, offset, length)?,
                    None => fs::read(&handle.file, &handle.path, length)?,
                };
                Ok((json!({}), bytes))
            }
            "fstat" => {
                let handle = self.file(json)?;
                let metadata = handle
                    .file
                    .metadata()
                    .map_err(|error| Failure::io(&error, "fstat", &handle.path))?;
                plain(Ok(fs::info(&handle.path, &metadata)))
            }
            // 扫描在块边界检查取消，取消时返回 aborted 而不是部分结果。
            "scanLines" => {
                let handle = self.file(json)?;
                plain(scan_lines(&handle.file, &handle.path, json, control))
            }
            // 目录句柄持有系统迭代器；条目由后续 readdir 分页取出。
            "opendir" => {
                let path = field(json, "path")?;
                let entries =
                    sys::read_dir(path).map_err(|error| Failure::io(&error, "opendir", path))?;
                let handle = self.insert(Handle::Dir(Arc::new(Mutex::new(DirHandle {
                    entries,
                    path: path.to_string(),
                    pending: None,
                }))))?;
                plain(Ok(json!({ "handle": handle })))
            }
            "readdir" => plain(self.read_dir(json)),
            // features 只是客户端侧的协商；daemon 收到该 op 就执行。取消在 list 内部按条目检查。
            "listFiles" => list::run(json, &|| control.aborted.load(Ordering::SeqCst)),
            // 未知句柄也当成功（测试 `close_of_an_unknown_handle_succeeds` 锁定）。删除映射后，
            // 正在进行中的读仍持有 Arc，可以继续到本次操作结束。
            "close" => {
                self.handles
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&number(json, "handle")?);
                plain(Ok(json!({})))
            }
            "exec" | "watch" | "pty" | "ptyReplay" | "sessionOpen" | "sessionExec"
            | "sessionClose" => self.process(id, op, json, control),
            // 未知 op（含空 op）返回 EINVAL，消息带上 op 名称供客户端诊断。
            _ => Err(Failure::new("EINVAL", format!("unknown operation {op}"))),
        }
    }

    /// 同一目录的分页串行推进游标，其余句柄不等待该目录的 I/O。
    fn read_dir(&self, json: &Value) -> Result<Value, Failure> {
        let max = number(json, "max")?;
        let dir = match self
            .handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&number(json, "handle")?)
        {
            Some(Handle::Dir(dir)) => dir.clone(),
            _ => return Err(Failure::new("EBADF", "not a directory handle")),
        };
        dir.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .read_page(max)
    }
}

/// 扫描文件的行区间 `[startLine, endLine)`，返回 `scan::LineScanner` 的统计 JSON。
///
/// - `startLine` 必填 `u64`；`endLine` 可省略，给出时必须大于 `startLine`，否则回
///   `EINVAL "Invalid line range"`。非 `u64` 的 `endLine` 视为未给出（测试
///   `events_carry_the_request_id_and_scan_lines_rejects_empty_ranges` 锁定该行为）。
/// - 按 `SCAN_CHUNK`（64 KiB）分块做定位读，内存占用与文件大小无关。
/// - 每块之间检查取消标志；被取消返回 `aborted`，不会返回部分统计。
/// - `endLine` 超过文件实际行数时，`LineScanner::finish` 把结束位置收在文件末尾。
///
/// 错误：范围非法为 `EINVAL`，读取失败为 Node 风格的 I/O 错误（`syscall` 为 `read`），
/// 均通过 `Failure` 返回给 `respond`。
pub(super) fn scan_lines(
    file: &File,
    path: &str,
    json: &Value,
    control: &Control,
) -> Result<Value, Failure> {
    // 先校验范围再碰文件：非法请求不产生 I/O。endLine 只有是 u64 时才参与比较。
    let start_line = number(json, "startLine")?;
    let end_line = json["endLine"].as_u64();
    if end_line.is_some_and(|end| end <= start_line) {
        return Err(Failure::new("EINVAL", "Invalid line range"));
    }
    let mut scanner = scan::LineScanner::new(start_line, end_line);
    // 复用同一块缓冲区；文件位置由 position 显式推进，不依赖文件描述符的共享偏移。
    let mut buffer = vec![0u8; SCAN_CHUNK];
    let mut position = 0u64;
    loop {
        // 取消只在块边界检查：正在进行的单次 read_at 要等它返回后才生效，最坏多读一块。
        if control.aborted.load(Ordering::SeqCst) {
            return Err(Failure::new("aborted", "aborted"));
        }
        let read = sys::read_at(file, &mut buffer, position)
            .map_err(|error| Failure::io(&error, "read", path))?;
        if read == 0 {
            // EOF 才收尾；finish 会补上末行结束位置和解码器的尾部字节。
            return Ok(scanner.finish());
        }
        scanner.push(&buffer[..read]);
        position = position
            .checked_add(read as u64)
            .ok_or_else(|| Failure::new("EINVAL", "scanLines file offset overflow"))?;
    }
}
