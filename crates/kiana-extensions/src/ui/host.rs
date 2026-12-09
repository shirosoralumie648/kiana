#[cfg(feature = "tui")]
use std::sync::{Arc, Mutex};

#[cfg(feature = "tui")]
use kiana_ext_api::ui::ExtensionUiContext;
use rquickjs::Exception;

use crate::engine::EngineResult;

#[cfg(feature = "tui")]
use super::autocomplete::PROVIDER_HANDLES;
#[cfg(feature = "tui")]
use super::custom::{
    CustomFailure, boxed_to_host_value, custom_factory_from_ref, custom_options_from_args,
};
use super::dialogs::{dialog_options_from_args, optional_string_value};

// ===========================================================================
// host kind：`__kiana.promise("kiana_ui", …)` / `("kiana_autocomplete", …)`
// ===========================================================================

/// `kiana_ui` 的请求载荷。
#[derive(serde::Deserialize)]
struct UiHostRequest {
    handle: u64,
    op: String,
    #[serde(default)]
    args: serde_json::Value,
}

/// `kiana_autocomplete` 的请求载荷。
#[cfg(feature = "tui")]
#[derive(serde::Deserialize)]
struct AutocompleteHostRequest {
    handle: u64,
    #[serde(default)]
    lines: Vec<String>,
    #[serde(default)]
    cursor_line: f64,
    #[serde(default)]
    cursor_col: f64,
    #[serde(default)]
    force: bool,
}

