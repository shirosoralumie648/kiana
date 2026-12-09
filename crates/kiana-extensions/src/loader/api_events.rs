use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use kiana_ai::types::JsonValue;
use kiana_core::event_bus::{EventBus, Unsubscribe};
use rquickjs::Value;

use super::api_entry::{ApiEntry, EventHandlerFn};
use super::js_callbacks::{JsArg, JsCallResult, JsCallback, JsCallbackError};

thread_local! {
    /// 事件总线订阅表：id → 已跟踪的退订闭包。
    pub(super) static JS_SUBSCRIPTIONS: RefCell<HashMap<u64, JsSubscription>> = RefCell::new(HashMap::new());
    /// `kiana.on()` 返回的退订闭包：id → 删除动作（捕获 `Weak<ApiEntry>`，故只能放这里）。
    pub(super) static HANDLER_REMOVERS: RefCell<HashMap<u64, Box<dyn FnOnce()>>> = RefCell::new(HashMap::new());
    /// 扩展实例 id → `ApiEntry`（host kind 的异步动作按 id 找回条目）。
    pub(super) static API_ENTRIES: RefCell<HashMap<u64, std::rc::Weak<ApiEntry>>> = RefCell::new(HashMap::new());
    /// 扩展实例 id 序号。
    static NEXT_ENTRY_ID: Cell<u64> = const { Cell::new(1) };
    /// `kiana.events.emit` 派发期间当前 channel 的**活对象**（`Value<'js>` 指针）。
    ///
    /// TS 的 `EventEmitter.emit(channel, data)` 把同一个对象引用交给该 channel 的所有 handler；
    /// `kiana_core::event_bus` 的冻结契约只能传 `JsonValue`（每 handler 一份克隆），因此 JS 发起的
    /// emit 在当前同步调用栈里额外记录活对象：JS handler 适配器直接用这个对象（引用相等、
    /// `undefined`/函数保留、handler 之间的就地修改可见），Rust handler 仍收到 JSON 克隆。
    /// 栈式保存以支持 handler 内再次 `emit`（嵌套 emit 结束后恢复外层对象）。
    static LIVE_EVENT_VALUES: RefCell<Vec<(String, usize, usize)>> = const { RefCell::new(Vec::new()) };
}

/// 在一次 `kiana.events.emit` 的同步派发期间记录活对象（见 [`LIVE_EVENT_VALUES`]）。
pub(super) struct LiveEventGuard<'value, 'js> {
    _value: std::marker::PhantomData<&'value Value<'js>>,
}

impl<'value, 'js> LiveEventGuard<'value, 'js> {
    pub(super) fn enter(channel: &str, value: &'value Value<'js>) -> Self {
        LIVE_EVENT_VALUES.with(|stack| {
            stack.borrow_mut().push((
                channel.to_string(),
                value.ctx().as_raw().as_ptr() as usize,
                value as *const Value<'js> as usize,
            ));
        });
        Self {
            _value: std::marker::PhantomData,
        }
    }
}

impl Drop for LiveEventGuard<'_, '_> {
    fn drop(&mut self) {
        LIVE_EVENT_VALUES.with(|stack| {
            stack.borrow_mut().pop();
        });
    }
}

/// 当前 channel 是否有一个正在派发的活对象；有则返回其指针。
pub(super) fn live_event_value(channel: &str, owner: usize) -> Option<usize> {
    LIVE_EVENT_VALUES.with(|stack| {
        stack
            .borrow()
            .last()
            .filter(|(name, ctx, _)| name == channel && *ctx == owner)
            .map(|(_, _, pointer)| *pointer)
    })
}

/// 调一个事件 handler：若当前已在 JS 事务里，用该事务的 `Ctx`（同步重入），否则新开
/// 一次 `with_js`。`kiana.events.emit` 派发期间改用该次 emit 的**活对象**（引用相等）。
pub(super) fn call_event_handler(
    callback: &JsCallback,
    channel: &str,
    args: Vec<JsArg>,
) -> Result<JsCallResult, JsCallbackError> {
    let mut args = args;
    if let Some(pointer) = live_event_value(channel, callback.owner) {
        args = vec![JsArg::LiveValue(pointer)];
    }
    callback.call(args)
}

pub(super) fn next_entry_id() -> u64 {
    NEXT_ENTRY_ID.with(|cell| {
        let id = cell.get();
        cell.set(id.wrapping_add(1));
        id
    })
}

pub(super) fn entry_for_id(id: u64) -> Option<Rc<ApiEntry>> {
    API_ENTRIES.with(|entries| entries.borrow().get(&id).and_then(std::rc::Weak::upgrade))
}

pub(super) fn release_generation_subscriptions(owner: usize) {
    let removed = JS_SUBSCRIPTIONS
        .try_with(|subscriptions| {
            subscriptions
                .borrow_mut()
                .extract_if(|_, (_, callback)| {
                    callback.is_some_and(|callback| callback.owner == owner)
                })
                .map(|(_, subscription)| subscription)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    // An unsubscriber may call back into the event bus. Release the table borrow first.
    for (unsubscribe, callback) in removed {
        unsubscribe();
        if let Some(callback) = callback {
            callback.release();
        }
    }
}

/// `kiana.events` 的 Rust 路径实现：把订阅登记到 `runtime.trackEventBusSubscription`
/// （TS 的 `createExtensionAPI` 对 `events` 字段做了同样的包装）。
///
/// 只持有 `entry_id`（`Send + Sync`），方法在调用线程查 [`API_ENTRIES`]。
pub(super) struct ApiEventBus {
    pub(super) entry_id: u64,
}

impl EventBus for ApiEventBus {
    fn emit(&self, channel: &str, data: JsonValue) {
        if let Some(entry) = entry_for_id(self.entry_id) {
            let _ = entry.events_emit_checked(channel, data);
        }
    }

    fn on(&self, channel: &str, handler: EventHandlerFn) -> Unsubscribe {
        let Some(entry) = entry_for_id(self.entry_id) else {
            return Box::new(|| {});
        };
        match entry.register_event_subscription(channel, handler, None) {
            Ok(id) => Box::new(move || {
                JS_SUBSCRIPTIONS.with(|subscriptions| {
                    if let Some((unsubscribe, callback)) = subscriptions.borrow_mut().remove(&id) {
                        unsubscribe();
                        if let Some(callback) = callback {
                            callback.release();
                        }
                    }
                });
            }),
            Err(_) => Box::new(|| {}),
        }
    }

    fn clear(&self) {
        if let Some(entry) = entry_for_id(self.entry_id) {
            entry.event_bus.clear();
        }
    }
}

/// 事件总线订阅表的值：已跟踪的退订闭包 + 可选的 JS 回调（退订时释放持久槽）。
type JsSubscription = (Box<dyn FnOnce()>, Option<JsCallback>);
