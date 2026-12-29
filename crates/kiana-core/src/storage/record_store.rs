//! 通用 JSON 记录存储：跨进程串行化的读改写 + 乐观并发。
//!
//! cron 的 `pending_slot`、`next_run_at`、execution 账本与 delivery claim 需要
//! 跨进程串行化与比较后再写（CAS）。
//!
//! - 目录布局 `<root>/<collection>/<id>.json`，写入走临时文件 + `rename`，崩溃不会留下
//!   半个 JSON；
//! - 每个操作持 `<root>/.lock` 的跨平台文件锁，跨进程串行化；
//! - [`JsonRecordStore::compare_and_swap`] 仅更新已存在的版本化记录，
//!   [`JsonRecordStore::create_if_absent`] 仅创建缺失的记录；
//! - [`JsonRecordStore::update`] 在锁内读改写，供没有 version 字段的派生状态
//!   （例如 delivery claim）使用。
//!
//! 异步调用方通过 [`JsonRecordStore::run_blocking`] 把磁盘 I/O 与锁等待交给后台线程。

use std::collections::HashSet;
use std::fs::{self, Metadata};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::file_durability::{
    create_dir_all, is_path_link, lock_file, lock_file_blocking, open_existing_lock, open_lock,
    replace_file, sync_directory,
};

const MAX_SAFE_JSON_INTEGER: u64 = (1 << 53) - 1;
const TEMP_RECORD: &str = ".tmp-record-store";

/// 记录存储错误。
#[derive(Debug, thiserror::Error)]
pub enum JsonRecordStoreError {
    /// I/O 失败。
    #[error("record store I/O error at {path}: {source}")]
    Io {
        /// 路径。
        path: PathBuf,
        /// 底层错误。
        source: std::io::Error,
    },
    /// JSON 解析/序列化失败。
    #[error("record store JSON error at {path}: {source}")]
    Json {
        /// 路径。
        path: PathBuf,
        /// 底层错误。
        source: serde_json::Error,
    },
    /// 记录 id 非法或记录损坏。
    #[error("invalid record at {path}: {message}")]
    Corrupt {
        /// 路径。
        path: PathBuf,
        /// 原因。
        message: String,
    },
}

impl JsonRecordStoreError {
    fn io(path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            source,
        }
    }

    fn json(path: &Path, source: serde_json::Error) -> Self {
        Self::Json {
            path: path.to_path_buf(),
            source,
        }
    }

    fn corrupt(path: &Path, message: impl Into<String>) -> Self {
        Self::Corrupt {
            path: path.to_path_buf(),
            message: message.into(),
        }
    }
}

/// 同一目录下按 collection 分组的 JSON 记录。
#[derive(Clone)]
pub struct JsonRecordStore {
    root: PathBuf,
    background: bool,
    cleaned_collections: Arc<Mutex<HashSet<PathBuf>>>,
}

impl std::fmt::Debug for JsonRecordStore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("JsonRecordStore")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl JsonRecordStore {
    /// 创建根目录与锁文件。
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, JsonRecordStoreError> {
        let root = root.into();
        create_dir_all(&root).map_err(|error| JsonRecordStoreError::io(&root, error))?;
        let lock = root.join(".lock");
        open_lock(&lock).map_err(|error| JsonRecordStoreError::io(&lock, error))?;
        sync_directory(&root.join(".")).map_err(|error| JsonRecordStoreError::io(&root, error))?;
        Ok(Self {
            root,
            background: false,
            cleaned_collections: Arc::default(),
        })
    }

    /// Read one record and a collection together under an existing ledger lock.
    /// Does not create directories, create the lock, or clean temporary files.
    pub fn read_existing_pair<T: DeserializeOwned, U: DeserializeOwned>(
        root: impl Into<PathBuf>,
        collection: &str,
        id: &str,
        other_collection: &str,
    ) -> Result<(Option<T>, Vec<U>), JsonRecordStoreError> {
        let root = root.into();
        let lock_path = root.join(".lock");
        let file = open_existing_lock(&lock_path)
            .map_err(|error| JsonRecordStoreError::io(&lock_path, error))?;
        let _guard =
            lock_file(file).map_err(|error| JsonRecordStoreError::io(&lock_path, error))?;
        let store = Self {
            root,
            background: false,
            cleaned_collections: Arc::default(),
        };
        Ok((
            store.get_unlocked(collection, id)?,
            store.list_unlocked(other_collection)?,
        ))
    }

