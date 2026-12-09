use std::sync::Arc;

use crate::remote::context::Context;
use crate::remote::env::{
    BinaryReader, CreateDirOptions, CreateTempFileOptions, DirReader, FileContent, FileError,
    FileErrorCode, FileInfo, FileListing, FileSystem, FileWatcher, ListFilesOptions,
    OpenBinaryReaderOptions, ReadTextLinesOptions, RemoveOptions, TextLineReader, WatchCallback,
    WatchTarget,
};
use async_trait::async_trait;
use serde_json::Value;

use crate::remote::connection::{Json, RequestOptions};
use crate::remote::errors::{EnvError, abort_result, to_file_error};
use crate::remote::list_files::list_files_over;
use crate::remote::watch::RemoteWatcher;

use super::metadata::to_info;
use super::paths::path_join;
use super::read::ReadFileResult;
use super::{AbortCheck, MAX_SAFE_INTEGER, RemoteExecutionEnv, lock, random_uuid, remote_path};

// FileSystem 中带路径的异步操作大多经 `file_op` 完成路径解析、abort 检查与 `to_file_error`
// 映射（错误路径通常是解析后的远端路径）。`id`/`cwd`/`set_cwd` 是同步方法；`list_files` 只做
// `resolve` 后交给 `list_files_over`；`cleanup` 只调用 `cleanup_running`；`absolute_path`、
// `join_path`、`rename_file`、`create_temp_dir`/`create_temp_file` 与 `watch` 也各自处理路径
// 与错误归属，都不经过 `file_op`。下面只在方法有额外语义（默认值、校验、句柄关闭、错误归属）
// 时单独说明。

#[async_trait]
impl FileSystem for RemoteExecutionEnv {
    fn id(&self) -> &str {
        &self.id
    }

    /// `set_cwd` 的覆盖值优先；否则返回构造时的 cwd。
    fn cwd(&self) -> &str {
        if let Some(cwd) = *lock(&self.cwd_override) {
            return cwd;
        }
        &self.cwd
    }

    fn set_cwd(&self, cwd: String) {
        // `cwd()` 返回 `&str`（冻结的 trait 签名），因此旧值必须保持存活；每次设置泄漏一个
        // 小字符串。`set_cwd` 在实际使用中很少调用。
        *lock(&self.cwd_override) = Some(Box::leak(cwd.into_boxed_str()));
    }

    async fn absolute_path(&self, path: &str, _context: &dyn Context) -> Result<String, FileError> {
        // 走完整的 resolve（`~`、`file://`、绝对路径规范化）；失败时错误归属原始输入路径。
        match self.resolve(path).await {
            Ok(resolved) => Ok(resolved),
            Err(error) => Err(to_file_error(EnvError::Remote(error), Some(path))),
        }
    }

    async fn join_path(
        &self,
        parts: &[String],
        _context: &dyn Context,
    ) -> Result<String, FileError> {
        // 只做平台相关的拼接，不展开 `~`/`file://`，也不把相对结果变成绝对路径。
        let result = async {
            let flavor = remote_path(&self.connection)
                .await
                .map_err(EnvError::Remote)?;
            let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
            Ok(path_join(flavor, &parts))
        }
        .await;
        // The error path does not pass a fallback path (FileError.path stays None).
        result.map_err(|error| to_file_error(error, None))
    }

    async fn read_text_file(&self, path: &str, context: &dyn Context) -> Result<String, FileError> {
        // `encoding = true` 时 `read_file` 的每个分支都返回 Text；Bytes 分支只是防御性兜底，
        // 用整块宽松解码（非法序列变 U+FFFD，保留 BOM）。
        match self.read_file(path, true, context).await? {
            ReadFileResult::Text(text) => Ok(text),
            ReadFileResult::Bytes(bytes) => Ok(crate::remote::decode_utf8_lossy(&bytes)),
        }
    }

    async fn open_text_line_reader(
        &self,
        path: &str,
        context: &dyn Context,
    ) -> Result<Arc<dyn TextLineReader>, FileError> {
        self.open_text_reader(path, context).await
    }

    async fn read_text_lines(
        &self,
        path: &str,
        options: Option<&ReadTextLinesOptions>,
        context: &dyn Context,
    ) -> Result<Vec<String>, FileError> {
        // `maxLines == 0`：不打开文件直接返回空。
        if options
            .and_then(|options| options.max_lines)
            .is_some_and(|max_lines| max_lines == 0)
        {
            return Ok(Vec::new());
        }
        let reader = self.open_text_line_reader(path, context).await?;
        let result = async {
            let mut lines = Vec::new();
            loop {
                if options
                    .and_then(|options| options.max_lines)
                    .is_some_and(|max_lines| lines.len() >= max_lines)
                {
                    break;
                }
                match reader.read_line(context).await {
                    Ok(Some(line)) => lines.push(line.text),
                    Ok(None) => break,
                    Err(error) => return Err(error),
                }
            }
            Ok(lines)
        }
        .await;
        // 成功、读取错误或整体中止都要关闭 reader。
        reader.close(context).await;
        result
    }