/// `kiana_ui` 的 host kind（`js/ui/ui.js` 的四个对话框与 `custom`）。
///
/// 每个 op 都做三步：
///
/// 1. 从 payload 的 `args` 读参数（缺失字段按空串/空数组/`None`）；
/// 2. 在 `spawn_local` 上 await 对应的 [`ExtensionUiContext`] 方法；
/// 3. 用 [`crate::engine::HostCompletion::Settle`] 回填 JS Promise。
///
/// 未知 `op`、未知 UI 句柄、`custom` 缺少 `factoryRef` 都会抛 JS 异常。`custom` 的工厂抛错/
/// Promise reject 时由任务用 `ok: false` 回填，JS 侧看到的就是 rejected Promise。
pub(super) fn ui_host_kind<'js>(call: crate::engine::HostCall<'js>) -> EngineResult<()> {
    let request: UiHostRequest = call.payload_json()?;
    let Some(ui) = crate::runner::context::resolve_ui_context(request.handle) else {
        return Err(Exception::throw_message(
            call.ctx(),
            &format!("Unknown UI context: {}", request.handle),
        ));
    };
    let id = call.id();
    let sender = call.completion_sender();
    let args = request.args;
    match request.op.as_str() {
        "select" => {
            let title = args
                .get("title")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let options: Vec<String> = args
                .get("options")
                .and_then(serde_json::Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let opts = dialog_options_from_args(&args);
            tokio::task::spawn_local(async move {
                let value = ui.select(&title, &options, Some(opts)).await;
                sender.send(crate::engine::HostCompletion::Settle {
                    id,
                    ok: true,
                    value: optional_string_value(value),
                });
            });
        }
        "confirm" => {
            let title = args
                .get("title")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let message = args
                .get("message")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let opts = dialog_options_from_args(&args);
            tokio::task::spawn_local(async move {
                let value = ui.confirm(&title, &message, Some(opts)).await;
                sender.send(crate::engine::HostCompletion::Settle {
                    id,
                    ok: true,
                    value: crate::engine::HostValue::Bool(value),
                });
            });
        }
        "input" => {
            let title = args
                .get("title")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let placeholder = args
                .get("placeholder")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            let opts = dialog_options_from_args(&args);
            tokio::task::spawn_local(async move {
                let value = ui.input(&title, placeholder.as_deref(), Some(opts)).await;
                sender.send(crate::engine::HostCompletion::Settle {
                    id,
                    ok: true,
                    value: optional_string_value(value),
                });
            });
        }
        "editor" => {
            let title = args
                .get("title")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let prefill = args
                .get("prefill")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            tokio::task::spawn_local(async move {
                let value = ui.editor(&title, prefill.as_deref()).await;
                sender.send(crate::engine::HostCompletion::Settle {
                    id,
                    ok: true,
                    value: optional_string_value(value),
                });
            });
        }
        #[cfg(feature = "tui")]
        "custom" => spawn_custom_dialog(&call, &args, ui, id, sender)?,
        other => {
            return Err(Exception::throw_message(
                call.ctx(),
                &format!("unknown UI op: {other}"),
            ));
        }
    }
    Ok(())
}

#[cfg(feature = "tui")]
fn spawn_custom_dialog(
    call: &crate::engine::HostCall<'_>,
    args: &serde_json::Value,
    ui: Arc<dyn ExtensionUiContext>,
    id: u64,
    sender: crate::engine::HostCompletionSender,
) -> EngineResult<()> {
    let Some(factory_reference) = args.get("factoryRef").and_then(serde_json::Value::as_u64) else {
        return Err(Exception::throw_message(
            call.ctx(),
            "custom requires a factory function",
        ));
    };
    let failure: CustomFailure = Arc::new(Mutex::new(None));
    let factory = custom_factory_from_ref(factory_reference, Arc::clone(&failure));
    let options = custom_options_from_args(args);
    tokio::task::spawn_local(async move {
        let value = ui.custom(factory, Some(options)).await;
        let rejection = failure
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        let value = match rejection {
            // 工厂抛错/返回的 Promise reject：TS 让 `ctx.ui.custom(...)` 的 Promise
            // reject（`interactive-mode.ts:2982-2990`），扩展可以 `catch` 到。
            Some(reason) => crate::engine::HostCompletion::Settle {
                id,
                ok: false,
                value: reason,
            },
            None => crate::engine::HostCompletion::Settle {
                id,
                ok: true,
                value: boxed_to_host_value(value),
            },
        };
        sender.send(value);
    });
    Ok(())
}

/// `kiana_autocomplete` 的 host kind（JS provider 的 `getSuggestions`）。
///
/// 句柄未知时抛 JS 异常；否则在 `spawn_local` 里 `lock` provider 并 await
/// `get_suggestions`，结果编码成 `{items, prefix}`（无建议时 `undefined`）。查询用新建的
/// `CancellationToken`：JS 侧没有传取消信号，因此宿主 provider 的这次查询不可取消。
#[cfg(feature = "tui")]
pub(super) fn autocomplete_host_kind<'js>(call: crate::engine::HostCall<'js>) -> EngineResult<()> {
    let request: AutocompleteHostRequest = call.payload_json()?;
    let Some(provider) =
        PROVIDER_HANDLES.with(|handles| handles.borrow().get(&request.handle).cloned())
    else {
        return Err(Exception::throw_message(
            call.ctx(),
            &format!("Unknown autocomplete provider: {}", request.handle),
        ));
    };
    let id = call.id();
    let sender = call.completion_sender();
    tokio::task::spawn_local(async move {
        let mut provider = provider.lock().await;
        let options = kiana_tui::autocomplete::GetSuggestionsOptions::new(
            tokio_util::sync::CancellationToken::new(),
            request.force,
        );
        let value = provider
            .get_suggestions(
                &request.lines,
                request.cursor_line as usize,
                request.cursor_col as usize,
                &options,
            )
            .await;
        let value = match value {
            Some(suggestions) => crate::engine::HostValue::Json(serde_json::json!({
                "items": suggestions.items.iter().map(|item| serde_json::json!({
                    "value": item.value,
                    "label": item.label,
                    "description": item.description,
                })).collect::<Vec<_>>(),
                "prefix": suggestions.prefix,
            })),
            None => crate::engine::HostValue::Undefined,
        };
        sender.send(crate::engine::HostCompletion::Settle {
            id,
            ok: true,
            value,
        });
    });
    Ok(())
}