    /// 在 Tokio 后台线程创建根目录与锁文件。
    pub async fn new_async(root: impl Into<PathBuf>) -> Result<Self, JsonRecordStoreError> {
        let root = root.into();
        let path = root.clone();
        tokio::task::spawn_blocking(move || Self::new(root))
            .await
            .map_err(|error| JsonRecordStoreError::io(&path, io::Error::other(error)))?
    }

    /// 在 Tokio 后台线程运行同步存储操作，并在文件锁竞争时执行有界退避。
    ///
    /// 已开始的操作会运行至结束，即使等待结果的 future 被取消。
    pub async fn run_blocking<T, F>(&self, action: F) -> Result<T, JsonRecordStoreError>
    where
        T: Send + 'static,
        F: FnOnce(&Self) -> Result<T, JsonRecordStoreError> + Send + 'static,
    {
        let background = Self {
            root: self.root.clone(),
            background: true,
            cleaned_collections: Arc::clone(&self.cleaned_collections),
        };
        tokio::task::spawn_blocking(move || action(&background))
            .await
            .map_err(|error| JsonRecordStoreError::io(&self.root, io::Error::other(error)))?
    }

    /// 根目录。
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 准备一个 collection 并清理中断写入留下的临时文件。
    pub fn ensure_collection(&self, collection: &str) -> Result<(), JsonRecordStoreError> {
        self.with_lock(|| {
            let directory = self.collection_dir(collection)?;
            self.prepare_collection(&directory, true)
        })
    }

    fn prepare_collection(
        &self,
        directory: &Path,
        force: bool,
    ) -> Result<(), JsonRecordStoreError> {
        let mut cleaned = self
            .cleaned_collections
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if force || !cleaned.contains(directory) || !directory.is_dir() {
            create_dir_all(directory)
                .map_err(|error| JsonRecordStoreError::io(directory, error))?;
            cleanup_temp_files(directory)?;
            cleaned.insert(directory.to_path_buf());
        }
        Ok(())
    }

    fn collection_dir(&self, collection: &str) -> Result<PathBuf, JsonRecordStoreError> {
        if collection.eq_ignore_ascii_case(".lock") || !is_portable_component(collection) {
            return Err(JsonRecordStoreError::corrupt(
                &self.root,
                format!("collection {collection:?} must be a portable path segment"),
            ));
        }
        let directory = self.root.join(collection);
        check_path_type(&directory, Metadata::is_dir)?;
        Ok(directory)
    }

    fn record_path(&self, collection: &str, id: &str) -> Result<PathBuf, JsonRecordStoreError> {
        let name = format!("{id}.json");
        if matches!(id, "" | "." | "..") || !is_portable_component(&name) {
            return Err(JsonRecordStoreError::corrupt(
                &self.root,
                format!("record id {id:?} must be a portable path segment"),
            ));
        }
        let path = self.collection_dir(collection)?.join(name);
        check_path_type(&path, Metadata::is_file)?;
        Ok(path)
    }

    /// 在跨进程锁内运行 `action`。
    ///
    /// Tokio 线程上的同步调用遇到锁竞争时立即返回 `WouldBlock`。
    /// 需要退避重试的异步调用可使用 [`Self::run_blocking`]。
    pub fn with_lock<T>(
        &self,
        action: impl FnOnce() -> Result<T, JsonRecordStoreError>,
    ) -> Result<T, JsonRecordStoreError> {
        let lock_path = self.root.join(".lock");
        let file =
            open_lock(&lock_path).map_err(|error| JsonRecordStoreError::io(&lock_path, error))?;
        let _guard = if self.background {
            lock_file_blocking(file)
        } else {
            lock_file(file)
        }
        .map_err(|error| JsonRecordStoreError::io(&lock_path, error))?;
        action()
    }

    /// 读取一条记录。
    pub fn get<T: DeserializeOwned>(
        &self,
        collection: &str,
        id: &str,
    ) -> Result<Option<T>, JsonRecordStoreError> {
        self.with_lock(|| self.get_unlocked(collection, id))
    }

    fn get_unlocked<T: DeserializeOwned>(
        &self,
        collection: &str,
        id: &str,
    ) -> Result<Option<T>, JsonRecordStoreError> {
        read_record(&self.record_path(collection, id)?)
    }

    /// 覆盖写入一条记录。
    pub fn put<T: Serialize>(
        &self,
        collection: &str,
        id: &str,
        value: &T,
    ) -> Result<(), JsonRecordStoreError> {
        self.with_lock(|| self.put_unlocked(collection, id, value))
    }

