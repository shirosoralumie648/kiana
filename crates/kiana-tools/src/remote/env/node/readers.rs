use super::*;

/// `NodeTextLineReader` 的共享状态。
///
/// - `byte_offset` 是下一次 `read` 的**显式**起点；用显式 `seek` 而不是依赖文件游标，
///   是为了在取消后重试时不会跳过已经读过的字节。
/// - `decoder` 跨块保存不完整的 UTF-8；`buffered` 保存尚未组成完整行的已解码文本，
///   所以超长行会一直增长到遇到换行为止。
/// - `ended` 表示底层文件已读到 EOF，之后还要把 `buffered` 里的残余作为最后一行
///   （`terminated: false`）返回一次；`closed` 一旦置位，后续读取都报 invalid。
struct TextLineReaderInner {
    file: Option<tokio::fs::File>,
    path: String,
    decoder: StreamDecoder,
    chunk: Vec<u8>,
    byte_offset: u64,
    buffered: String,
    ended: bool,
    closed: bool,
}

/// 严格的 LF 读取器（TS: `NodeTextLineReader`）。
///
/// Node 的 readline 不报告最后一行是否以换行结束，所以这里自己解码。
pub(super) struct NodeTextLineReader {
    inner: tokio::sync::Mutex<TextLineReaderInner>,
}

impl NodeTextLineReader {
    pub(super) fn new(file: tokio::fs::File, path: String) -> Self {
        NodeTextLineReader {
            inner: tokio::sync::Mutex::new(TextLineReaderInner {
                file: Some(file),
                path,
                decoder: StreamDecoder::new(),
                chunk: vec![0u8; TEXT_CHUNK],
                byte_offset: 0,
                buffered: String::new(),
                ended: false,
                closed: false,
            }),
        }
    }
}

#[async_trait]
impl TextLineReader for NodeTextLineReader {
    async fn read_line(&self, context: &dyn Context) -> Result<Option<TextLine>, FileError> {
        let signal = context.abort_signal();
        let mut inner = self.inner.lock().await;
        if let Some(result) = abort_result::<Option<TextLine>>(&signal, Some(&inner.path)) {
            return result;
        }
        if inner.closed {
            return Err(
                FileError::new(FileErrorCode::Invalid, "Text line reader is closed")
                    .with_path(&inner.path),
            );
        }
        // 通过 `&mut` 结构体投影字段，让 `file` 的读与 `chunk`/`decoder` 的借用互不冲突。
        let inner = &mut *inner;
        // 每一轮先尝试从 `buffered` 切出一整行（只认 `\n`，保留 `\r`，与 readline 一致）；
        // 没有就再读一块。超长行会跨多轮累积在 `buffered` 里，不会被块大小截断。
        loop {
            if let Some(newline) = inner.buffered.find('\n') {
                let text = inner.buffered[..newline].to_owned();
                inner.buffered.drain(..=newline);
                return Ok(Some(TextLine {
                    text,
                    terminated: true,
                }));
            }
            if inner.ended {
                if inner.buffered.is_empty() {
                    return Ok(None);
                }
                let text = std::mem::take(&mut inner.buffered);
                return Ok(Some(TextLine {
                    text,
                    terminated: false,
                }));
            }
            let path = inner.path.clone();
            let Some(file) = inner.file.as_mut() else {
                return Err(
                    FileError::new(FileErrorCode::Invalid, "Text line reader is closed")
                        .with_path(&path),
                );
            };
            // 显式位置，让被取消的读取可以重试而不跳过字节。
            let offset = inner.byte_offset;
            if let Err(error) = file.seek(std::io::SeekFrom::Start(offset)).await {
                return Err(to_file_error_io_fd(&error, "read", Some(&path)));
            }
            let read = file.read(&mut inner.chunk).await;
            let read = match read {
                Ok(read) => read,
                Err(error) => return Err(to_file_error_io_fd(&error, "read", Some(&path))),
            };
            if let Some(result) = abort_result::<Option<TextLine>>(&signal, Some(&path)) {
                return result;
            }
            if read == 0 {
                // EOF：冲刷解码器里暂存的不完整序列，并把 `ended` 置位；下一轮循环会
                // 把 `buffered` 的残余作为 `terminated: false` 的最后一行返回。
                let text = inner.decoder.decode(None);
                inner.buffered.push_str(&text);
                inner.ended = true;
            } else {
                inner.byte_offset += read as u64;
                let text = inner.decoder.decode(Some(&inner.chunk[..read]));
                inner.buffered.push_str(&text);
            }
        }
    }

