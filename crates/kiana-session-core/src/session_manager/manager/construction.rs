//! Creates, opens, and switches the storage backing a session manager.

use std::io::Write;
use std::path::Path;

use crate::session_writer_lease::SessionWriterLease;
use indexmap::IndexMap;

use super::super::discovery::{
    find_most_recent_session, read_session_header, resolve_session_dir, session_cwd_matches,
};
use super::super::js::now_iso_string;
use super::super::jsonl::load_stored_entries_from_file;
use super::super::listing::sort_session_selections;
use super::super::listing_info::build_session_info_inner;
use super::super::migration::{migrate_stored_to_current_version, stored_session_version};
use super::super::paths::{current_dir_string, path_dirname, path_join, resolve_path_default};
use super::super::stored_entry::StoredFileEntry;
use super::super::{
    CURRENT_SESSION_VERSION, FileEntry, NewSessionOptions, SessionHeader, SessionManagerError,
    SessionTypeMarker, assert_valid_session_id, create_session_id, node_fs_error,
};
use super::persistence::{SessionFileIdentity, stat_session_file, sync_parent_dir};
use super::{LeafPointer, SessionManager};

impl SessionManager {
    /// 私有构造函数（通过静态工厂使用）。
    ///
    /// 三条互斥的初始化分支：
    /// 1. 显式 `session_file`：`set_session_file_internal`（加载/恢复已有文件，或按该路径
    ///    新建会话）；
    /// 2. 有非空 `preloaded_file_entries`：直接 `load_entries`（`in_memory` 用）；
    /// 3. 其它：`new_session`。
    ///
    /// 持久化时先递归创建 `session_dir`；`cwd`、`session_dir` 在这里统一归一化。
    fn new(
        cwd: &str,
        session_dir: &str,
        session_file: Option<&str>,
        persist: bool,
        new_session_options: Option<NewSessionOptions>,
        preloaded_file_entries: Option<Vec<StoredFileEntry>>,
    ) -> Result<Self, SessionManagerError> {
        Self::new_with_access(
            cwd,
            session_dir,
            session_file,
            persist,
            new_session_options,
            preloaded_file_entries,
            false,
            false,
            None,
        )
    }

    /// 构造入口；`read_only` 为真时不创建目录、不取 lease、不重写文件。
    #[allow(clippy::too_many_arguments)]
    fn new_with_access(
        cwd: &str,
        session_dir: &str,
        session_file: Option<&str>,
        persist: bool,
        new_session_options: Option<NewSessionOptions>,
        preloaded_file_entries: Option<Vec<StoredFileEntry>>,
        read_only: bool,
        require_existing: bool,
        writer_lease: Option<SessionWriterLease>,
    ) -> Result<Self, SessionManagerError> {
        let mut manager = SessionManager {
            session_id: String::new(),
            session_file: writer_lease
                .as_ref()
                .and_then(|_| session_file.map(resolve_path_default)),
            session_dir: kiana_core::paths::normalize_path(session_dir, &Default::default()),
            cwd: resolve_path_default(cwd),
            persist,
            flushed: false,
            file_entries: Vec::new(),
            by_id: IndexMap::new(),
            other_index_keys: Vec::new(),
            undefined_index_key: false,
            labels_by_id: IndexMap::new(),
            label_timestamps_by_id: IndexMap::new(),
            leaf_id: LeafPointer::Null,
            leaf_selected: false,
            writer_lease,
            file_identity: None,
            selected_snapshot: None,
            selected_digest: None,
            read_only,
            startup_bound_takeover: false,
            needs_migration: false,
            projection_cache: std::sync::Mutex::new(None),
            active_branch_cache: std::sync::Mutex::new(None),
        };
        if manager.persist
            && !read_only
            && !manager.session_dir.is_empty()
            && !Path::new(&manager.session_dir).exists()
        {
            std::fs::create_dir_all(&manager.session_dir)
                .map_err(|error| node_fs_error(error, "mkdir", &manager.session_dir))?;
        }
        if let Some(session_file) = session_file {
            manager.set_session_file_internal(
                session_file,
                preloaded_file_entries,
                require_existing,
            )?;
        } else if preloaded_file_entries
            .as_ref()
            .is_some_and(|entries| !entries.is_empty())
        {
            let entries = preloaded_file_entries.unwrap_or_default();
            manager.load_entries(entries, new_session_options)?;
        } else {
            manager.new_session(new_session_options)?;
        }
        Ok(manager)
    }
    /// `SessionManager.create(cwd, sessionDir?, options?)`。
    ///
    /// 创建新的持久化会话。`session_dir` 为空/缺省时用 `get_default_session_dir(cwd, None)`
    /// （会递归创建目录）；显式目录只做归一化，目录创建由构造函数完成。`options.id` 先经
    /// `assert_valid_session_id` 校验，非法时返回 `InvalidSessionId`。
    ///
    /// 返回时尚未写盘。首条 user/assistant 消息或持久化 Work 所属会话时才创建文件。目录创建失败按 Node fs 文案返回 `Io`。
    ///
    /// TS: session-manager.ts#SessionManager.create
    pub fn create(
        cwd: &str,
        session_dir: Option<&str>,
        options: Option<NewSessionOptions>,
    ) -> Result<Self, SessionManagerError> {
        let dir = resolve_session_dir(cwd, session_dir)?;
        Self::new(cwd, &dir, None, true, options, None)
    }

