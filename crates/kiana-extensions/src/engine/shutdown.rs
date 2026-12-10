//! `Persistent` 逆序关闭与代际重载（设计文档 §2.8；顺序错误会 abort 进程）。
//!
//! TS 对应物：无（Node 的 `vm` context 由 GC 回收）。设计文档 §2.8、§10.5。
//!
//! **硬约束**：任何一个 [`rquickjs::Persistent`] 活过 `Runtime` 会触发
//! `JS_FreeRuntime: Assertion 'list_empty(&rt->gc_obj_list)' failed` 并 **abort 进程**。
//! `Drop` 先取消本代工作，再清掉所有宿主持有的 `Persistent`，然后执行 GC。
//! 字段按声明顺序析构，`ctx` 在 `rt` 之前。QuickJS 在 `JS_FreeRuntime` 内释放
//! 排队的 job 参数。因此关闭期间不必执行扩展的剩余微任务。
//! 代际重载（§2.8）：整代销毁再建，新代的 `EngineConfig::generation` +1；
//! 旧代的 `kiana`/`ctx` 句柄由 `api.js` 的 `invalidate()` 置 `Failed` 并抛【逐字】stale 文案
//! （§4.6），引擎侧的 [`JsEngine::invalidate`] 只按 TS 语义记录 stale 文案（幂等、
//! 不打断在飞行中的宿主工作），以及模块名里的 `<gen>`
//! （[`JsEngine::scoped_module_name`]）。
//!
use super::{EngineResult, JsEngine};

impl Drop for JsEngine {
    fn drop(&mut self) {
        self.begin_shutdown();
        self.clear_runtime_handles();
        self.rt.run_gc();
    }
}

impl JsEngine {
    pub(crate) fn shutdown_token(&self) -> tokio_util::sync::CancellationToken {
        self.shared.shutdown_token.clone()
    }

    /// 退役已被替换的代际，即使进行中的调用仍持有引擎也立即停掉后台工作。
    pub(crate) fn begin_shutdown(&self) {
        self.shared.shutdown_token.cancel();
        self.shared.shutting_down.set(true);
        self.shared.timers.borrow_mut().clear();
        self.completions.borrow_mut().take();
        self.set_tool_permission_check(None);
        self.shared.signal_activity();
    }

    fn clear_runtime_handles(&self) {
        self.shared.pending.borrow_mut().clear();
        self.shared.handles.borrow_mut().clear();
        self.shared.persistents.borrow_mut().clear();
        self.shared.retained_callbacks.borrow_mut().clear();
        self.shared.errors.borrow_mut().clear();
        self.shared.host_kinds.borrow_mut().clear();
        self.shared.timers.borrow_mut().clear();
    }

    pub(crate) fn retain_callback(
        &self,
        id: u64,
        callback: rquickjs::Persistent<rquickjs::Function<'static>>,
    ) {
        let previous = self
            .shared
            .retained_callbacks
            .borrow_mut()
            .insert(id, callback);
        drop(previous);
    }