    async fn read_binary_file(
        &self,
        path: &str,
        context: &dyn Context,
    ) -> Result<Vec<u8>, FileError> {
        // `encoding = false` 时不会返回 Text；Text 分支只是类型兜底。
        match self.read_file(path, false, context).await? {
            ReadFileResult::Bytes(bytes) => Ok(bytes),
            ReadFileResult::Text(text) => Ok(text.into_bytes()),
        }
    }

    async fn open_binary_reader(
        &self,
        path: &str,
        options: Option<&OpenBinaryReaderOptions>,
        context: &dyn Context,
    ) -> Result<Arc<dyn BinaryReader>, FileError> {
        self.open_remote_binary_reader(path, options, context).await
    }

    async fn write_file(
        &self,
        path: &str,
        content: FileContent,
        context: &dyn Context,
    ) -> Result<(), FileError> {
        self.write_content(path, content_bytes(content), false, context)
            .await
    }

    async fn append_file(
        &self,
        path: &str,
        content: FileContent,
        context: &dyn Context,
    ) -> Result<(), FileError> {
        self.write_content(path, content_bytes(content), true, context)
            .await
    }

    async fn truncate_file(
        &self,
        path: &str,
        size: u64,
        context: &dyn Context,
    ) -> Result<(), FileError> {
        // `truncate` 既可截断也可扩展文件（daemon 侧用 `set_len`）；请求不带 signal，中止在
        // 完成后才通过 `AbortCheck::Both` 观察。
        self.file_op(
            path,
            context,
            |resolved| {
                Box::pin(async move {
                    // `!Number.isSafeInteger(size) || size < 0`：`2^53` 以上的值在 Rust 可达。
                    if size > MAX_SAFE_INTEGER {
                        return Err(EnvError::File(
                            FileError::new(
                                FileErrorCode::Invalid,
                                "File size must be a non-negative safe integer",
                            )
                            .with_path(resolved.clone()),
                        ));
                    }
                    let mut json = Json::new();
                    json.insert("path".to_owned(), Value::String(resolved));
                    json.insert("size".to_owned(), Value::from(size));
                    self.connection
                        .request("truncate", json, RequestOptions::default())
                        .await
                        .map_err(EnvError::Remote)?;
                    Ok(())
                })
            },
            AbortCheck::Both,
        )
        .await
    }

    async fn flush_file(&self, path: &str, context: &dyn Context) -> Result<(), FileError> {
        // 对远端路径做 fsync；请求不带 signal，操作完成后才检查 abort（`AbortCheck::Both`）。
        self.file_op(
            path,
            context,
            |resolved| {
                Box::pin(async move {
                    let mut json = Json::new();
                    json.insert("path".to_owned(), Value::String(resolved));
                    self.connection
                        .request("fsync", json, RequestOptions::default())
                        .await
                        .map_err(EnvError::Remote)?;
                    Ok(())
                })
            },
            AbortCheck::Both,
        )
        .await
    }

    async fn rename_file(
        &self,
        source_path: &str,
        destination_path: &str,
        context: &dyn Context,
    ) -> Result<(), FileError> {
        // 两个路径分别解析；注意目的路径解析失败时错误归属**源**路径，而 abort 检查用的是
        // 目的路径。请求字段是 `path` + `to`，daemon 的错误统一归属源路径。
        let source = match self.resolve(source_path).await {
            Ok(resolved) => resolved,
            Err(error) => {
                return Err(to_file_error(EnvError::Remote(error), Some(source_path)));
            }
        };
        let destination = match self.resolve(destination_path).await {
            Ok(resolved) => resolved,
            Err(error) => {
                return Err(to_file_error(EnvError::Remote(error), Some(source_path)));
            }
        };
        let signal = context.abort_signal();
        if let Some(aborted) = abort_result::<()>(signal.as_ref(), Some(&destination)) {
            return aborted;
        }
        let mut json = Json::new();
        json.insert("path".to_owned(), Value::String(source.clone()));
        json.insert("to".to_owned(), Value::String(destination));
        match self
            .connection
            .request("rename", json, RequestOptions::default())
            .await
        {
            Ok(_) => Ok(()),
            // Note: the error is reported against the source path.
            Err(error) => Err(to_file_error(EnvError::Remote(error), Some(&source))),
        }
    }