    fn put_unlocked<T: Serialize>(
        &self,
        collection: &str,
        id: &str,
        value: &T,
    ) -> Result<(), JsonRecordStoreError> {
        self.write_record(&self.record_path(collection, id)?, value)
    }

    /// 枚举一个 collection 的全部记录（按 id 排序）。
    pub fn list<T: DeserializeOwned>(
        &self,
        collection: &str,
    ) -> Result<Vec<T>, JsonRecordStoreError> {
        self.with_lock(|| self.list_unlocked(collection))
    }

    fn list_unlocked<T: DeserializeOwned>(
        &self,
        collection: &str,
    ) -> Result<Vec<T>, JsonRecordStoreError> {
        let directory = self.collection_dir(collection)?;
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(JsonRecordStoreError::io(&directory, error)),
        };
        let mut paths = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| JsonRecordStoreError::io(&directory, error))?;
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                paths.push(path);
            }
        }
        paths.sort_by(|left, right| left.file_stem().cmp(&right.file_stem()));
        let mut records = Vec::with_capacity(paths.len());
        for path in paths {
            check_path_type(&path, Metadata::is_file)?;
            if let Some(record) = read_record(&path)? {
                records.push(record);
            }
        }
        Ok(records)
    }

    /// 仅在记录不存在时写入对象 `value`，初始 `version` 为 1。
    /// 已存在时返回 `false`。
    pub fn create_if_absent(
        &self,
        collection: &str,
        id: &str,
        value: &Value,
    ) -> Result<bool, JsonRecordStoreError> {
        self.with_lock(|| {
            let path = self.record_path(collection, id)?;
            if check_path_type(&path, Metadata::is_file)? {
                return Ok(false);
            }
            self.write_versioned_record(&path, value, 1)?;
            Ok(true)
        })
    }

    /// 当前记录存在且 `version` 等于 `expected` 时写入 `value` 并递增版本。
    /// 记录缺失或版本不匹配时返回 `false`，版本损坏或溢出时返回错误。
    pub fn compare_and_swap(
        &self,
        collection: &str,
        id: &str,
        expected: u64,
        value: &Value,
    ) -> Result<bool, JsonRecordStoreError> {
        self.with_lock(|| {
            let path = self.record_path(collection, id)?;
            let Some(current) = read_record::<Value>(&path)? else {
                return Ok(false);
            };
            let current_version = record_version(&current).ok_or_else(|| {
                JsonRecordStoreError::corrupt(&path, "record version must be an unsigned integer")
            })?;
            if current_version != expected {
                return Ok(false);
            }
            let version = expected.checked_add(1).ok_or_else(|| {
                JsonRecordStoreError::corrupt(&path, "record version cannot be incremented")
            })?;
            self.write_versioned_record(&path, value, version)?;
            Ok(true)
        })
    }

    /// Insert a new record only when a guard record satisfies the predicate.
    pub fn insert_if<G, T>(
        &self,
        guard: (&str, &str),
        target: (&str, &str),
        predicate: impl FnOnce(&G) -> bool,
        value: &T,
    ) -> Result<bool, JsonRecordStoreError>
    where
        G: DeserializeOwned,
        T: Serialize,
    {
        self.with_lock(|| {
            let Some(guard) = self.get_unlocked::<G>(guard.0, guard.1)? else {
                return Ok(false);
            };
            if !predicate(&guard) || self.get_unlocked::<Value>(target.0, target.1)?.is_some() {
                return Ok(false);
            }
            self.put_unlocked(target.0, target.1, value)?;
            Ok(true)
        })
    }

    /// Atomically compute and write a record from its current value (or absence).
    pub fn upsert<T>(
        &self,
        collection: &str,
        id: &str,
        mutate: impl FnOnce(Option<T>) -> Option<T>,
    ) -> Result<bool, JsonRecordStoreError>
    where
        T: Serialize + DeserializeOwned,
    {
        self.with_lock(|| {
            let current = self.get_unlocked(collection, id)?;
            let Some(updated) = mutate(current) else {
                return Ok(false);
            };
            self.put_unlocked(collection, id, &updated)?;
            Ok(true)
        })
    }

    /// 在锁内读改写一条记录；`mutate` 返回 `Some(value)` 时写回并返回该值，
    /// `None` 表示放弃写入（记录保持不变）。
    pub fn update<T, R>(
        &self,
        collection: &str,
        id: &str,
        mutate: impl FnOnce(&mut T) -> Option<R>,
    ) -> Result<Option<R>, JsonRecordStoreError>
    where
        T: Serialize + DeserializeOwned,
    {
        self.with_lock(|| {
            let Some(mut value) = self.get_unlocked::<T>(collection, id)? else {
                return Ok(None);
            };
            let result = mutate(&mut value);
            if result.is_some() {
                self.put_unlocked(collection, id, &value)?;
            }
            Ok(result)
        })
    }

    fn write_versioned_record(
        &self,
        path: &Path,
        value: &Value,
        version: u64,
    ) -> Result<(), JsonRecordStoreError> {
        let mut updated = value.clone();
        let Some(object) = updated.as_object_mut() else {
            return Err(JsonRecordStoreError::corrupt(
                path,
                "record value must be a JSON object",
            ));
        };
        object.insert("version".to_owned(), Value::from(version));
        self.write_record(path, &updated)
    }

    fn write_record(
        &self,
        path: &Path,
        value: &impl Serialize,
    ) -> Result<(), JsonRecordStoreError> {
        let parent = path
            .parent()
            .expect("record path has a collection directory");
        let payload =
            serde_json::to_value(value).map_err(|error| JsonRecordStoreError::json(path, error))?;
        let text =
            if record_version(&payload).is_some_and(|version| version > MAX_SAFE_JSON_INTEGER) {
                // CAS versions must round-trip exactly even above JavaScript's safe integer range.
                kiana_json::stringify_native(&kiana_json::sort_js_keys(&payload))
            } else {
                kiana_json::stringify_pretty(&payload, 2)
            };
        self.prepare_collection(parent, false)?;
        publish_record(path, parent, &text)
    }
}

