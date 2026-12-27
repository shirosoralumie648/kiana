//! 为扩展运行器提供会话管理器的实时只读视图。
//! 通过 Core 读取会话，并缓存需要稳定借用地址的数据。

use super::*;

/// `ExtensionRunner::new` 需要 `Arc<dyn ReadonlySessionManager>`，而 `SessionManager` 的
/// 变更方法需要 `&mut self`。这里提供一个**实时只读视图**：读取直接访问 `Core` 里的
/// 管理器（`Weak<Core>` 升级 + 短锁），不复制整份会话。
///
/// `ReadonlySessionManager` 的引用返回方法（`get_entry` / `get_label` / `get_leaf_id` /
/// `get_header`）要求 `&self` 生命周期的稳定地址，而锁 guard 不能逃逸。解法是**按值缓存**：
/// 每条会话条目的不可变克隆只泄漏一次（按 id 索引），叶子 id / 标签 / 头部同理。这样
/// 泄漏量是 O(会话条目数)，而不是每次读取复制一整份管理器（原实现的 O(n²)）。
pub(crate) struct SessionSnapshot {
    cwd: String,
    session_dir: String,
    session_id: String,
    session_file: Option<String>,
    owner: Mutex<Weak<Core>>,
    /// 条目 id → 泄漏的不可变条目（条目一旦写入就不再修改）。
    entries: Mutex<HashMap<String, &'static SessionEntry>>,
    /// 叶子 id 值 → 泄漏的字符串。
    leaf_ids: Mutex<HashMap<String, &'static str>>,
    /// 标签值 → 泄漏的字符串。
    labels: Mutex<HashMap<String, &'static str>>,
    /// 会话头（构造后不再变化）。
    header: Mutex<Option<&'static kiana_session_core::session_manager::SessionHeader>>,
}

impl SessionSnapshot {
    pub(super) fn new(manager: &SessionManager) -> Self {
        SessionSnapshot {
            cwd: manager.get_cwd().to_string(),
            session_dir: manager.get_session_dir().to_string(),
            session_id: manager.get_session_id().to_string(),
            session_file: manager.get_session_file().map(str::to_string),
            owner: Mutex::new(Weak::new()),
            entries: Mutex::new(HashMap::new()),
            leaf_ids: Mutex::new(HashMap::new()),
            labels: Mutex::new(HashMap::new()),
            header: Mutex::new(None),
        }
    }

    /// 绑定所属会话（`install_agent_hooks` 时调用；`Weak` 不构成循环引用）。
    pub(super) fn set_owner(&self, core: &Arc<Core>) {
        *lock(&self.owner) = Arc::downgrade(core);
    }

    /// 在会话管理器的短锁内执行读取；会话已释放时返回 `fallback`。
    fn with_manager<R>(&self, f: impl FnOnce(&SessionManager) -> R, fallback: R) -> R {
        let owner = lock(&self.owner).upgrade();
        let Some(core) = owner else {
            return fallback;
        };
        let guard = lock(&core.session_manager);
        f(&guard)
    }

    /// 取得条目的稳定引用（同 id 只泄漏一次）。
    fn cached_entry(&self, entry: &SessionEntry) -> &'static SessionEntry {
        let id = entry.id().to_string();
        let mut cache = lock(&self.entries);
        if let Some(existing) = cache.get(&id) {
            return existing;
        }
        let leaked: &'static SessionEntry = Box::leak(Box::new(entry.clone()));
        cache.insert(id, leaked);
        leaked
    }

    fn cached_str(cache: &Mutex<HashMap<String, &'static str>>, value: &str) -> &'static str {
        let mut cache = lock(cache);
        if let Some(existing) = cache.get(value) {
            return existing;
        }
        let leaked: &'static str = Box::leak(value.to_string().into_boxed_str());
        cache.insert(value.to_string(), leaked);
        leaked
    }
}

impl ReadonlySessionManager for SessionSnapshot {
    fn get_cwd(&self) -> &str {
        &self.cwd
    }
    fn get_session_dir(&self) -> &str {
        &self.session_dir
    }
    fn get_session_id(&self) -> &str {
        &self.session_id
    }
    fn get_session_file(&self) -> Option<&str> {
        self.session_file.as_deref()
    }
    fn get_leaf_id(&self) -> Option<&str> {
        self.with_manager(
            |manager| {
                manager
                    .get_leaf_id()
                    .map(|id| Self::cached_str(&self.leaf_ids, id))
            },
            None,
        )
    }
    fn get_leaf_entry(&self) -> Option<&SessionEntry> {
        self.with_manager(
            |manager| {
                manager
                    .get_leaf_entry()
                    .map(|entry| self.cached_entry(entry))
            },
            None,
        )
    }
    fn get_entry(&self, id: &str) -> Option<&SessionEntry> {
        self.with_manager(
            |manager| manager.get_entry(id).map(|entry| self.cached_entry(entry)),
            None,
        )
    }
    fn get_label(&self, id: &str) -> Option<&str> {
        self.with_manager(
            |manager| {
                manager
                    .get_label(id)
                    .map(|label| Self::cached_str(&self.labels, label))
            },
            None,
        )
    }
    fn get_branch(&self, from_id: Option<&str>) -> Vec<SessionEntry> {
        self.with_manager(|manager| manager.get_branch(from_id), Vec::new())
    }
    fn build_context_entries(&self) -> Vec<SessionEntry> {
        self.with_manager(SessionManager::build_context_entries, Vec::new())
    }
    fn build_session_projection(&self) -> SessionProjection {
        self.with_manager(
            SessionManager::build_session_projection,
            SessionProjection {
                entries: Vec::new(),
                messages: Vec::new(),
                thinking_level: String::new(),
                model: None,
            },
        )
    }
    fn build_session_projection_shared(&self) -> Arc<SessionProjection> {
        self.with_manager(
            SessionManager::build_session_projection_shared,
            Arc::new(SessionProjection {
                entries: Vec::new(),
                messages: Vec::new(),
                thinking_level: String::new(),
                model: None,
            }),
        )
    }
    fn get_header(&self) -> Option<&kiana_session_core::session_manager::SessionHeader> {
        let live = self.with_manager(|manager| manager.get_header().cloned(), None)?;
        if let Some(cached) = *lock(&self.header)
            && cached.id == live.id
        {
            return Some(cached);
        }
        let leaked: &'static _ = Box::leak(Box::new(live));
        *lock(&self.header) = Some(leaked);
        Some(leaked)
    }
    fn get_entries(&self) -> Vec<SessionEntry> {
        self.with_manager(SessionManager::get_entries, Vec::new())
    }
    fn get_tree(&self) -> Vec<kiana_session_core::session_manager::SessionTreeNode> {
        self.with_manager(SessionManager::get_tree, Vec::new())
    }
    fn get_session_name(&self) -> Option<String> {
        self.with_manager(SessionManager::get_session_name, None)
    }
}