    /// `SessionManager.open(path, sessionDir?, cwdOverride?)`。
    ///
    /// 打开指定会话文件。要点：
    /// - `cwd_override` 为 `None` 且文件存在时，先有界扫描 header（最多 1 MiB）；超过上限
    ///   时回退为全量流式加载，并用首条记录作为 header（超大 header/前缀的旧文件仍可打开）；
    /// - cwd 优先级：`cwd_override` > header 的 `cwd`（仅当是字符串）> 进程当前目录；
    /// - `session_dir` 为空/缺省时取文件所在目录（`dirname`）；
    /// - 文件不存在时按该路径新建会话，首条对话消息或建立 Work 归属时落盘；存在但不是合法会话
    ///   （非空且无合法 header）返回 `InvalidSessionFile`，原文件不被修改；
    /// - 加载中若发生 v1/v2 迁移，会立即覆盖重写该文件。
    ///
    /// 错误：header 读取的 IO 错误、回退加载错误、迁移重写错误、`InvalidSessionFile`。
    ///
    /// TS: session-manager.ts#SessionManager.open
    pub fn open(
        path: &str,
        session_dir: Option<&str>,
        cwd_override: Option<&str>,
    ) -> Result<Self, SessionManagerError> {
        Self::open_with_access(path, session_dir, cwd_override, false, false, None)
    }

    /// 只读跟随打开：不取 writer lease，不迁移/重写文件。
    ///
    /// 旧版本会话在内存中迁移以便展示，`needs_migration()` 为真，提示接手后再落盘升级。
    pub fn open_read_only(
        path: &str,
        session_dir: Option<&str>,
        cwd_override: Option<&str>,
    ) -> Result<Self, SessionManagerError> {
        Self::open_with_access(path, session_dir, cwd_override, true, true, None)
    }

    /// 打开已存在的会话；选择后被移走或清空时返回错误，不创建新会话。
    pub fn open_existing(
        path: &str,
        session_dir: Option<&str>,
        cwd_override: Option<&str>,
    ) -> Result<Self, SessionManagerError> {
        Self::open_with_access(path, session_dir, cwd_override, false, true, None)
    }