    async fn file_info(&self, path: &str, context: &dyn Context) -> Result<FileInfo, FileError> {
        // lstat 不跟随最后一个符号链接（daemon 的 `lstat`），再用远端平台计算 basename；
        // abort 只在请求前检查。
        self.file_op(
            path,
            context,
            |resolved| {
                Box::pin(async move {
                    let mut json = Json::new();
                    json.insert("path".to_owned(), Value::String(resolved.clone()));
                    let reply = self
                        .connection
                        .request("lstat", json, RequestOptions::default())
                        .await
                        .map_err(EnvError::Remote)?;
                    let flavor = remote_path(&self.connection)
                        .await
                        .map_err(EnvError::Remote)?;
                    Ok(to_info(&resolved, &Value::Object(reply.json), flavor)?)
                })
            },
            AbortCheck::Before,
        )
        .await
    }

    async fn list_dir(
        &self,
        path: &str,
        context: &dyn Context,
    ) -> Result<Vec<FileInfo>, FileError> {
        // 把 signal 带进 `list_dir_impl`：分页读完后在逐条目循环里用它检查中止。
        let signal = context.abort_signal();
        self.file_op(
            path,
            context,
            |resolved| {
                let signal = signal.clone();
                Box::pin(async move { self.list_dir_impl(&resolved, signal.as_ref()).await })
            },
            AbortCheck::Before,
        )
        .await
    }

    async fn list_files(
        &self,
        path: &str,
        options: Option<&ListFilesOptions>,
        context: &dyn Context,
    ) -> Result<FileListing, FileError> {
        // 递归列表由 `list_files_over` 实现（参数校验、能力探测与 abort 都在那里）；这里只
        // 负责把路径解析成远端的绝对路径。
        let resolved = match self.resolve(path).await {
            Ok(resolved) => resolved,
            Err(error) => return Err(to_file_error(EnvError::Remote(error), Some(path))),
        };
        list_files_over(&self.connection, &resolved, options, context).await
    }

    async fn open_dir_reader(
        &self,
        path: &str,
        context: &dyn Context,
    ) -> Result<Arc<dyn DirReader>, FileError> {
        self.open_directory_reader(path, context).await
    }

    async fn canonical_path(&self, path: &str, context: &dyn Context) -> Result<String, FileError> {
        // daemon 的 realpath 结果原样返回；回复缺 `path` 时得到空字符串（不报错）。
        self.file_op(
            path,
            context,
            |resolved| {
                Box::pin(async move {
                    let mut json = Json::new();
                    json.insert("path".to_owned(), Value::String(resolved));
                    let reply = self
                        .connection
                        .request("realpath", json, RequestOptions::default())
                        .await
                        .map_err(EnvError::Remote)?;
                    Ok(reply
                        .json
                        .get("path")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned())
                })
            },
            AbortCheck::Before,
        )
        .await
    }

    async fn exists(&self, path: &str, context: &dyn Context) -> Result<bool, FileError> {
        // `NotFound` → false；其它错误（权限、连接失败）照常返回，不吞掉。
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
        // `recursive` 默认 **true**（与 remove 相反），字段总会发送。
        let recursive = options
            .and_then(|options| options.recursive)
            .unwrap_or(true);
        self.file_op(
            path,
            context,
            |resolved| {
                Box::pin(async move {
                    let mut json = Json::new();
                    json.insert("path".to_owned(), Value::String(resolved));
                    json.insert("recursive".to_owned(), Value::Bool(recursive));
                    self.connection
                        .request("mkdir", json, RequestOptions::default())
                        .await
                        .map_err(EnvError::Remote)?;
                    Ok(())
                })
            },
            AbortCheck::Before,
        )
        .await
    }

    async fn remove(
        &self,
        path: &str,
        options: Option<&RemoveOptions>,
        context: &dyn Context,
    ) -> Result<(), FileError> {
        // 两个选项默认都是 false，字段总会发送。
        let recursive = options
            .and_then(|options| options.recursive)
            .unwrap_or(false);
        let force = options.and_then(|options| options.force).unwrap_or(false);
        self.file_op(
            path,
            context,
            |resolved| {
                Box::pin(async move {
                    let mut json = Json::new();
                    json.insert("path".to_owned(), Value::String(resolved));
                    json.insert("recursive".to_owned(), Value::Bool(recursive));
                    json.insert("force".to_owned(), Value::Bool(force));
                    self.connection
                        .request("rm", json, RequestOptions::default())
                        .await
                        .map_err(EnvError::Remote)?;
                    Ok(())
                })
            },
            AbortCheck::Before,
        )
        .await
    }

