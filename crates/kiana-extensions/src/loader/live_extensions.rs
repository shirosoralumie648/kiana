use std::cell::RefCell;
use std::rc::Rc;

use kiana_ext_api::types::Extension;

use super::api_entry::ApiEntry;
use super::api_events::entry_for_id;

// ---------------------------------------------------------------------------
// 实时扩展对象（TS 的对象身份等价物）
// ---------------------------------------------------------------------------

thread_local! {
    /// 成功加载的扩展实例（保持顺序；用于 [`live_extension`] / [`refresh_extension`]）。
    static LIVE_EXTENSIONS: RefCell<Vec<LiveExtensionRecord>> = const { RefCell::new(Vec::new()) };
    /// `kiana.on()` / `host.off()` 改变 live 扩展的 handler 表时，把扩展快照推给 runner
    /// 的扩展表（runner 安装在装配期）。TS 的 `extension.handlers` 与 runner 看到的是
    /// **同一个 Map**，所以 handler 里的自我退订对后续派发立即生效；Rust 的 runner 表是
    /// 值快照，只能靠这个钩子把「退订发生在 live 条目被 GC 之前」的那次修改推送过去
    /// （之后 `refresh_extension_handlers` 的 Weak 查找可能已经找不到条目）。
    pub(super) static LIVE_EXTENSION_SYNC: RefCell<Option<ExtensionLiveSyncHook>> = const { RefCell::new(None) };
}

/// 一个成功加载的扩展实例。
///
/// TS 的 `initializeExtension` 返回的 `Extension` 与 `createExtensionAPI` 闭包里的对象是
/// **同一个**：工厂结束后再调用 `kiana.registerTool` / `kiana.on` / `kiana.registerCommand` 会直接
/// 改变 runner 手里的 `Extension`。Rust 的 [`Extension`] 是值类型（`kiana-ext-api` §4.9 冻结），
/// `load_*` 返回的是快照；本表保留实时 [`ApiEntry`]，用 [`live_extension`] /
/// [`refresh_extension`] 取回晚注册的结果。
#[derive(Clone)]
pub(crate) struct LiveExtensionRecord {
    /// `ApiEntry` 的 id（`API_ENTRIES` 的键）。
    pub(crate) entry_id: u64,
    /// 扩展显示路径。
    path: String,
    /// 解析后的真实路径。
    resolved_path: String,
}

/// 登记一次成功加载（`commit()` 之后调用）。
pub(super) fn register_live_extension(entry: &Rc<ApiEntry>) {
    let record = LiveExtensionRecord {
        entry_id: entry.entry_id,
        path: entry.path(),
        resolved_path: entry.extension.borrow().resolved_path.clone(),
    };
    LIVE_EXTENSIONS.with(|records| {
        let mut records = records.borrow_mut();
        // 死条目（API 句柄与 JS `kiana` 对象都已释放）不再可写，直接清理。
        records.retain(|record| entry_for_id(record.entry_id).is_some());
        // 同 (path, resolvedPath) 的更新实例替换旧实例（`reload` 之后 runner 持有的是新实例）。
        records.retain(|existing| {
            existing.path != record.path || existing.resolved_path != record.resolved_path
        });
        records.push(record);
    });
}

thread_local! {
    static RUNNER_RECORDS: RefCell<Option<Rc<Vec<LiveExtensionRecord>>>> = const { RefCell::new(None) };
}

pub(crate) fn capture_live_records() -> Rc<Vec<LiveExtensionRecord>> {
    LIVE_EXTENSIONS.with(|records| Rc::new(records.borrow().clone()))
}

pub(crate) fn with_live_records<R>(
    records: Rc<Vec<LiveExtensionRecord>>,
    f: impl FnOnce() -> R,
) -> R {
    struct Restore(Option<Rc<Vec<LiveExtensionRecord>>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            RUNNER_RECORDS.with(|slot| slot.replace(self.0.take()));
        }
    }
    let _restore = Restore(RUNNER_RECORDS.with(|slot| slot.replace(Some(records))));
    f()
}