    async fn close(&self, _context: &dyn Context) {
        let mut inner = self.inner.lock().await;
        if inner.closed {
            return;
        }
        inner.closed = true;
        inner.buffered.clear();
        // `FileHandle.close()`：句柄在 close() 时释放，而不是等读取器对象被 drop。
        inner.file = None;
    }
}

/// `NodeBinaryReader` 的共享状态；`file: None` 或 `closed` 都表示句柄已释放。
struct BinaryReaderInner {
    file: Option<tokio::fs::File>,
    path: String,
    closed: bool,
}

/// 对一个已打开普通文件的位置读取器（TS: `NodeBinaryReader`）。
pub(super) struct NodeBinaryReader {
    inner: tokio::sync::Mutex<BinaryReaderInner>,
}

impl NodeBinaryReader {
    pub(super) fn new(file: tokio::fs::File, path: String) -> Self {
        NodeBinaryReader {
            inner: tokio::sync::Mutex::new(BinaryReaderInner {
                file: Some(file),
                path,
                closed: false,
            }),
        }
    }
}

#[async_trait]
impl BinaryReader for NodeBinaryReader {
    async fn info(&self, context: &dyn Context) -> Result<FileInfo, FileError> {
        let signal = context.abort_signal();
        let inner = self.inner.lock().await;
        if let Some(result) = abort_result::<FileInfo>(&signal, Some(&inner.path)) {
            return result;
        }
        if inner.closed {
            return closed_result("Binary reader", &inner.path);
        }
        let Some(file) = inner.file.as_ref() else {
            return closed_result("Binary reader", &inner.path);
        };
        match file.metadata().await {
            Ok(metadata) => file_info_from_metadata(&inner.path, &metadata),
            Err(error) => Err(to_file_error_io_fd(&error, "fstat", Some(&inner.path))),
        }
    }

    async fn read(
        &self,
        offset: u64,
        length: usize,
        context: &dyn Context,
    ) -> Result<Vec<u8>, FileError> {
        let signal = context.abort_signal();
        let mut inner = self.inner.lock().await;
        if let Some(result) = abort_result::<Vec<u8>>(&signal, Some(&inner.path)) {
            return result;
        }
        if inner.closed {
            return closed_result("Binary reader", &inner.path);
        }
        let path = inner.path.clone();
        let inner = &mut *inner;
        // 分块读取并累积：每块最多 `BINARY_READ_CHUNK`（1 MiB），而不是一次分配
        // `length` 字节。遇到 EOF（read == 0）提前结束，因此返回值可能短于 `length`，
        // 这是正常结果而不是错误。
        let mut bytes: Vec<u8> = Vec::new();
        let mut total: usize = 0;
        while total < length {
            let want = (length - total).min(BINARY_READ_CHUNK);
            let mut chunk = vec![0u8; want];
            let Some(file) = inner.file.as_mut() else {
                return closed_result("Binary reader", &path);
            };
            if let Err(error) = file
                .seek(std::io::SeekFrom::Start(offset + total as u64))
                .await
            {
                return Err(to_file_error_io_fd(&error, "read", Some(&path)));
            }
            let read = file.read(&mut chunk).await;
            let read = match read {
                Ok(read) => read,
                Err(error) => return Err(to_file_error_io_fd(&error, "read", Some(&path))),
            };
            if let Some(result) = abort_result::<Vec<u8>>(&signal, Some(&path)) {
                return result;
            }
            if read == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..read]);
            total += read;
        }
        Ok(bytes)
    }

    async fn scan_lines(
        &self,
        range: LineRange,
        context: &dyn Context,
    ) -> Result<LineScan, FileError> {
        let signal = context.abort_signal();
        let mut inner = self.inner.lock().await;
        if let Some(result) = abort_result::<LineScan>(&signal, Some(&inner.path)) {
            return result;
        }
        if inner.closed {
            return closed_result("Binary reader", &inner.path);
        }
        let path = inner.path.clone();
        let mut scanner = match LineScanner::new(
            range.start_line as f64,
            range.end_line.map(|end| end as f64),
        ) {
            Ok(scanner) => scanner,
            Err(_) => {
                return Err(
                    FileError::new(FileErrorCode::Invalid, "Invalid line range").with_path(&path)
                );
            }
        };
        let inner = &mut *inner;
        // 用 64 KiB 块（`TEXT_CHUNK`，与 TS 的局部常量一致，不是读取器的 1 MiB）
        // 顺序喂给 `LineScanner`；后者只累计行边界与字节偏移（外加最多 3 字节的 BOM
        // 判定缓冲），不会保留整份文件内容。
        let mut chunk = vec![0u8; TEXT_CHUNK];
        let mut position: u64 = 0;
        loop {
            let Some(file) = inner.file.as_mut() else {
                return closed_result("Binary reader", &path);
            };
            if let Err(error) = file.seek(std::io::SeekFrom::Start(position)).await {
                return Err(to_file_error_io_fd(&error, "read", Some(&path)));
            }
            let read = file.read(&mut chunk).await;
            let read = match read {
                Ok(read) => read,
                Err(error) => return Err(to_file_error_io_fd(&error, "read", Some(&path))),
            };
            if let Some(result) = abort_result::<LineScan>(&signal, Some(&path)) {
                return result;
            }
            if read == 0 {
                return Ok(scanner.finish());
            }
            scanner.push(&chunk[..read]);
            position += read as u64;
        }
    }

    async fn close(&self, _context: &dyn Context) {
        let mut inner = self.inner.lock().await;
        if inner.closed {
            return;
        }
        inner.closed = true;
        inner.file = None;
    }
}