    async fn create_temp_dir(
        &self,
        prefix: Option<&str>,
        context: &dyn Context,
    ) -> Result<String, FileError> {
        // 先检查 abort（没有 path）。目录名的前缀是 `prefix`，默认 `"tmp-"`，拼在远端的
        // tmpdir 下；daemon 的 mkdtemp 会在前缀后追加六个随机字符并返回实际路径。
        let signal = context.abort_signal();
        // `abortResult<string>(context.abortSignal)`：没有 path。
        if let Some(aborted) = abort_result::<String>(signal.as_ref(), None) {
            return aborted;
        }
        let result = async {
            let info = self.connection.info().await.map_err(EnvError::Remote)?;
            let flavor = remote_path(&self.connection)
                .await
                .map_err(EnvError::Remote)?;
            let mut json = Json::new();
            json.insert(
                "path".to_owned(),
                Value::String(path_join(flavor, &[&info.tmpdir, prefix.unwrap_or("tmp-")])),
            );
            let reply = self
                .connection
                .request("mkdtemp", json, RequestOptions::default())
                .await
                .map_err(EnvError::Remote)?;
            Ok(reply
                .json
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned())
        }
        .await;
        result.map_err(|error| to_file_error(error, None))
    }

    async fn create_temp_file(
        &self,
        options: Option<&CreateTempFileOptions>,
        context: &dyn Context,
    ) -> Result<String, FileError> {
        // 先在远端建一个临时目录（失败直接返回），再在其中用 `prefix + UUID + suffix` 建文件。
        // `write` 显式 `parents: false`，不会自动创建父目录。
        let dir = self.create_temp_dir(Some("tmp-"), context).await?;
        let mut file_path = String::new();
        let result = async {
            let flavor = remote_path(&self.connection)
                .await
                .map_err(EnvError::Remote)?;
            let name = format!(
                "{}{}{}",
                options
                    .and_then(|options| options.prefix.clone())
                    .unwrap_or_default(),
                random_uuid(),
                options
                    .and_then(|options| options.suffix.clone())
                    .unwrap_or_default()
            );
            file_path = path_join(flavor, &[&dir, &name]);
            // Node's `writeFile(filePath, "")`, which does not create parents.
            let mut json = Json::new();
            json.insert("path".to_owned(), Value::String(file_path.clone()));
            json.insert("append".to_owned(), Value::Bool(false));
            json.insert("parents".to_owned(), Value::Bool(false));
            self.connection
                .request(
                    "write",
                    json,
                    RequestOptions {
                        payload: Some(Vec::new()),
                        ..RequestOptions::default()
                    },
                )
                .await
                .map_err(EnvError::Remote)?;
            Ok(file_path.clone())
        }
        .await;
        // 错误归属刚拼出的文件路径；若在取远端平台时就失败（`file_path` 还是空串），
        // fallback path 也会是空串。
        result.map_err(|error| to_file_error(error, Some(&file_path)))
    }

    async fn watch(
        &self,
        targets: &[WatchTarget],
        on_change: WatchCallback,
        context: &dyn Context,
    ) -> Result<Arc<dyn FileWatcher>, FileError> {
        // 每个 target 的 path 先逐个解析（`~`/file URL/相对路径），解析后再检查一次 abort；
        // watcher 建立后再检查一次，已中止则先 close。错误不带 fallback path。
        let signal = context.abort_signal();
        if let Some(aborted) = abort_result::<Arc<dyn FileWatcher>>(signal.as_ref(), None) {
            return aborted;
        }
        let result = async {
            let mut resolved = Vec::with_capacity(targets.len());
            for target in targets {
                let mut target = target.clone();
                target.path = self.resolve(&target.path).await.map_err(EnvError::Remote)?;
                resolved.push(target);
            }
            if let Some(aborted) = abort_result::<Arc<dyn FileWatcher>>(signal.as_ref(), None) {
                return aborted.map_err(EnvError::File);
            }
            let watcher = RemoteWatcher::open(
                Arc::clone(&self.connection),
                resolved,
                on_change,
                self.watch_options.clone(),
            )
            .await
            .map_err(EnvError::Remote)?;
            if let Some(aborted) = abort_result::<Arc<dyn FileWatcher>>(signal.as_ref(), None) {
                watcher.close().await;
                return aborted.map_err(EnvError::File);
            }
            Ok(Arc::new(watcher) as Arc<dyn FileWatcher>)
        }
        .await;
        // No fallback path, even though `#resolve` knows one.
        result.map_err(|error| to_file_error(error, None))
    }

    async fn cleanup(&self, _context: &dyn Context) {
        // `FileSystem::cleanup` 与 `Shell::cleanup` 做同一件事：杀死本环境启动的仍在运行
        // 的命令（不会动 daemon 上的其他命令）。
        self.cleanup_running();
    }
}

fn content_bytes(content: FileContent) -> Vec<u8> {
    match content {
        FileContent::Text(text) => text.into_bytes(),
        FileContent::Bytes(bytes) => bytes,
    }
}
