use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use kiana_ext_api::ui::ExtensionUIDialogOptions;
use rquickjs::{Ctx, Function, Value};

use crate::engine::EngineResult;

use super::adapter::{self, JsArg, call_method, store_ref};

// ===========================================================================
// 异步桥：对话框信号、custom、autocomplete
// ===========================================================================

thread_local! {
    /// `AbortSignal` → `CancellationToken` 的登记表（`__kiana_ui_link_signal`）。
    static SIGNAL_TOKENS: RefCell<HashMap<u64, tokio_util::sync::CancellationToken>> =
        RefCell::new(HashMap::new());
    static SIGNAL_SEQ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };

}

/// 把一个 JS `AbortSignal` 关联到取消令牌，返回令牌 id。
///
/// 令牌放进线程局部的 `SIGNAL_TOKENS`，等 `dialog_options_from_args` 在对话框启动时
/// `remove` 取走（一个 id 只能消费一次）。abort 监听器的引用只在真正 abort 时释放；
/// 未 abort 的监听器引用会保留到引擎销毁。
pub(super) fn link_signal<'js>(ctx: &Ctx<'js>, signal: Value<'js>) -> EngineResult<u64> {
    let token = tokio_util::sync::CancellationToken::new();
    let id = SIGNAL_SEQ.with(|seq| {
        let id = seq.get().wrapping_add(1).max(1);
        seq.set(id);
        id
    });
    SIGNAL_TOKENS.with(|tokens| tokens.borrow_mut().insert(id, token.clone()));
    let reference_slot: Rc<std::cell::Cell<Option<u64>>> = Rc::new(std::cell::Cell::new(None));
    let slot = Rc::clone(&reference_slot);
    let callback = Function::new(ctx.clone(), move || {
        token.cancel();
        // abort 监听器只会触发一次：触发后释放回调引用（TS 里监听器随 signal 一起被 GC）。
        if let Some(reference) = slot.take() {
            adapter::release_ref(reference);
        }
    })?;
    if let Some(object) = signal.as_object() {
        let reference = store_ref(ctx, callback.into_value())?;
        reference_slot.set(Some(reference));
        let _ = call_method::<Value>(
            ctx,
            object,
            "addEventListener",
            &[JsArg::str("abort"), JsArg::Ref(reference)],
        )?;
    }
    Ok(id)
}

/// 从 host payload 解析对话框选项（`signalId` / `timeout`）。
///
/// `ui.js` 的 `linkSignal` 对**已中止**的 `AbortSignal` 返回 `-1`（不登记句柄）。
/// 这里把 `-1` 还原成一个已取消的 token：`ExtensionUiContext` 的对话框早退检查
/// （`opts.signal?.aborted`，`rpc-mode.ts:97-99` / `UiPromptContext`）于是立即返回默认值，
/// 不会发出 TS 从不发送的 `extension_ui_request`。
///
/// 非负 id 用 `remove` 从 `SIGNAL_TOKENS` 取走（正常路径只消费一次）；表里没有该 id 时
/// `signal` 保持 `None`（对话框因此不可取消）。
pub(super) fn dialog_options_from_args(args: &serde_json::Value) -> ExtensionUIDialogOptions {
    let mut options = ExtensionUIDialogOptions::default();
    if let Some(signal_id) = args.get("signalId").and_then(serde_json::Value::as_i64) {
        if signal_id == -1 {
            let token = tokio_util::sync::CancellationToken::new();
            token.cancel();
            options.signal = Some(token);
        } else if let Ok(signal_id) = u64::try_from(signal_id) {
            options.signal = SIGNAL_TOKENS.with(|tokens| tokens.borrow_mut().remove(&signal_id));
        }
    }
    if let Some(timeout) = args.get("timeout").and_then(serde_json::Value::as_f64) {
        options.timeout = Some(timeout);
    }
    options
}

/// `Option<String>` → `HostValue`。
pub(super) fn optional_string_value(value: Option<String>) -> crate::engine::HostValue {
    match value {
        Some(text) => crate::engine::HostValue::String(text),
        None => crate::engine::HostValue::Undefined,
    }
}