/// `NodeDirReader` 的共享状态：`done` 一旦为真，分页读取就只返回空页。
struct DirReaderInner {
    dir: Option<tokio::fs::ReadDir>,
    path: String,
    done: bool,
    closed: bool,
}

/// 目录分页读取器（TS: `NodeDirReader`）。
pub(super) struct NodeDirReader {
    inner: tokio::sync::Mutex<DirReaderInner>,
}

impl NodeDirReader {
    pub(super) fn new(dir: tokio::fs::ReadDir, path: String) -> Self {
        NodeDirReader {
            inner: tokio::sync::Mutex::new(DirReaderInner {
                dir: Some(dir),
                path,
                done: false,
                closed: false,
            }),
        }
    }
}

#[async_trait]
impl DirReader for NodeDirReader {
    async fn next(&self, max_entries: usize, context: &dyn Context) -> Result<DirPage, FileError> {
        let signal = context.abort_signal();
        let mut inner = self.inner.lock().await;
        if let Some(result) = abort_result::<DirPage>(&signal, Some(&inner.path)) {
            return result;
        }
        if inner.closed {
            return closed_result("Directory reader", &inner.path);
        }
        if max_entries == 0 {
            return Err(FileError::new(
                FileErrorCode::Invalid,
                "maxEntries must be a positive safe integer",
            )
            .with_path(&inner.path));
        }
        let path = inner.path.clone();
        let inner = &mut *inner;
        // 每次 `next` 只消费到 `max_entries` 条，`ReadDir` 的游标保存在 `inner.dir`
        // 里，所以调用方可以分页；`max_entries == 0` 已在上面按非法参数拒绝。
        let mut entries: Vec<FileInfo> = Vec::new();
        while !inner.done && entries.len() < max_entries {
            let Some(dir) = inner.dir.as_mut() else {
                return closed_result("Directory reader", &path);
            };
            let entry = match dir.next_entry().await {
                Ok(Some(entry)) => entry,
                Ok(None) => {
                    inner.done = true;
                    break;
                }
                Err(error) => return Err(to_file_error_io_fd(&error, "scandir", Some(&path))),
            };
            if let Some(result) = abort_result::<DirPage>(&signal, Some(&path)) {
                return result;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let entry_path = platform_resolve(&[&path, &name], &process_cwd());
            let metadata = match tokio::fs::symlink_metadata(&entry_path).await {
                Ok(metadata) => metadata,
                // 枚举与 lstat 之间被删：不再是列表的一部分。
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(to_file_error_io(&error, "lstat", Some(&entry_path)));
                }
            };
            // 非普通文件/目录/符号链接（FIFO、socket 等）不进入分页结果：TS 的
            // `fileInfoFromStats` 同样只跳过该条，不报错。
            if let Ok(info) = file_info_from_metadata(&entry_path, &metadata) {
                entries.push(info);
            }
        }
        Ok(DirPage {
            entries,
            done: inner.done,
        })
    }

    async fn close(&self, _context: &dyn Context) {
        let mut inner = self.inner.lock().await;
        inner.closed = true;
        // `Dir.close()`：目录句柄在 close() 时释放。
        inner.dir = None;
    }
}