fn live_extension_record(path: &str, resolved_path: &str) -> Option<Rc<ApiEntry>> {
    if let Some(records) = RUNNER_RECORDS.with(|slot| slot.borrow().clone()) {
        return records
            .iter()
            .rev()
            .find(|record| record.path == path && record.resolved_path == resolved_path)
            .and_then(|record| entry_for_id(record.entry_id));
    }
    LIVE_EXTENSIONS.with(|records| {
        records
            .borrow()
            .iter()
            .rev()
            .find(|record| record.path == path && record.resolved_path == resolved_path)
            .and_then(|record| entry_for_id(record.entry_id))
    })
}

/// 取一个已加载扩展的**实时**状态（按显示路径匹配最近一次成功加载）。
///
/// 与 `load_*` 返回的快照不同，这里包含工厂结束后通过捕获的 `kiana` 注册的工具 / 命令 /
/// handler / flag / 渲染器（TS 的对象身份语义）。扩展已不再持有可调用的 `kiana` 句柄
/// （工厂没有保存 `Arc<dyn ExtensionApi>`、JS 侧也没有保留 `kiana` 对象）时返回 `None`。
pub fn live_extension(extension_path: &str) -> Option<Extension> {
    LIVE_EXTENSIONS.with(|records| {
        records
            .borrow()
            .iter()
            .rev()
            .filter(|record| record.path == extension_path)
            .find_map(|record| entry_for_id(record.entry_id))
            .map(|entry| entry.extension.borrow().clone())
    })
}

/// 用实时状态刷新一个 `load_*` 返回的 [`Extension`] 快照（晚注册的工具/命令/handler 等）。
///
/// 返回是否找到了实时实例；找不到时保持原值。
pub fn refresh_extension(extension: &mut Extension) -> bool {
    let Some(entry) = live_extension_record(&extension.path, &extension.resolved_path) else {
        return false;
    };
    *extension = entry.extension.borrow().clone();
    true
}

/// [`refresh_extension`] 的批量形式；返回刷新的条数。
pub fn refresh_extensions(extensions: &mut [Extension]) -> usize {
    let mut refreshed = 0;
    for extension in extensions.iter_mut() {
        if refresh_extension(extension) {
            refreshed += 1;
        }
    }
    refreshed
}

/// 只同步 handler 表（runner 的派发热路径；避免每个事件都克隆工具/命令/渲染器）。
///
/// TS 的 `ext.handlers` 是 `kiana.on()` 返回的同一个 `Map`：工厂结束后、甚至 handler
/// 执行期间动态 `kiana.on()` / `kiana.off()` 都直接改变它。runner 的快照是值类型，派发前只需
/// 把这一张表刷成实时状态；`ExtensionHandler` 是 `Arc`，克隆开销与 handler 数成正比。
pub(crate) fn refresh_extension_handlers(extension: &mut Extension) -> bool {
    let Some(entry) = live_extension_record(&extension.path, &extension.resolved_path) else {
        return false;
    };
    extension.handlers = entry.extension.borrow().handlers.clone();
    true
}

/// live 扩展快照的推送钩子：`kiana.on` / `host.off` 改变 handler 表后调用。
///
/// runner 单元在装配期安装它，把自己的扩展表与 live 条目对齐（TS 里两者是同一个
/// `Map`；见 `LIVE_EXTENSION_SYNC` 的说明）。
pub type ExtensionLiveSyncHook = Box<dyn Fn(u64, &Extension)>;

/// 安装 live 扩展快照的推送钩子（runner 单元调用；传 `None` 卸载）。
pub fn set_extension_live_sync(hook: Option<ExtensionLiveSyncHook>) {
    LIVE_EXTENSION_SYNC.with(|slot| *slot.borrow_mut() = hook);
}
