use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::remote::context::{AbortSignal, Context};
use crate::remote::env::path::PathFlavor;
use crate::remote::env::{DirPage, DirReader, FileError, FileErrorCode, FileInfo};
use async_trait::async_trait;
use serde_json::Value;

use crate::remote::connection::{Json, RemoteError, RequestOptions};
use crate::remote::errors::{EnvError, abort_result, to_file_error};

use super::handle::Handle;
use super::metadata::to_info;
use super::paths::path_resolve;
use super::{AbortCheck, MAX_SAFE_INTEGER, RemoteExecutionEnv, remote_path};

/// `readdir` 的一个条目：daemon 要么给 `info`（lstat 成功），要么给 `error`（lstat 失败）。
///
/// `raw` 只在名字不是合法 UTF-8、解码会丢信息时出现，保存原始字节供 POSIX 排序使用。
#[derive(Debug, Clone)]
struct RemoteDirEntry {
    name: String,
    raw: Option<Vec<u8>>,
    info: Option<Value>,
    error: Option<Value>,
}

/// 宽松解析 `entries` 数组，保持 daemon 给的顺序。
///
/// `entries` 缺失或不是数组时返回空表；单个条目缺 `name` 时用空串，`raw` 只保留数字元素
/// 并截断成 `u8`（daemon 发的是 0..=255）。`info`/`error` 原样保留，由调用方决定如何报告。
fn parse_dir_entries(value: Option<&Value>) -> Vec<RemoteDirEntry> {
    let Some(Value::Array(entries)) = value else {
        return Vec::new();
    };
    entries
        .iter()
        .map(|entry| RemoteDirEntry {
            name: entry
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            raw: entry.get("raw").and_then(Value::as_array).map(|raw| {
                raw.iter()
                    .filter_map(|byte| byte.as_u64().map(|byte| byte as u8))
                    .collect()
            }),
            info: entry.get("info").cloned(),
            error: entry.get("error").cloned(),
        })
        .collect()
}

/// daemon 端已打开目录的分页读取器。
///
/// `done` 记录上一页是否已经到末尾。一页的条目数可能少于请求的
/// `max_entries`：`error` 条目（`ENOENT` 除外）会让整次 `next` 失败，无法识别的类型则被跳过，
/// 所以“条目数”只按能转换的条目计。
struct RemoteDirReader {
    handle: Handle,
    done: AtomicBool,
}

#[async_trait]
impl DirReader for RemoteDirReader {
    async fn next(&self, max_entries: usize, context: &dyn Context) -> Result<DirPage, FileError> {
        // 检查顺序：abort → closed → maxEntries；之后按页读，直到凑够条目或 done。
        let path = &self.handle.path;
        let signal = context.abort_signal();
        if let Some(aborted) = abort_result::<DirPage>(signal.as_ref(), Some(path)) {
            return aborted;
        }
        if self.handle.is_closed() {
            return Err(
                FileError::new(FileErrorCode::Invalid, "Directory reader is closed")
                    .with_path(path),
            );
        }
        // `!Number.isSafeInteger(maxEntries) || maxEntries <= 0`。
        if max_entries == 0 || (max_entries as u64) > MAX_SAFE_INTEGER {
            return Err(FileError::new(
                FileErrorCode::Invalid,
                "maxEntries must be a positive safe integer",
            )
            .with_path(path));
        }
        let result = async {
            let flavor = remote_path(&self.handle.connection)
                .await
                .map_err(EnvError::Remote)?;
            let mut entries: Vec<FileInfo> = Vec::new();
            // Like `NodeDirReader`, count only entries that are part of the listing.
            while !self.done.load(Ordering::SeqCst) && entries.len() < max_entries {
                let mut json = Json::new();
                json.insert("max".to_owned(), Value::from(max_entries - entries.len()));
                // TS 的 `#handle.request("readdir", …)` 不带 signal：abort 只在每页之后检查。
                let reply = self
                    .handle
                    .request("readdir", json, None, None)
                    .await
                    .map_err(EnvError::Remote)?;
                if let Some(aborted) = abort_result::<DirPage>(signal.as_ref(), Some(path)) {
                    return aborted.map_err(EnvError::File);
                }
                let reply_json = Value::Object(reply.json);
                for entry in parse_dir_entries(reply_json.get("entries")) {
                    let entry_path = path_resolve(flavor, &[path, &entry.name]);
                    if let Some(error) = &entry.error {
                        let error = match error {
                            Value::Object(fields) => RemoteError::new(fields.clone()),
                            other => {
                                return Err(EnvError::File(
                                    FileError::new(FileErrorCode::Unknown, other.to_string())
                                        .with_path(entry_path),
                                ));
                            }
                        };
                        // Removed between enumeration and lstat: not part of the listing any more.
                        if error.code == "ENOENT" {
                            continue;
                        }
                        return Err(EnvError::File(to_file_error(
                            EnvError::Remote(error),
                            Some(&entry_path),
                        )));
                    }
                    if let Some(info) = &entry.info
                        && let Ok(info) = to_info(&entry_path, info, flavor)
                    {
                        entries.push(info);
                    }
                }
                // done 只在本页全部处理完后更新；条目错误会让 next 提前返回，按 trait 约定
                // 调用方应关闭这个 reader。
                self.done.store(
                    reply_json.get("done") == Some(&Value::Bool(true)),
                    Ordering::SeqCst,
                );
            }
            Ok(DirPage {
                entries,
                done: self.done.load(Ordering::SeqCst),
            })
        }
        .await;
        result.map_err(|error| to_file_error(error, Some(path)))
    }

