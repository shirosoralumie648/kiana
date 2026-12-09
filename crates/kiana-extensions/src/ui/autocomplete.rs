use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use kiana_tui::autocomplete::{AutocompleteItem, AutocompleteProvider};
use kiana_tui::editor_component::AutocompleteProviderObject;
use rquickjs::class::Trace;
use rquickjs::function::{Opt, This};
use rquickjs::{Array, Class, Ctx, Exception, Function, JsLifetime, Object, Value};

use crate::engine::EngineResult;

use super::adapter::{json_to_value, opt_bool, with_active_ctx};
use super::select_list::select_item_from_object;
use super::values::{array_strings, opt_arg_number, opt_value};

// ===========================================================================
// 自动补全 provider 桥
// ===========================================================================

/// JS `current` provider 的共享句柄。
type SharedAutocompleteProvider = Arc<tokio::sync::Mutex<Box<dyn AutocompleteProvider>>>;

thread_local! {
    /// `AutocompleteProvider` 句柄表（交给 JS 的 `current` provider）。
    pub(super) static PROVIDER_HANDLES: RefCell<HashMap<u64, SharedAutocompleteProvider>> =
        RefCell::new(HashMap::new());
    /// 与 `PROVIDER_HANDLES` 同句柄的只读副本；用于 `getSuggestions` 持锁期间仍能
    /// 同步执行 `applyCompletion`/`triggerCharacters`/`shouldTriggerFileCompletion`。
    ///
    /// 这是一个**有界**缓存（[`SYNC_PROVIDER_HANDLE_LIMIT`]）：JS 对象没有 finalizer，
    /// 无法在 GC 时精确移除；超过上限按插入顺序淘汰最旧的条目，未命中时同步方法退回
    /// `try_lock` 路径（见各方法的实现）。
    static SYNC_PROVIDER_HANDLES: RefCell<
        HashMap<u64, std::sync::Arc<dyn AutocompleteProvider>>,
    > = RefCell::new(HashMap::new());
    /// `SYNC_PROVIDER_HANDLES` 的插入顺序（淘汰用）。
    static SYNC_PROVIDER_ORDER: RefCell<VecDeque<u64>> = const { RefCell::new(VecDeque::new()) };
    pub(super) static PROVIDER_SEQ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// [`SYNC_PROVIDER_HANDLES`] 的上限。
///
/// JS provider 对象没有 finalizer，句柄无法在 GC 时精确移除；缓存按插入顺序淘汰最旧的
/// 条目即可避免长期运行时的无界增长。被淘汰的句柄仍有 `PROVIDER_HANDLES` 里的可变句柄，
/// 同步方法会退回 `try_lock` 路径。
const SYNC_PROVIDER_HANDLE_LIMIT: usize = 64;

/// 登记一个 provider 的同步只读快照，并在超过上限时淘汰最旧的条目。
fn remember_sync_provider(handle: u64, provider: std::sync::Arc<dyn AutocompleteProvider>) {
    SYNC_PROVIDER_HANDLES.with(|handles| {
        handles.borrow_mut().insert(handle, provider);
    });
    SYNC_PROVIDER_ORDER.with(|order| {
        let mut order = order.borrow_mut();
        order.push_back(handle);
        while order.len() > SYNC_PROVIDER_HANDLE_LIMIT {
            if let Some(evicted) = order.pop_front() {
                SYNC_PROVIDER_HANDLES.with(|handles| {
                    handles.borrow_mut().remove(&evicted);
                });
            }
        }
    });
}

/// 交给 JS 的 `current` provider（`AutocompleteProvider` 原生对象）。
///
/// 实例只持有 `PROVIDER_HANDLES` 里的数字句柄。`getSuggestions` 经
/// `__kiana.promise("kiana_autocomplete", …)` 回到 Rust provider 并返回 Promise；其余成员
/// 同步读句柄表。句柄表保存 `Arc<tokio::sync::Mutex<Box<dyn AutocompleteProvider>>>`，
/// `autocomplete_host_kind` 在 `spawn_local` 里 `lock().await` 后调用 provider。句柄表是
/// 线程局部的，本文件没有删除条目的路径。
///
/// 同步成员用 `try_lock` 而不是 `blocking_lock`：这些方法在 tokio 运行时驱动的 UI 线程上
/// 执行，`blocking_lock` 会 panic；锁被在飞的 `getSuggestions` 持有时退化为默认行为
/// （不应用补全 / 无触发字符 / 允许文件补全）。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "AutocompleteProvider")]
pub struct JsAutocompleteProvider {
    #[qjs(skip_trace)]
    pub(super) handle: u64,
}

#[rquickjs::methods]
impl JsAutocompleteProvider {
    /// 内部构造器。
    #[qjs(constructor)]
    fn new() -> EngineResult<Self> {
        Ok(JsAutocompleteProvider { handle: 0 })
    }

    /// `getSuggestions(lines, cursorLine, cursorCol, options)`：返回 Promise。
    #[qjs(rename = "getSuggestions")]
    fn get_suggestions<'js>(
        &self,
        ctx: Ctx<'js>,
        lines: Value<'js>,
        cursor_line: Opt<Value<'js>>,
        cursor_col: Opt<Value<'js>>,
        options: Opt<Value<'js>>,
    ) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            let kiana: Object = ctx.globals().get("__kiana")?;
            let promise: Function = kiana.get("promise")?;
            let lines = array_strings(&ctx, lines)?;
            let cursor_line = opt_arg_number(&ctx, &cursor_line).unwrap_or(0.0);
            let cursor_col = opt_arg_number(&ctx, &cursor_col).unwrap_or(0.0);
            let force = opt_value(&options)
                .and_then(|value| value.as_object().cloned())
                .map(|object| opt_bool(&object, "force").ok().flatten().unwrap_or(false))
                .unwrap_or(false);
            let payload = serde_json::json!({
                "handle": self.handle,
                "lines": lines,
                "cursorLine": cursor_line,
                "cursorCol": cursor_col,
                "force": force,
            });
            promise.call((
                This(kiana),
                "kiana_autocomplete",
                json_to_value(&ctx, &payload)?,
            ))
        })
    }

    /// `applyCompletion(lines, cursorLine, cursorCol, item, prefix)`。
    #[qjs(rename = "applyCompletion")]
    fn apply_completion<'js>(
        &self,
        ctx: Ctx<'js>,
        lines: Value<'js>,
        cursor_line: Opt<Value<'js>>,
        cursor_col: Opt<Value<'js>>,
        item: Value<'js>,
        prefix: Opt<String>,
    ) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            let lines = array_strings(&ctx, lines)?;
            let cursor_line = opt_arg_number(&ctx, &cursor_line).unwrap_or(0.0) as usize;
            let cursor_col = opt_arg_number(&ctx, &cursor_col).unwrap_or(0.0) as usize;
            let Some(object) = item.as_object() else {
                return Err(Exception::throw_message(&ctx, "item is not an object"));
            };
            let selected = select_item_from_object(&ctx, object.clone().into_value())?;
            let mut item = AutocompleteItem::new(selected.value, selected.label);
            item.description = selected.description;
            let prefix = prefix.0.unwrap_or_default();
            // 优先使用与句柄关联的只读副本：它不参与 `getSuggestions` 的异步互斥，
            // 因此即使一次查询在飞，`applyCompletion` 仍能同步执行（TS 语义）。
            if let Some(result) = SYNC_PROVIDER_HANDLES.with(|handles| {
                handles.borrow().get(&self.handle).map(|provider| {
                    provider.apply_completion(&lines, cursor_line, cursor_col, &item, &prefix)
                })
            }) {
                return json_to_value(
                    &ctx,
                    &serde_json::json!({
                        "lines": result.lines,
                        "cursorLine": result.cursor_line,
                        "cursorCol": result.cursor_col,
                    }),
                );
            }
            let provider =
                PROVIDER_HANDLES.with(|handles| handles.borrow().get(&self.handle).cloned());
            let Some(provider) = provider else {
                return Ok(Value::new_undefined(ctx.clone()));
            };
            let Ok(provider) = provider.try_lock() else {
                // 非 JS provider 没有同步副本；provider 正被 getSuggestions 的异步任务持有
                // （同一线程）时，blocking_lock 会 panic，退化为“不应用补全”的当前文本。
                return json_to_value(
                    &ctx,
                    &serde_json::json!({
                        "lines": lines,
                        "cursorLine": cursor_line,
                        "cursorCol": cursor_col,
                    }),
                );
            };
            let result = provider.apply_completion(&lines, cursor_line, cursor_col, &item, &prefix);
            let json = serde_json::json!({
                "lines": result.lines,
                "cursorLine": result.cursor_line,
                "cursorCol": result.cursor_col,
            });
            json_to_value(&ctx, &json)
        })
    }

    /// `triggerCharacters`。
    #[qjs(get, rename = "triggerCharacters")]
    fn trigger_characters<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            let characters = if let Some(characters) = SYNC_PROVIDER_HANDLES.with(|handles| {
                handles
                    .borrow()
                    .get(&self.handle)
                    .map(|provider| provider.trigger_characters())
            }) {
                characters
            } else {
                let provider =
                    PROVIDER_HANDLES.with(|handles| handles.borrow().get(&self.handle).cloned());
                let Some(provider) = provider else {
                    return Ok(Value::new_undefined(ctx.clone()));
                };
                let Ok(provider) = provider.try_lock() else {
                    return Ok(Value::new_undefined(ctx.clone()));
                };
                provider.trigger_characters()
            };
            match characters {
                Some(characters) => {
                    let array = Array::new(ctx.clone())?;
                    for (index, character) in characters.iter().enumerate() {
                        array.set(
                            index,
                            rquickjs::String::from_str(ctx.clone(), &character.to_string())?,
                        )?;
                    }
                    Ok(array.into_value())
                }
                None => Ok(Value::new_undefined(ctx.clone())),
            }
        })
    }

    /// `shouldTriggerFileCompletion(lines, cursorLine, cursorCol)`。
    #[qjs(rename = "shouldTriggerFileCompletion")]
    fn should_trigger_file_completion<'js>(
        &self,
        ctx: Ctx<'js>,
        lines: Value<'js>,
        cursor_line: Opt<Value<'js>>,
        cursor_col: Opt<Value<'js>>,
    ) -> EngineResult<bool> {
        with_active_ctx(ctx.clone(), || {
            let lines = array_strings(&ctx, lines)?;
            let cursor_line = opt_arg_number(&ctx, &cursor_line).unwrap_or(0.0) as usize;
            let cursor_col = opt_arg_number(&ctx, &cursor_col).unwrap_or(0.0) as usize;
            if let Some(value) = SYNC_PROVIDER_HANDLES.with(|handles| {
                handles.borrow().get(&self.handle).map(|provider| {
                    provider.should_trigger_file_completion(&lines, cursor_line, cursor_col)
                })
            }) {
                return Ok(value);
            }
            let provider =
                PROVIDER_HANDLES.with(|handles| handles.borrow().get(&self.handle).cloned());
            let Some(provider) = provider else {
                return Ok(true);
            };
            let Ok(provider) = provider.try_lock() else {
                return Ok(true);
            };
            Ok(provider.should_trigger_file_completion(&lines, cursor_line, cursor_col))
        })
    }
}