    pub(super) fn open_with_access(
        path: &str,
        session_dir: Option<&str>,
        cwd_override: Option<&str>,
        read_only: bool,
        require_existing: bool,
        writer_lease: Option<SessionWriterLease>,
    ) -> Result<Self, SessionManagerError> {
        let resolved_path = resolve_path_default(path);
        let mut header: Option<SessionHeader> = None;
        let mut preloaded_file_entries: Option<Vec<StoredFileEntry>> = None;
        if cwd_override.is_none() && Path::new(&resolved_path).exists() {
            match read_session_header(&resolved_path) {
                Ok(found) => header = found,
                Err(error) if error.is_header_scan_limit() => {
                    let entries = load_stored_entries_from_file(&resolved_path)?;
                    header = entries
                        .first()
                        .and_then(StoredFileEntry::as_header)
                        .cloned();
                    preloaded_file_entries = Some(entries);
                }
                Err(error) => return Err(error),
            }
        }
        let cwd = cwd_override
            .map(str::to_string)
            .or_else(|| {
                header
                    .as_ref()
                    .and_then(|header| header.cwd_string().map(str::to_string))
            })
            .unwrap_or_else(current_dir_string);
        let dir = match session_dir {
            Some(dir) if !dir.is_empty() => {
                kiana_core::paths::normalize_path(dir, &Default::default())
            }
            _ => path_dirname(&resolved_path),
        };
        Self::new_with_access(
            &cwd,
            &dir,
            Some(&resolved_path),
            true,
            None,
            preloaded_file_entries,
            read_only,
            require_existing,
            writer_lease,
        )
    }