    async fn close(&self, _context: &dyn Context) {
        self.handle.close().await;
    }
}

impl RemoteExecutionEnv {
    /// `readdir` + `lstat` 的整目录列表：打开目录句柄，按每页 1000 条读到 `done`，关闭句柄，
    /// 然后在**客户端**按 libuv 顺序排序（仅 POSIX），最后把条目转换成 [`FileInfo`]。
    ///
    /// 与 `RemoteDirReader::next` 的差异：这里不跳过 `ENOENT` 条目——任何条目错误都会让整次
    /// `list_dir` 失败，并归属到该条目路径；无法识别的类型仍然跳过。
    ///
    /// abort 只在拿到全部分页、逐条目转换时检查（`readdir` 请求不带 signal），因此大目录的
    /// 枚举阶段不会被中止；空目录时甚至不会观察 abort。句柄在正常返回与错误返回路径上都会
    /// 关闭（包括 future 被取消）。
    pub(super) async fn list_dir_impl(
        &self,
        resolved: &str,
        signal: Option<&AbortSignal>,
    ) -> Result<Vec<FileInfo>, EnvError> {
        let handle = self.open_directory_handle(resolved.to_owned()).await?;
        let mut entries: Vec<RemoteDirEntry> = Vec::new();
        // TS 的 `try { … } finally { await handle.close(); }`：念完目录（或中途失败）都要关掉
        // daemon 端的 handle，否则它的表项与文件描述符会留到 session 结束。
        let paged: Result<(), EnvError> = async {
            let mut done = false;
            while !done {
                let mut json = Json::new();
                json.insert("max".to_owned(), Value::from(1000));
                let reply = handle
                    .request("readdir", json, None, None)
                    .await
                    .map_err(EnvError::Remote)?;
                let reply = Value::Object(reply.json);
                entries.extend(parse_dir_entries(reply.get("entries")));
                done = reply.get("done") == Some(&Value::Bool(true));
            }
            Ok(())
        }
        .await;
        handle.close().await;
        paged?;
        let flavor = remote_path(&self.connection)
            .await
            .map_err(EnvError::Remote)?;
        // Node's `readdir` fails on any entry it cannot lstat. libuv sorts names by their bytes on
        // POSIX; on Windows it keeps the file system's order, which the daemon reports.
        if flavor == PathFlavor::Posix {
            entries.sort_by_key(dir_entry_key);
        }
        let mut infos = Vec::with_capacity(entries.len());
        for entry in entries {
            // TS: `if (context.abortSignal?.aborted) throw new FileError("aborted", "aborted", resolved);`
            // —— 在**每个条目**前检查，因此 abort 胜过该条目（以及后续条目）的错误。
            if signal.is_some_and(AbortSignal::is_aborted) {
                return Err(EnvError::File(
                    FileError::new(FileErrorCode::Aborted, "aborted")
                        .with_path(resolved.to_owned()),
                ));
            }
            let entry_path = path_resolve(flavor, &[resolved, &entry.name]);
            if let Some(error) = &entry.error {
                let error = match error {
                    Value::Object(fields) => RemoteError::new(fields.clone()),
                    other => {
                        return Err(EnvError::Other(other.to_string()));
                    }
                };
                // TS: `throw toFileError(new RemoteError(entry.error), entryPath)`：错误属于条目，
                // 不是目录。
                return Err(EnvError::File(to_file_error(
                    EnvError::Remote(error),
                    Some(&entry_path),
                )));
            }
            if let Some(info) = &entry.info {
                // TS: `const info = toInfo(entryPath, entry.info!, paths); if (info.ok) infos.push(info.value);`
                // —— 不支持的类型（FIFO、socket、设备）只是被跳过，不让整个列表失败。
                if let Ok(info) = to_info(&entry_path, info, flavor) {
                    infos.push(info);
                }
            }
        }
        Ok(infos)
    }

    pub(super) async fn open_directory_reader(
        &self,
        path: &str,
        context: &dyn Context,
    ) -> Result<Arc<dyn DirReader>, FileError> {
        // 打开后再次检查 abort，已中止则关闭 daemon 句柄。
        let opened = self
            .file_op(
                path,
                context,
                |resolved| Box::pin(self.open_directory_handle(resolved)),
                AbortCheck::Before,
            )
            .await?;
        let signal = context.abort_signal();
        if let Some(aborted) =
            abort_result::<Arc<dyn DirReader>>(signal.as_ref(), Some(&opened.path))
        {
            opened.close().await;
            return aborted;
        }
        Ok(Arc::new(RemoteDirReader {
            handle: opened,
            done: AtomicBool::new(false),
        }))
    }

    async fn open_directory_handle(&self, path: String) -> Result<Handle, EnvError> {
        let mut json = Json::new();
        json.insert("path".to_owned(), Value::String(path.clone()));
        let reply = self
            .connection
            .request_with_abandoned_handle("opendir", json, RequestOptions::default())
            .await
            .map_err(EnvError::Remote)?;
        Ok(Handle::from_reply(&self.connection, path, reply).0)
    }
}

/// 排序键：优先用 daemon 给的原始名字字节（`raw`，libuv 在 POSIX 上按字节排序），缺失时
/// 退回解码后名字的 UTF-8 字节。
fn dir_entry_key(entry: &RemoteDirEntry) -> Vec<u8> {
    match &entry.raw {
        Some(raw) => raw.clone(),
        None => entry.name.as_bytes().to_vec(),
    }
}
