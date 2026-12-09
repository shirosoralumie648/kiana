use super::*;

mod mutation;

pub(super) use mutation::create_temp_dir_in;
use mutation::{open_binary_file, remove_path, rename};

#[async_trait]
impl FileSystem for NodeExecutionEnv {
    fn id(&self) -> &str {
        Self::ID
    }

    fn cwd(&self) -> &str {
        if let Some(cwd) = *lock(&self.cwd_override) {
            return cwd;
        }
        &self.cwd
    }

    fn set_cwd(&self, cwd: String) {
        // `cwd()` 返回 `&str`（冻结的 trait 签名），因此旧值必须保持存活；每次设置泄漏一
        // 个小字符串。`set_cwd` 在实际使用中很少调用。
        *lock(&self.cwd_override) = Some(Box::leak(cwd.into_boxed_str()));
    }

    // `absolutePath` 也做 `~` / `file://` 展开与平台解析；`join_path` 对应
    // `node:path.join`：会 normalize（`.`、`..`、重复分隔符），但不会把相对结果变成
    // 绝对路径，也不做 `~`/`file://` 展开。
    async fn absolute_path(&self, path: &str, _context: &dyn Context) -> Result<String, FileError> {
        Ok(resolve_path(self.cwd(), path))
    }

    async fn join_path(
        &self,
        parts: &[String],
        _context: &dyn Context,
    ) -> Result<String, FileError> {
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        Ok(platform_join(&parts))
    }

    async fn read_text_file(&self, path: &str, context: &dyn Context) -> Result<String, FileError> {
        let resolved = resolve_path(self.cwd(), path);
        let signal = context.abort_signal();
        if let Some(result) = abort_result::<String>(&signal, Some(&resolved)) {
            return result;
        }
        // `readFile(path, {encoding, signal})`：打开失败带 `open '<path>'`，读取失败带
        // `read '<path>'`（Node 对目录的 EISDIR 就是后者）。
        let read = async {
            let mut file = tokio::fs::File::open(&resolved)
                .await
                .map_err(|error| to_file_error_io(&error, "open", Some(&resolved)))?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)
                .await
                .map_err(|error| to_file_error_io(&error, "read", Some(&resolved)))?;
            Ok(bytes)
        };
        let bytes = cancellable_io(read, &signal, &resolved).await?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn open_text_line_reader(
        &self,
        path: &str,
        context: &dyn Context,
    ) -> Result<Arc<dyn TextLineReader>, FileError> {
        let resolved = resolve_path(self.cwd(), path);
        let signal = context.abort_signal();
        if let Some(result) = abort_result::<Arc<dyn TextLineReader>>(&signal, Some(&resolved)) {
            return result;
        }
        match tokio::fs::File::open(&resolved).await {
            Ok(file) => {
                // 打开期间被取消：先显式释放句柄，再返回 aborted，不能把已打开的文件
                // 交给调用方。
                if let Some(result) =
                    abort_result::<Arc<dyn TextLineReader>>(&signal, Some(&resolved))
                {
                    drop(file);
                    return result;
                }
                Ok(Arc::new(NodeTextLineReader::new(file, resolved)))
            }
            Err(error) => Err(to_file_error_io(&error, "open", Some(&resolved))),
        }
    }

    async fn read_text_lines(
        &self,
        path: &str,
        options: Option<&ReadTextLinesOptions>,
        context: &dyn Context,
    ) -> Result<Vec<String>, FileError> {
        // TS 对 `maxLines !== undefined && maxLines <= 0` 返回空数组；Rust 的 `usize`
        // 没有负数，因此只需处理 0，而且是**先返回**、不打开文件。
        let max_lines = options.and_then(|options| options.max_lines);
        if max_lines == Some(0) {
            return Ok(Vec::new());
        }
        let reader = self.open_text_line_reader(path, context).await?;
        // 无论正常读完还是中途失败，读取器都会在返回前关闭（失败时先 close 再透传
        // 原始错误，不覆盖错误内容）。
        let mut lines: Vec<String> = Vec::new();
        loop {
            if max_lines.is_some_and(|max| lines.len() >= max) {
                break;
            }
            match reader.read_line(context).await {
                Ok(Some(line)) => lines.push(line.text),
                Ok(None) => break,
                Err(error) => {
                    reader.close(context).await;
                    return Err(error);
                }
            }
        }
        reader.close(context).await;
        Ok(lines)
    }