    /// `SessionManager.continueRecent(cwd, sessionDir?)`。
    ///
    /// 只打开会话头声明当前 cwd 的最新会话。默认目录名是有损编码，也需核实归属。
    pub fn continue_recent(
        cwd: &str,
        session_dir: Option<&str>,
    ) -> Result<Self, SessionManagerError> {
        let dir = resolve_session_dir(cwd, session_dir)?;
        let resolved_cwd = resolve_path_default(cwd);
        let sessions = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let path = entry.path();
                if path.extension().is_none_or(|ext| ext != "jsonl") {
                    return None;
                }
                let path = path.to_string_lossy();
                build_session_info_inner(&path, None, None).ok().flatten()
            })
            .filter(|info| session_cwd_matches(Some(&info.cwd), &resolved_cwd))
            .collect();
        let most_recent = sort_session_selections(sessions).into_iter().next();
        match most_recent {
            Some(info) => Self::open_selected(&info, Some(&dir), false),
            None => Self::new(cwd, &dir, None, true, None, None),
        }
    }

    /// 继续最近会话，打开及迁移前独占写租约；无会话时照常新建。
    pub fn continue_recent_exclusive(
        cwd: &str,
        session_dir: Option<&str>,
    ) -> Result<Self, SessionManagerError> {
        let dir = resolve_session_dir(cwd, session_dir)?;
        match find_most_recent_session(&dir, Some(cwd)) {
            Some(path) => Self::open_exclusive(&path, Some(&dir), Some(cwd)),
            None => Self::new(cwd, &dir, None, true, None, None),
        }
    }

    /// `SessionManager.inMemory(cwd?, options?, entries?)`。
    ///
    /// 内存态永不落盘（`persist = false`，`session_dir` 为空串）。`entries` 被复制为内存
    /// 条目后走 `load_entries`：若其中没有 header，会先用 `options` 新建 header，再把传入
    /// 条目接在其后；`None` 与空 `Vec` 等价，都直接新建空会话。`get_session_file()` 恒为
    /// `None`，所有写盘函数都是 no-op。
    ///
    /// TS: session-manager.ts#SessionManager.inMemory
    pub fn in_memory(
        cwd: &str,
        options: Option<NewSessionOptions>,
        entries: Option<Vec<FileEntry>>,
    ) -> Result<Self, SessionManagerError> {
        let entries =
            entries.map(|entries| entries.into_iter().map(StoredFileEntry::from).collect());
        Self::new(cwd, "", None, false, options, entries)
    }

    /// `SessionManager.forkFrom(sourcePath, targetCwd, sessionDir?, options?)`。
    ///
    /// 从另一个会话文件 fork 出新会话（例如把会话迁到另一个项目目录）。
    ///
    /// 先按原版本在内存迁移副本，再替换会话头。新文件在目标目录完成写入与刷盘后
    /// 才排他发布，源文件保持不变。未知字段沿用原始 JSON 对象。
    pub fn fork_from(
        source_path: &str,
        target_cwd: &str,
        session_dir: Option<&str>,
        options: Option<NewSessionOptions>,
    ) -> Result<Self, SessionManagerError> {
        let resolved_source_path = resolve_path_default(source_path);
        let resolved_target_cwd = resolve_path_default(target_cwd);
        let source_entries = load_stored_entries_from_file(&resolved_source_path)?;
        if source_entries.is_empty() {
            return Err(SessionManagerError::ForkEmptyOrInvalid {
                path: resolved_source_path,
            });
        }
        if !source_entries.iter().any(|entry| entry.kind() == "session") {
            return Err(SessionManagerError::ForkNoHeader {
                path: resolved_source_path,
            });
        }
        Self::fork_from_entries(
            resolved_source_path,
            resolved_target_cwd,
            source_entries,
            session_dir,
            options,
        )
    }

    pub(super) fn fork_from_entries(
        resolved_source_path: String,
        resolved_target_cwd: String,
        mut source_entries: Vec<StoredFileEntry>,
        session_dir: Option<&str>,
        options: Option<NewSessionOptions>,
    ) -> Result<Self, SessionManagerError> {
        let dir = resolve_session_dir(&resolved_target_cwd, session_dir)?;
        if !Path::new(&dir).exists() {
            std::fs::create_dir_all(&dir).map_err(|error| node_fs_error(error, "mkdir", &dir))?;
        }
        let options = options.unwrap_or_default();
        if let Some(id) = &options.id {
            assert_valid_session_id(id)?;
        }
        let new_session_id = options.id.clone().unwrap_or_else(create_session_id);
        let timestamp = now_iso_string();
        let file_timestamp = timestamp.replace([':', '.'], "-");
        let new_session_file =
            path_join(&[&dir, &format!("{file_timestamp}_{new_session_id}.jsonl")]);
        let new_header = SessionHeader {
            kind: SessionTypeMarker::Marker,
            version: Some(CURRENT_SESSION_VERSION),
            id: new_session_id,
            timestamp: Some(timestamp),
            cwd: Some(resolved_target_cwd.clone()),
            parent_session: Some(resolved_source_path),
        };
        migrate_stored_to_current_version(&mut source_entries);
        let mut staged = tempfile::NamedTempFile::new_in(&dir)
            .map_err(|error| node_fs_error(error, "open", &new_session_file))?;
        let mut writer = std::io::BufWriter::new(staged.as_file_mut());
        let header = StoredFileEntry::session_header(new_header, options.id.is_some());
        writer.write_all(header.json_string().as_bytes())?;
        writer.write_all(b"\n")?;
        for entry in &source_entries {
            if entry.kind() != "session" {
                writer.write_all(entry.json_string().as_bytes())?;
                writer.write_all(b"\n")?;
            }
        }
        writer.flush()?;
        writer.get_ref().sync_all()?;
        drop(writer);
        staged
            .persist_noclobber(&new_session_file)
            .map_err(|error| node_fs_error(error.error, "open", &new_session_file))?;
        sync_parent_dir(Path::new(&new_session_file));
        Self::new(
            &resolved_target_cwd,
            &dir,
            Some(&new_session_file),
            true,
            None,
            None,
        )
    }
    /// 切换到另一个会话文件（resume / branch）。
    ///
    /// 文件存在时：加载并在需要时迁移；空文件会用**新会话 id** 初始化、立即写入 header 并
    /// 置 `flushed = true`；非空但解析不出 header 的文件返回 `InvalidSessionFile`，原文件
    /// 不被修改。文件不存在时：按该路径新建会话（`flushed` 保持 false），在首条对话消息或
    /// 建立 Work 归属时写盘。
    ///
    /// TS: session-manager.ts#SessionManager.setSessionFile
    pub fn set_session_file(&mut self, session_file: &str) -> Result<(), SessionManagerError> {
        self.set_session_file_internal(session_file, None, false)
    }

    /// `_setSessionFile` 的实现：加载已有文件，或按该路径新建会话。
    ///
    /// 分支：
    /// - 文件存在、解析结果为空：若文件大小为 0，用新会话 header 覆盖重写并置
    ///   `flushed = true`（`session_file` 仍是调用方给出的显式路径，而不是 `new_session`
    ///   按 session_dir 生成的新文件名）；否则返回 `InvalidSessionFile`（不修改文件）；
    /// - 文件存在、解析结果非空：`load_entries`（可能触发迁移重写），置 `flushed = true`；
    /// - 文件不存在：新建会话并保留显式路径，`flushed` 保持 false（首条对话消息或建立 Work 归属时落盘）。
    ///
    /// `preloaded_file_entries` 由 `open` 在 header 扫描超限时传入，避免二次全量读取。
    fn set_session_file_internal(
        &mut self,
        session_file: &str,
        preloaded_file_entries: Option<Vec<StoredFileEntry>>,
        require_existing: bool,
    ) -> Result<(), SessionManagerError> {
        let resolved = resolve_path_default(session_file);
        if self.session_file.as_deref() != Some(resolved.as_str()) {
            // 切换路径：旧 lease/旧文件身份都不再适用。
            self.writer_lease = None;
            self.file_identity = None;
            self.selected_snapshot = None;
            self.selected_digest = None;
            self.needs_migration = false;
        }
        self.session_file = Some(resolved);
        let explicit_path = self.session_file.clone().unwrap_or_default();
        let observed_identity = stat_session_file(&explicit_path)?;
        if let SessionFileIdentity::Present { len, .. } = observed_identity {
            if require_existing && len == 0 {
                return Err(SessionManagerError::InvalidSessionFile {
                    path: explicit_path,
                });
            }
            // Use the identity from before loading, so concurrent writes cannot be
            // mistaken for entries already loaded into memory.
            self.file_identity = preloaded_file_entries
                .is_none()
                .then(|| observed_identity.clone());
            let entries = match preloaded_file_entries {
                Some(entries) => entries,
                None => load_stored_entries_from_file(&explicit_path)?,
            };
            if require_existing && !entries.iter().any(|entry| entry.kind() == "session") {
                return Err(SessionManagerError::InvalidSessionFile {
                    path: explicit_path,
                });
            }
            if entries.is_empty() {
                if len > 0 || self.read_only || require_existing {
                    return Err(SessionManagerError::InvalidSessionFile {
                        path: explicit_path,
                    });
                }
                self.new_session_preserving_writer()?;
                self.session_file = Some(explicit_path);
                self.file_identity = Some(observed_identity);
                self.rewrite_file()?;
                self.flushed = true;
                return Ok(());
            }
            self.load_entries(entries, None)?;
            self.flushed = true;
        } else {
            if self.read_only || require_existing {
                return Err(SessionManagerError::SessionFileMissing {
                    path: explicit_path,
                });
            }
            self.new_session_preserving_writer()?;
            self.session_file = Some(explicit_path);
            self.file_identity = Some(SessionFileIdentity::Absent);
        }
        Ok(())
    }

    fn new_session_preserving_writer(&mut self) -> Result<Option<String>, SessionManagerError> {
        let lease = self.writer_lease.take();
        let result = self.new_session(None);
        self.writer_lease = lease;
        result
    }

    /// `newSession(options?)`。
    ///
    /// 生成新会话并重置全部内存状态（条目、索引、标签、leaf）。只写内存：header 存在
    /// `file_entries` 中但不落盘；持久化时立即计算
    /// `session_file = <session_dir>/{ISO 时间戳，:/. → -}_{id}.jsonl` 并返回该路径，
    /// 内存态返回 `None`。自定义 id 非法时返回 `InvalidSessionId`。
    ///
    /// TS: session-manager.ts#SessionManager.newSession
    pub fn new_session(
        &mut self,
        options: Option<NewSessionOptions>,
    ) -> Result<Option<String>, SessionManagerError> {
        let options = options.unwrap_or_default();
        if let Some(id) = &options.id {
            assert_valid_session_id(id)?;
        }
        self.session_id = options.id.clone().unwrap_or_else(create_session_id);
        let timestamp = now_iso_string();
        let header = SessionHeader {
            kind: SessionTypeMarker::Marker,
            version: Some(CURRENT_SESSION_VERSION),
            id: self.session_id.clone(),
            timestamp: Some(timestamp.clone()),
            cwd: Some(self.cwd.clone()),
            parent_session: options.parent_session.clone(),
        };
        self.file_entries = vec![StoredFileEntry::session_header(
            header,
            self.persist && options.id.is_some(),
        )];
        self.by_id.clear();
        self.other_index_keys.clear();
        self.undefined_index_key = false;
        self.labels_by_id.clear();
        self.label_timestamps_by_id.clear();
        self.leaf_id = LeafPointer::Null;
        self.leaf_selected = false;
        self.flushed = false;
        self.writer_lease = None;
        self.file_identity = None;
        self.selected_snapshot = None;
        self.selected_digest = None;
        self.needs_migration = false;
        self.invalidate_projection();
        if self.persist {
            let file_timestamp = timestamp.replace([':', '.'], "-");
            self.session_file = Some(path_join(&[
                &self.session_dir,
                &format!("{file_timestamp}_{}.jsonl", self.session_id),
            ]));
            if let Some(path) = self.session_file.clone() {
                self.file_identity = Some(stat_session_file(&path)?);
            }
        }
        Ok(self.session_file.clone())
    }

    /// 装载已有条目并重建索引（除迁移触发重写外不写盘）。
    ///
    /// header 取第一条 `kind() == "session"` 的条目（不要求位于第 0 位；正常文件由
    /// `load_stored_entries_from_file` 保证）。没有 header 时先用 `options` 新建会话，再把
    /// 传入条目整体接在 header 之后。随后按版本迁移；发生迁移时先备份原文件（备份失败则
    /// 中止迁移并报错，原文件不变），再 `rewrite_file` 覆盖原文件；最后 `build_index`。
    fn load_entries(
        &mut self,
        entries: Vec<StoredFileEntry>,
        options: Option<NewSessionOptions>,
    ) -> Result<(), SessionManagerError> {
        let header_position = entries.iter().position(|entry| entry.kind() == "session");
        match header_position {
            Some(position) => {
                self.session_id = entries[position].id().to_string();
                let version = stored_session_version(&entries[position]);
                self.file_entries = entries;
                self.needs_migration = false;
                if version < CURRENT_SESSION_VERSION || version.is_nan() {
                    if self.read_only {
                        if migrate_stored_to_current_version(&mut self.file_entries) {
                            self.needs_migration = true;
                        }
                    } else {
                        self.with_refreshed_writer(|manager| {
                            if migrate_stored_to_current_version(&mut manager.file_entries) {
                                manager.backup_before_migration()?;
                                manager.rewrite_current_file()?;
                            }
                            Ok::<(), SessionManagerError>(())
                        })?;
                    }
                }
            }
            None => {
                self.new_session(options)?;
                self.file_entries.extend(entries);
            }
        }
        self.build_index();
        Ok(())
    }
}
