use std::cell::RefCell;

use kiana_ai::types::JsonValue;

thread_local! {
    /// 最近一次标准事件 handler 调用后读回的**完整事件对象**（JSON）。
    ///
    /// TS 的 handler 拿到的是 runner 构造的事件对象本身，`before_provider_headers.headers`、
    /// `tool_call.input`、`before_agent_start.systemPromptOptions`、边界事件的
    /// `event.entries` 都是共享对象：原地修改对后续 handler 与最终返回值可见。
    /// `kiana-ext-api` 的 `ExtensionHandlerFn` 按值传事件且只能返回结果，所以适配器在调用后
    /// 把同一个 JS 事件对象整体读回，由 `runner/dispatch.rs` 的 host 桥放进结果信封；JS 侧
    /// 的 `callHandler` 再把字段写回自己的事件对象，恢复共享语义。
    static HANDLER_EVENT_MUTATION: RefCell<Option<JsonValue>> = const { RefCell::new(None) };
    /// `context` / `context_with_system` handler 是否按**引用**改动了事件的 `messages`
    /// 数组（TS 的 `sameMessages` 引用比较；只在同一个 JS 运行时里可测）。
    static HANDLER_MESSAGES_CHANGED: RefCell<Option<bool>> = const { RefCell::new(None) };
    /// 最近一次标准事件 handler 调用后，事件各顶层属性的**引用变化**（`same`/`changed`）。
    ///
    /// TS 对逐 handler 重建的事件对象（`{ ...event, message: currentMessage }`、
    /// `{ type, headers }` 等）只观察嵌套共享对象的**原地修改**；handler 重新赋值
    /// `event.headers` 不影响 runner。JSON 读回无法区分两者，因此在 JS 运行时里逐属性
    /// 比较调用前后的 JS 值引用，交给 `dispatch.js` 决定是否采纳。
    static HANDLER_EVENT_REFS: RefCell<Option<JsonValue>> = const { RefCell::new(None) };
    /// `input` handler 返回的 `images` 是否与调用前事件的 `images` 是同一个 JS 引用
    /// （TS 的 `result.images ?? currentImages` + `currentImages !== images` 判定）。
    static HANDLER_INPUT_IMAGES_SAME_REF: RefCell<Option<bool>> = const { RefCell::new(None) };
    /// 最近一次 JS 异常被物化成 [`JsCallbackError`](super::js_callbacks::JsCallbackError) 时的 `error.stack`。
    ///
    /// `JsCallbackError` 只有 `name`/`message`（`kiana-ext-api` 的错误通道是 boxed error），
    /// 但 TS 的 `ExtensionError.stack` 记录的是扩展原始抛出的栈，`runner/dispatch.rs`
    /// 在拒绝 handler 调用时取走它。
    static LAST_JS_ERROR_STACK: RefCell<Option<String>> = const { RefCell::new(None) };
    /// `bindCore` 之后 `runtime.registerProvider(...)` 等即时动作的失败文本。
    ///
    /// TS 把这些方法替换成直接调用 `ModelRegistry` 的闭包，注册失败会**同步抛出**到扩展
    /// 的 `kiana.registerProvider(...)` 调用点（未捕获时由所在事件 handler 的 catch 上报）。
    /// `kiana-ext-api` 的 `ExtensionRuntime` 动作签名返回 `()`（冻结契约），因此失败经这个
    /// 线程本地槽回到 JS 宿主原语，由 `register_*_checked` 转成 JS 异常。
    static PROVIDER_ACTION_ERROR: RefCell<Option<String>> = const { RefCell::new(None) };
    /// `project_trust` handler 的失败文本（`ProjectTrustHandler` 没有错误通道）。
    static PROJECT_TRUST_FAILURE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// 取走最近一次标准事件 handler 读回的事件对象（由 `runner/dispatch.rs` 的 host 桥调用）。
pub(crate) fn take_handler_event_mutation() -> Option<JsonValue> {
    HANDLER_EVENT_MUTATION.with(|slot| slot.borrow_mut().take())
}

pub(super) fn set_handler_event_mutation(event: JsonValue) {
    HANDLER_EVENT_MUTATION.with(|slot| *slot.borrow_mut() = Some(event));
}

/// 取走最近一次标准事件 handler 的顶层属性引用变化（由 host 桥放进结果信封）。
pub(crate) fn take_handler_event_refs() -> Option<JsonValue> {
    HANDLER_EVENT_REFS.with(|slot| slot.borrow_mut().take())
}

pub(super) fn set_handler_event_refs(refs: JsonValue) {
    HANDLER_EVENT_REFS.with(|slot| *slot.borrow_mut() = Some(refs));
}

/// 取走 `input` handler 返回的 `images` 是否与调用前同一引用。
pub(crate) fn take_handler_input_images_same_ref() -> Option<bool> {
    HANDLER_INPUT_IMAGES_SAME_REF.with(|slot| slot.borrow_mut().take())
}

pub(super) fn set_handler_input_images_same_ref(value: Option<bool>) {
    HANDLER_INPUT_IMAGES_SAME_REF.with(|slot| *slot.borrow_mut() = value);
}

/// 取走最近一次 `context` handler 是否按引用改动 `messages` 的标志（由 host 桥调用）。
pub(crate) fn take_handler_messages_changed() -> Option<bool> {
    HANDLER_MESSAGES_CHANGED.with(|slot| slot.borrow_mut().take())
}

pub(super) fn set_handler_messages_changed(changed: bool) {
    HANDLER_MESSAGES_CHANGED.with(|slot| *slot.borrow_mut() = Some(changed));
}

/// 读取（不取走）最近一次 `context` handler 的引用变更标志；host 桥随后用
/// [`take_handler_messages_changed`] 取走它。
pub(super) fn handler_messages_changed() -> Option<bool> {
    HANDLER_MESSAGES_CHANGED.with(|slot| *slot.borrow())
}

/// 取走最近一次 JS 异常的 `stack`（由 host 桥在拒绝 handler 调用时调用）。
pub(crate) fn take_last_js_error_stack() -> Option<String> {
    LAST_JS_ERROR_STACK.with(|slot| slot.borrow_mut().take())
}

pub(super) fn set_last_js_error_stack(stack: Option<String>) {
    LAST_JS_ERROR_STACK.with(|slot| *slot.borrow_mut() = stack);
}

/// 记录一次即时 provider / 虚拟模型注册动作的失败（由 runner 的 `bind_core` 闭包调用）。
pub(crate) fn set_provider_action_error(message: String) {
    PROVIDER_ACTION_ERROR.with(|slot| *slot.borrow_mut() = Some(message));
}

pub(super) fn take_provider_action_error() -> Option<String> {
    PROVIDER_ACTION_ERROR.with(|slot| slot.borrow_mut().take())
}

pub(super) fn clear_provider_action_error() {
    PROVIDER_ACTION_ERROR.with(|slot| *slot.borrow_mut() = None);
}

/// 取走 `project_trust` handler 的失败文本（由 `runner/dispatch.rs` 的 host 桥调用）。
pub(crate) fn take_project_trust_handler_failure() -> Option<String> {
    PROJECT_TRUST_FAILURE.with(|slot| slot.borrow_mut().take())
}

pub(super) fn set_project_trust_handler_failure(message: String) {
    PROJECT_TRUST_FAILURE.with(|slot| *slot.borrow_mut() = Some(message));
}