    async fn read_binary_file(
        &self,
        path: &str,
        context: &dyn Context,
    ) -> Result<Vec<u8>, FileError> {
        let resolved = resolve_path(self.cwd(), path);
        let signal = context.abort_signal();
        if let Some(result) = abort_result::<Vec<u8>>(&signal, Some(&resolved)) {
            return result;
        }
        let read = async {
            let mut file = tokio::fs::File::open(&resolved)
                .await
                .map_err(|error| to_file_error_io(&error, "open", Some(&resolved)))?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)
                .await
                .map_err(|error| to_file_error_io(&error, "read", Some(&resolved)))?;
            Ok(bytes)
        };
        cancellable_io(read, &signal, &resolved).await
    }

    async fn open_binary_reader(
        &self,
        path: &str,
        options: Option<&OpenBinaryReaderOptions>,
        context: &dyn Context,
    ) -> Result<Arc<dyn BinaryReader>, FileError> {
        let resolved = resolve_path(self.cwd(), path);
        let signal = context.abort_signal();
        if let Some(result) = abort_result::<Arc<dyn BinaryReader>>(&signal, Some(&resolved)) {
            return result;
        }
        let no_follow = options.and_then(|options| options.no_follow) == Some(true);
        // 先打开再 fstat：目录、FIFO、设备也可能打开成功，但 `BinaryReader` 只接受
        // 普通文件（FIFO 在 POSIX 上还要靠 `O_NONBLOCK` 才不会卡在 open 上）。
        let file = match open_binary_file(&resolved, no_follow).await {
            Ok(file) => file,
            Err(error) => return Err(error),
        };
        let metadata = match file.metadata().await {
            Ok(metadata) => metadata,
            Err(error) => {
                drop(file);
                return Err(to_file_error_io_fd(&error, "fstat", Some(&resolved)));
            }
        };
        if !metadata.is_file() {
            drop(file);
            if metadata.is_dir() {
                return Err(FileError::new(
                    FileErrorCode::IsDirectory,
                    "EISDIR: illegal operation on a directory, read",
                )
                .with_path(&resolved));
            }
            return Err(
                FileError::new(FileErrorCode::Invalid, "Not a regular file").with_path(&resolved)
            );
        }
        if let Some(result) = abort_result::<Arc<dyn BinaryReader>>(&signal, Some(&resolved)) {
            drop(file);
            return result;
        }
        Ok(Arc::new(NodeBinaryReader::new(file, resolved)))
    }

    async fn write_file(
        &self,
        path: &str,
        content: FileContent,
        context: &dyn Context,
    ) -> Result<(), FileError> {
        let resolved = resolve_path(self.cwd(), path);
        let signal = context.abort_signal();
        if let Some(result) = abort_result::<()>(&signal, Some(&resolved)) {
            return result;
        }
        // 与 TS 一样，写入前递归补建父目录。
        let parent = platform_dirname(&resolved);
        if let Err(error) = tokio::fs::create_dir_all(&parent).await {
            return Err(to_file_error_io(&error, "mkdir", Some(&parent)));
        }
        if let Some(result) = abort_result::<()>(&signal, Some(&resolved)) {
            return result;
        }
        let bytes = match content {
            FileContent::Text(text) => text.into_bytes(),
            FileContent::Bytes(bytes) => bytes,
        };
        // `writeFile` 完成时数据已可见。flush 等待同一句柄上尚未完成的 Tokio 写入。
        let write = async {
            let mut file = tokio::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&resolved)
                .await
                .map_err(|error| to_file_error_io(&error, "open", Some(&resolved)))?;
            file.write_all(&bytes)
                .await
                .map_err(|error| to_file_error_io_fd(&error, "write", Some(&resolved)))?;
            file.flush()
                .await
                .map_err(|error| to_file_error_io_fd(&error, "write", Some(&resolved)))
        };
        cancellable_io(write, &signal, &resolved).await
    }

    async fn append_file(
        &self,
        path: &str,
        content: FileContent,
        context: &dyn Context,
    ) -> Result<(), FileError> {
        let resolved = resolve_path(self.cwd(), path);
        let signal = context.abort_signal();
        if let Some(result) = abort_result::<()>(&signal, Some(&resolved)) {
            return result;
        }
        let parent = platform_dirname(&resolved);
        if let Err(error) = tokio::fs::create_dir_all(&parent).await {
            return Err(to_file_error_io(&error, "mkdir", Some(&parent)));
        }
        if let Some(result) = abort_result::<()>(&signal, Some(&resolved)) {
            return result;
        }
        let bytes = match content {
            FileContent::Text(text) => text.into_bytes(),
            FileContent::Bytes(bytes) => bytes,
        };
        let opened = tokio::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&resolved)
            .await;
        match opened {
            Ok(mut file) => {
                if let Err(error) = file.write_all(&bytes).await {
                    return Err(to_file_error_io_fd(&error, "write", Some(&resolved)));
                }
                // `tokio::fs::File` 的写入是缓冲的；`Task::appendFile` 在返回时数据已经可见。
                if let Err(error) = file.flush().await {
                    return Err(to_file_error_io_fd(&error, "write", Some(&resolved)));
                }
                match abort_result::<()>(&signal, Some(&resolved)) {
                    Some(result) => result,
                    None => Ok(()),
                }
            }
            Err(error) => Err(to_file_error_io(&error, "open", Some(&resolved))),
        }
    }

    async fn truncate_file(
        &self,
        path: &str,
        size: u64,
        context: &dyn Context,
    ) -> Result<(), FileError> {
        let resolved = resolve_path(self.cwd(), path);
        let signal = context.abort_signal();
        if let Some(result) = abort_result::<()>(&signal, Some(&resolved)) {
            return result;
        }
        // `r+` 语义：文件必须已存在（缺失是 `open ... ENOENT`），不会顺手创建。上限与
        // TS 的 `Number.isSafeInteger` 对齐；`u64` 无法表达负数，所以只查上界。
        if size > MAX_SAFE_INTEGER {
            return Err(FileError::new(
                FileErrorCode::Invalid,
                "File size must be a non-negative safe integer",
            )
            .with_path(&resolved));
        }
        let file = tokio::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&resolved)
            .await;
        let file = match file {
            Ok(file) => file,
            Err(error) => return Err(to_file_error_io(&error, "open", Some(&resolved))),
        };
        let truncate = file.set_len(size).await;
        let outcome = match truncate {
            Ok(()) => match abort_result::<()>(&signal, Some(&resolved)) {
                Some(result) => result,
                None => Ok(()),
            },
            Err(error) => Err(to_file_error_io_fd(&error, "ftruncate", Some(&resolved))),
        };
        drop(file);
        outcome
    }

    async fn flush_file(&self, path: &str, context: &dyn Context) -> Result<(), FileError> {
        let resolved = resolve_path(self.cwd(), path);
        let signal = context.abort_signal();
        if let Some(result) = abort_result::<()>(&signal, Some(&resolved)) {
            return result;
        }
        let file = tokio::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&resolved)
            .await;
        let file = match file {
            Ok(file) => file,
            Err(error) => return Err(to_file_error_io(&error, "open", Some(&resolved))),
        };
        let outcome = match file.metadata().await {
            Ok(metadata) if metadata.is_dir() => {
                // POSIX 拒绝以写方式打开目录；Windows 会打开，所以显式检查。
                Err(FileError::new(FileErrorCode::IsDirectory, "Is a directory")
                    .with_path(&resolved))
            }
            Ok(_) => match file.sync_all().await {
                Ok(()) => match abort_result::<()>(&signal, Some(&resolved)) {
                    Some(result) => result,
                    None => Ok(()),
                },
                Err(error) => Err(to_file_error_io_fd(&error, "fsync", Some(&resolved))),
            },
            Err(error) => Err(to_file_error_io_fd(&error, "fstat", Some(&resolved))),
        };
        drop(file);
        outcome
    }

    async fn rename_file(
        &self,
        source_path: &str,
        destination_path: &str,
        context: &dyn Context,
    ) -> Result<(), FileError> {
        let source = resolve_path(self.cwd(), source_path);
        let destination = resolve_path(self.cwd(), destination_path);
        if let Some(result) = abort_result::<()>(&context.abort_signal(), Some(&destination)) {
            return result;
        }
        match rename(&source, &destination).await {
            Ok(()) => Ok(()),
            // Node 的双路径消息：`rename '<source>' -> '<destination>'`。
            Err(error) => Err(to_file_error_io_between(
                &error,
                "rename",
                &source,
                &destination,
            )),
        }
    }

    async fn file_info(&self, path: &str, context: &dyn Context) -> Result<FileInfo, FileError> {
        let resolved = resolve_path(self.cwd(), path);
        let signal = context.abort_signal();
        if let Some(result) = abort_result::<FileInfo>(&signal, Some(&resolved)) {
            return result;
        }
        match tokio::fs::symlink_metadata(&resolved).await {
            Ok(metadata) => file_info_from_metadata(&resolved, &metadata),
            Err(error) => Err(to_file_error_io(&error, "lstat", Some(&resolved))),
        }
    }

    async fn list_dir(
        &self,
        path: &str,
        context: &dyn Context,
    ) -> Result<Vec<FileInfo>, FileError> {
        let resolved = resolve_path(self.cwd(), path);
        let signal = context.abort_signal();
        if let Some(result) = abort_result::<Vec<FileInfo>>(&signal, Some(&resolved)) {
            return result;
        }
        // 与 `NodeDirReader::next` 的差异：这里任何一条 `lstat` 失败（包括枚举与
        // lstat 之间被删的 ENOENT）都会让整个列表失败；不支持的条目类型仍被跳过。
        let mut directory = match tokio::fs::read_dir(&resolved).await {
            Ok(directory) => directory,
            Err(error) => return Err(to_file_error_io(&error, "scandir", Some(&resolved))),
        };
        let mut infos: Vec<FileInfo> = Vec::new();
        loop {
            let entry = match directory.next_entry().await {
                Ok(Some(entry)) => entry,
                Ok(None) => break,
                Err(error) => return Err(to_file_error_io(&error, "scandir", Some(&resolved))),
            };
            if let Some(result) = abort_result::<Vec<FileInfo>>(&signal, Some(&resolved)) {
                return result;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let entry_path = platform_resolve(&[&resolved, &name], &process_cwd());
            match tokio::fs::symlink_metadata(&entry_path).await {
                Ok(metadata) => {
                    if let Ok(info) = file_info_from_metadata(&entry_path, &metadata) {
                        infos.push(info);
                    }
                }
                Err(error) => return Err(to_file_error_io(&error, "lstat", Some(&entry_path))),
            }
        }
        Ok(infos)
    }

    // TS 的 `NodeExecutionEnv` 没有 `listFiles`；trait 的默认实现返回同样的
    // `not_supported` + "listFiles is not supported by this environment"。

    async fn open_dir_reader(
        &self,
        path: &str,
        context: &dyn Context,
    ) -> Result<Arc<dyn DirReader>, FileError> {
        let resolved = resolve_path(self.cwd(), path);
        let signal = context.abort_signal();
        if let Some(result) = abort_result::<Arc<dyn DirReader>>(&signal, Some(&resolved)) {
            return result;
        }
        match tokio::fs::read_dir(&resolved).await {
            Ok(directory) => {
                if let Some(result) = abort_result::<Arc<dyn DirReader>>(&signal, Some(&resolved)) {
                    drop(directory);
                    return result;
                }
                Ok(Arc::new(NodeDirReader::new(directory, resolved)))
            }
            // TS 用 `opendir`。
            Err(error) => Err(to_file_error_io(&error, "opendir", Some(&resolved))),
        }
    }

    async fn watch(
        &self,
        targets: &[WatchTarget],
        on_change: WatchCallback,
        context: &dyn Context,
    ) -> Result<Arc<dyn FileWatcher>, FileError> {
        if let Some(result) = abort_result::<Arc<dyn FileWatcher>>(&context.abort_signal(), None) {
            return result;
        }
        // 解析器捕获的是**创建 watcher 时**的 cwd：之后再 `set_cwd` 不会改变已有
        // watcher 观察的目标，新目标需要重新调用 `watch`。
        let cwd = self.cwd().to_owned();
        let resolver = Arc::new(move |path: &str| resolve_path(&cwd, path));
        let watcher =
            match NodeFileWatcher::open(targets, resolver, on_change, &self.watch_options).await {
                Ok(watcher) => watcher,
                Err(error) => return Err(error),
            };
        if let Some(result) = abort_result::<Arc<dyn FileWatcher>>(&context.abort_signal(), None) {
            watcher.close(context).await;
            return result;
        }
        Ok(Arc::new(watcher))
    }

    async fn canonical_path(&self, path: &str, context: &dyn Context) -> Result<String, FileError> {
        let resolved = resolve_path(self.cwd(), path);
        let signal = context.abort_signal();
        if let Some(result) = abort_result::<String>(&signal, Some(&resolved)) {
            return result;
        }
        match tokio::fs::canonicalize(&resolved).await {
            Ok(path) => Ok(path.to_string_lossy().into_owned()),
            Err(error) => Err(to_file_error_io(&error, "realpath", Some(&resolved))),
        }
    }

    async fn exists(&self, path: &str, context: &dyn Context) -> Result<bool, FileError> {
        // 由 `file_info`（lstat）实现：只有 `not_found` 映射为 false，权限不足等错误
        // 照常向上返回，不会把“读不到”误报成“不存在”。
        match self.file_info(path, context).await {
            Ok(_) => Ok(true),
            Err(error) if error.code == FileErrorCode::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    async fn create_dir(
        &self,
        path: &str,
        options: Option<&CreateDirOptions>,
        context: &dyn Context,
    ) -> Result<(), FileError> {
        let resolved = resolve_path(self.cwd(), path);
        let signal = context.abort_signal();
        if let Some(result) = abort_result::<()>(&signal, Some(&resolved)) {
            return result;
        }
        // `recursive` 默认 true（TS: `options?.recursive ?? true`），因此默认会补建
        // 缺失的父目录；`create_dir` 在目标已存在时报 EEXIST，`create_dir_all` 不报。
        let recursive = options
            .and_then(|options| options.recursive)
            .unwrap_or(true);
        let outcome = if recursive {
            tokio::fs::create_dir_all(&resolved).await
        } else {
            tokio::fs::create_dir(&resolved).await
        };
        match outcome {
            Ok(()) => Ok(()),
            Err(error) => Err(to_file_error_io(&error, "mkdir", Some(&resolved))),
        }
    }

    async fn remove(
        &self,
        path: &str,
        options: Option<&RemoveOptions>,
        context: &dyn Context,
    ) -> Result<(), FileError> {
        let resolved = resolve_path(self.cwd(), path);
        let signal = context.abort_signal();
        if let Some(result) = abort_result::<()>(&signal, Some(&resolved)) {
            return result;
        }
        // 默认 `recursive = false`、`force = false`（与 `fs.rm` 一致）。注意目录在
        // 非递归模式下即使 `force: true` 也报错，理由见 `remove_path` 的文档。
        let recursive = options
            .and_then(|options| options.recursive)
            .unwrap_or(false);
        let force = options.and_then(|options| options.force).unwrap_or(false);
        remove_path(&resolved, recursive, force).await
    }

    async fn create_temp_dir(
        &self,
        prefix: Option<&str>,
        context: &dyn Context,
    ) -> Result<String, FileError> {
        if let Some(result) = abort_result::<String>(&context.abort_signal(), None) {
            return result;
        }
        let prefix = prefix.unwrap_or("tmp-");
        create_temp_dir_in(&temp_dir(), prefix)
    }

    async fn create_temp_file(
        &self,
        options: Option<&CreateTempFileOptions>,
        context: &dyn Context,
    ) -> Result<String, FileError> {
        // 先用固定的 `tmp-` 前缀建一个唯一目录，再在目录里建文件。所以
        // 返回路径的父目录一定是新目录，而不是系统 tmpdir 本身；文件名由 UUID v4 拼成。
        let directory = self.create_temp_dir(Some("tmp-"), context).await?;
        let prefix = options
            .and_then(|options| options.prefix.as_deref())
            .unwrap_or("");
        let suffix = options
            .and_then(|options| options.suffix.as_deref())
            .unwrap_or("");
        let name = format!("{prefix}{}{suffix}", uuid::Uuid::new_v4());
        let file_path = platform_join(&[&directory, &name]);
        // TS 用 `writeFile(filePath, "")`。
        match tokio::fs::File::create(&file_path).await {
            Ok(_file) => Ok(file_path),
            Err(error) => Err(to_file_error_io(&error, "open", Some(&file_path))),
        }
    }

    async fn cleanup(&self, context: &dyn Context) {
        NodeExecutionEnv::cleanup(self, context).await;
    }
}