/// 宿主把 Rust `AutocompleteProvider` 交给 JS 自定义编辑器时的装箱约定。
///
/// `EditorComponent::set_autocomplete_provider` 的冻结类型是 `Box<dyn Any>`；宿主用本包装
/// （或直接装箱 `Box<dyn AutocompleteProvider>`）即可让 `JsEditorComponent` 把它转成 JS
/// 原生 provider 句柄交给 `editor.setAutocompleteProvider(...)`。
pub struct NativeAutocompleteProvider(pub Box<dyn AutocompleteProvider>);

/// 把 Rust provider 包成 JS 可见的原生 `AutocompleteProvider` 实例（句柄表 + 原生类）。
pub(crate) fn autocomplete_provider_value<'js>(
    ctx: &Ctx<'js>,
    provider: AutocompleteProviderObject,
) -> EngineResult<Value<'js>> {
    let provider: Box<dyn AutocompleteProvider> =
        match provider.downcast::<NativeAutocompleteProvider>() {
            Ok(wrapped) => wrapped.0,
            Err(other) => match other.downcast::<Box<dyn AutocompleteProvider>>() {
                Ok(double) => *double,
                Err(_) => {
                    return Err(Exception::throw_message(
                        ctx,
                        "unsupported autocomplete provider object",
                    ));
                }
            },
        };
    let handle = PROVIDER_SEQ.with(|seq| {
        let handle = seq.get().wrapping_add(1).max(1);
        seq.set(handle);
        handle
    });
    let sync_snapshot = provider.sync_snapshot();
    PROVIDER_HANDLES.with(|handles| {
        handles
            .borrow_mut()
            .insert(handle, Arc::new(tokio::sync::Mutex::new(provider)));
    });
    if let Some(snapshot) = sync_snapshot {
        remember_sync_provider(handle, snapshot);
    }
    let instance = Class::instance(ctx.clone(), JsAutocompleteProvider { handle })?;
    Ok(instance.into_value())
}
