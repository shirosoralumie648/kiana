use std::sync::Arc;

use kiana_ai::types::JsonValue;
use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::types::{
    CommandHandler, ExtensionCommandContextApi, ExtensionContextApi, ShortcutHandler,
};
use rquickjs::{Ctx, Function, Object};

use crate::engine::EngineResult;

use super::bridges::{ExtensionErrorReport, report_extension_error};
use super::js_callbacks::{JsArg, JsCallback};

/// `registerCommand` 保存的 `{ name, sourceInfo, ...options }` 对象（命令 handler 的 `this`）。
///
/// TS `extension.commands.set(name, { name, sourceInfo, ...options })`，`agent-session.ts`
/// 以 `command.handler(args, ctx)` 调用；`sourceInfo` 在 JS 侧没有对应的公开物化通道，这里
/// 只复制 options 的可枚举自有属性（`options.name` 按展开顺序覆盖 `name`）。
pub(super) fn command_receiver<'js>(
    ctx: &Ctx<'js>,
    name: &str,
    options: &Object<'js>,
) -> EngineResult<Object<'js>> {
    let make: Function<'js> = ctx.eval("(name, options) => Object.assign({ name }, options)")?;
    make.call((name.to_string(), options.clone()))
}

/// JS 命令 handler 适配器。
pub(super) struct JsCommandHandler {
    pub(super) callback: JsCallback,
    pub(super) extension_path: String,
}

impl JsCommandHandler {
    pub(super) fn into_handler(self) -> CommandHandler {
        Arc::new(
            move |args: String, ctx: Arc<dyn ExtensionCommandContextApi>| {
                let callback = self.callback;
                let extension_path = self.extension_path.clone();
                Box::pin(async move {
                    let result = callback
                        .call_async(vec![
                            JsArg::Json(JsonValue::String(args)),
                            JsArg::CommandContext(ctx),
                        ])
                        .await;
                    if let Err(error) = result {
                        // `CommandHandler` 的签名没有错误通道（冻结契约）；经 runner 安装的
                        // 上报器把错误变成 TS 的用户可见 `Extension "<path>" error: <message>`。
                        report_extension_error(ExtensionErrorReport {
                            extension_path,
                            event: "command".to_string(),
                            error: error.message,
                            stack: None,
                        });
                    }
                }) as LocalBoxFuture<'static, ()>
            },
        )
    }
}

/// JS 快捷键 handler 适配器。
pub(super) struct JsShortcutHandler {
    pub(super) callback: JsCallback,
    pub(super) extension_path: String,
}

impl JsShortcutHandler {
    pub(super) fn into_handler(self) -> ShortcutHandler {
        Arc::new(move |ctx: Arc<dyn ExtensionContextApi>| {
            let callback = self.callback;
            let extension_path = self.extension_path.clone();
            Box::pin(async move {
                // TS 的 `ExtensionShortcut.handler` 收 `ExtensionContext`（基础视图）。
                if let Err(error) = callback.call_async(vec![JsArg::Context(ctx)]).await {
                    report_extension_error(ExtensionErrorReport {
                        extension_path,
                        event: "shortcut".to_string(),
                        error: error.message,
                        stack: None,
                    });
                }
            }) as LocalBoxFuture<'static, ()>
        })
    }
}