fn is_portable_component(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with([' ', '.'])
        || name.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
        || name.chars().any(char::is_control)
    {
        return false;
    }
    // Windows device names remain reserved when followed by an extension.
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let upper = stem.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "AUX" | "CON" | "NUL" | "PRN" | "CONIN$" | "CONOUT$"
    ) {
        return false;
    }
    let device = upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"));
    !device.is_some_and(|suffix| {
        matches!(
            suffix,
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
        )
    })
}

fn check_path_type(
    path: &Path,
    expected: impl FnOnce(&Metadata) -> bool,
) -> Result<bool, JsonRecordStoreError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(JsonRecordStoreError::io(path, error)),
    };
    if is_path_link(&metadata) || !expected(&metadata) {
        return Err(JsonRecordStoreError::corrupt(
            path,
            "expected an ordinary file or directory",
        ));
    }
    Ok(true)
}

fn cleanup_temp_files(directory: &Path) -> Result<(), JsonRecordStoreError> {
    let entries =
        fs::read_dir(directory).map_err(|error| JsonRecordStoreError::io(directory, error))?;
    let mut removed = false;
    for entry in entries {
        let entry = entry.map_err(|error| JsonRecordStoreError::io(directory, error))?;
        let name = entry.file_name();
        if name
            .to_str()
            .is_some_and(|name| name.starts_with(".tmp-") && !name.ends_with(".json"))
            && entry
                .file_type()
                .map_err(|error| JsonRecordStoreError::io(&entry.path(), error))?
                .is_file()
        {
            let path = entry.path();
            fs::remove_file(&path).map_err(|error| JsonRecordStoreError::io(&path, error))?;
            removed = true;
        }
    }
    if removed {
        sync_directory(directory).map_err(|error| JsonRecordStoreError::io(directory, error))?;
    }
    Ok(())
}

fn read_record<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, JsonRecordStoreError> {
    let contents = match fs::read(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(JsonRecordStoreError::io(path, error)),
    };
    serde_json::from_slice(&contents)
        .map(Some)
        .map_err(|error| JsonRecordStoreError::json(path, error))
}

fn record_version(value: &Value) -> Option<u64> {
    value.get("version").and_then(Value::as_u64)
}

fn publish_record(path: &Path, parent: &Path, text: &str) -> Result<(), JsonRecordStoreError> {
    // The root lock makes one staging pathname per collection sufficient. A live writer
    // can also discard the staging file left by another process after a crash.
    let temp = parent.join(TEMP_RECORD);
    match fs::remove_file(&temp) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(JsonRecordStoreError::io(&temp, error)),
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|error| JsonRecordStoreError::io(&temp, error))?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    let published = written
        .map_err(|error| JsonRecordStoreError::io(&temp, error))
        .and_then(|()| {
            replace_file(&temp, path).map_err(|error| JsonRecordStoreError::io(path, error))
        });
    if published.is_err() {
        let _ = fs::remove_file(&temp);
    }
    published?;
    sync_directory(parent).map_err(|error| JsonRecordStoreError::io(parent, error))
}

#[cfg(test)]
mod tests;