    pub(crate) fn retained_callback(
        &self,
        id: u64,
    ) -> Option<rquickjs::Persistent<rquickjs::Function<'static>>> {
        self.shared.retained_callbacks.borrow().get(&id).cloned()
    }

    pub(crate) fn remove_retained_callback(&self, id: u64) {
        let removed = self.shared.retained_callbacks.borrow_mut().remove(&id);
        drop(removed);
    }

    pub(crate) fn clear_retained_callbacks(&self) {
        drop(self.shared.retained_callbacks.take());
    }

    /// 引擎配置的只读引用（[`JsEngine::reload`] 以它派生下一代的配置）。
    pub fn config(&self) -> &super::EngineConfig {
        &self.shared.config
    }

    /// 当前代际号。模块名里的 `?v=<gen>-<seq>` 用它（设计文档 §2.8）。
    pub fn generation(&self) -> u64 {
        self.shared.config.generation
    }

    /// 生成带代际号的模块名：`<specifier>?v=<gen>-<seq>`（§3.4 的 `moduleCache:false` 等价）。
    ///
    /// `<seq>` 从 1 开始、每次调用 +1（`u64` 回绕），由本引擎独占；同一个 specifier
    /// 每次调用都会得到不同名字，所以模块缓存天然失效。同一个 specifier 在一次加载里应
    /// 只取一次名字（loader 负责缓存，见 `loader::load_extension_module`）。
    pub fn scoped_module_name(&self, specifier: &str) -> String {
        let seq = self.shared.module_seq.get().wrapping_add(1);
        self.shared.module_seq.set(seq);
        format!("{specifier}?v={}-{seq}", self.shared.config.generation)
    }

    /// prelude 是否已安装（crate-facade 的安装顺序见设计文档 §9.2）。
    pub fn is_installed(&self) -> bool {
        self.shared.installed.get()
    }

    /// 引擎直接持有的 `Persistent` 数量（泄漏测试用；不含宿主 handler 内部持有的）。
    ///
    /// 统计 `pending`（条目里没有 JS 值，只作计数）、句柄、持久槽、保留回调和错误。它不含
    /// 完成队列里排队的 `HostCompletion::Invoke`，也不含 `host_kinds` handler 闭包内部
    /// 的持有；需要精确断言时以 `Drop` 不 abort 为准（`tests/engine_shutdown.rs`）。
    pub fn live_persistent_count(&self) -> usize {
        self.shared.pending.borrow().len()
            + self.shared.handles.borrow().len()
            + self.shared.persistents.borrow().len()
            + self.shared.retained_callbacks.borrow().len()
            + self.shared.errors.borrow().len()
    }

    /// 未完成的宿主 promise 数量。
    pub fn pending_count(&self) -> usize {
        self.shared.pending.borrow().len()
    }

    /// 失效当前代的旧 `kiana`/`ctx`（`/reload`、会话替换；设计文档 §2.8、§4.3）。
    ///
    /// 语义与 TS 的 `ExtensionRuntime.invalidate()`（`loader.ts:195`）/
    /// `ExtensionRunner.invalidate()`（`runner.ts:726`）逐条一致：
    ///
    /// - **幂等，首次生效**：已有 stale 文案时直接返回，后续文案被忽略；
    /// - 只记录 stale 文案（[`JsEngine::stale_message`]，`api.js` 的 `assertActive()` 用它）
    ///   并（在 JS 侧）退订事件总线——事件总线订阅归 `api.js` 管，引擎不持有；
    /// - **不** reject 已在飞行中的宿主 promise，也**不**清句柄/持久槽：TS 里
    ///   `kiana.exec`/`fetch`/tool 调用会继续跑并按真实结果 settle，只有之后新的
    ///   ctx/kiana 调用才抛 stale。宿主任务继续持有 runtime 锚（见
    ///   [`super::HostCompletionSender`]），引擎销毁时不会 abort 进程。
    ///
    /// 返回值是本次调用时仍在飞行中的宿主 promise 数量（诊断用；它们会正常完成）。
    ///
    /// 必须在 `with_js` 之外调用。
    pub fn invalidate(&self, message: impl Into<String>) -> usize {
        let mut stale = self.shared.stale.borrow_mut();
        if stale.is_none() {
            *stale = Some(message.into());
        }
        drop(stale);
        self.shared.pending.borrow().len()
    }

    /// 最近一次 [`JsEngine::invalidate`] 的 stale 文案（§4.6 的【逐字】文本由调用方传入）。
    pub fn stale_message(&self) -> Option<String> {
        self.shared.stale.borrow().clone()
    }

    /// 整代销毁再建（`/reload`）：drop 旧引擎（清理全部 `Persistent`），用
    /// `generation + 1` 重建；旧引擎若已安装 prelude，新引擎也安装。
    ///
    /// 旧代的 `kiana`/`ctx` 句柄由调用方（`api.js`）在 drop 之前 `invalidate`。
    ///
    /// 失败语义：旧引擎在调用任何可能失败的步骤**之前**就已 drop；`JsEngine::with_config`
    /// 或 [`super::install`] 失败时新引擎也随之丢弃，不会回滚旧代。调用方应把 `Err`
    /// 当作致命错误。生产装配器使用可回滚的 `ExtensionHost::reload`。
    pub fn reload(engine: JsEngine) -> EngineResult<JsEngine> {
        let config = engine.config().next_generation();
        let installed = engine.is_installed();
        drop(engine);
        let engine = JsEngine::with_config(config)?;
        if installed {
            super::install(&engine)?;
        }
        Ok(engine)
    }
}
