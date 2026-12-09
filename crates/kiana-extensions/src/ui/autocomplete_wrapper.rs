use std::sync::Arc;

use kiana_ext_api::ui::AutocompleteProviderFactory;
use kiana_tui::autocomplete::{AutocompleteItem, AutocompleteProvider};
use rquickjs::function::{Opt, This};
use rquickjs::{Class, Ctx, Function, Object, Value};

use crate::engine::EngineResult;

use super::adapter::{
    self, JsArg, JsEngineSlot, call_method, json_to_value, load_ref, store_ref, strings_from_array,
    value_to_json, with_engine_js,
};
use super::autocomplete::{JsAutocompleteProvider, PROVIDER_HANDLES, PROVIDER_SEQ};
use super::loaders::abort_signal_for_token;
use super::values::{opt_value, strings_to_js};

/// JS provider → Rust [`AutocompleteProvider`]（`getSuggestions` 经 Promise 桥）。
pub(super) struct JsAutocompleteProviderWrapper {
    pub(super) reference: u64,
    pub(super) fallback: Arc<tokio::sync::Mutex<Box<dyn AutocompleteProvider>>>,
}

type SuggestionsSender =
    Arc<std::sync::Mutex<Option<tokio::sync::oneshot::Sender<Option<serde_json::Value>>>>>;

fn subscribe_to_suggestions<'js>(
    ctx: &Ctx<'js>,
    result: Value<'js>,
    sender: &SuggestionsSender,
) -> bool {
    let Some(result_object) = result.as_object() else {
        return false;
    };
    let then: Option<Value> = result_object.get("then").ok().flatten();
    let Some(then) = then.as_ref().and_then(|value| value.as_function()) else {
        return false;
    };
    let sender_slot = Arc::clone(sender);
    let ok = Function::new(
        ctx.clone(),
        move |value: Opt<Value<'_>>| -> EngineResult<()> {
            let json = opt_value(&value).and_then(|value| {
                let value_ctx = value.ctx().clone();
                value_to_json(&value_ctx, value).ok()
            });
            if let Some(sender) = sender_slot
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take()
            {
                let _ = sender.send(json);
            }
            Ok(())
        },
    );
    let Ok(ok) = ok else {
        return false;
    };
    let sender_slot = Arc::clone(sender);
    let err = Function::new(
        ctx.clone(),
        move |_error: Opt<Value<'_>>| -> EngineResult<()> {
            if let Some(sender) = sender_slot
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take()
            {
                let _ = sender.send(None);
            }
            Ok(())
        },
    );
    let Ok(err) = err else {
        return false;
    };
    let _: EngineResult<Value> = then.call((This(result_object.clone()), ok, err));
    true
}

impl AutocompleteProvider for JsAutocompleteProviderWrapper {
    fn sync_snapshot(&self) -> Option<std::sync::Arc<dyn AutocompleteProvider>> {
        // 包装只持有 JS 引用 id 与回退句柄，复制两份不会共享可变 Rust 状态；同步方法
        // 因此可以在 `getSuggestions` 持锁期间独立执行。
        Some(std::sync::Arc::new(JsAutocompleteProviderWrapper {
            reference: self.reference,
            fallback: Arc::clone(&self.fallback),
        }))
    }

    fn trigger_characters(&self) -> Option<Vec<char>> {
        let engine = JsEngineSlot::current()?;
        let reference = self.reference;
        with_engine_js(&engine, |ctx| -> Option<Vec<char>> {
            let value = load_ref(&ctx, reference).ok()?;
            let object = value.as_object()?;
            let characters: Option<Value> = object.get("triggerCharacters").ok()?;
            let characters = characters?;
            if characters.is_undefined() || characters.is_null() {
                return None;
            }
            let array = characters.as_array()?;
            let strings = strings_from_array(array).ok()?;
            Some(
                strings
                    .into_iter()
                    .filter_map(|text| text.chars().next())
                    .collect(),
            )
        })
    }

    fn get_suggestions<'a>(
        &'a mut self,
        lines: &'a [String],
        cursor_line: usize,
        cursor_col: usize,
        options: &'a kiana_tui::autocomplete::GetSuggestionsOptions,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Option<kiana_tui::autocomplete::AutocompleteSuggestions>,
                > + Send
                + 'a,
        >,
    > {
        let lines = lines.to_vec();
        let force = options.force;
        let reference = self.reference;
        let fallback = Arc::clone(&self.fallback);
        Box::pin(async move {
            let (sender, receiver) = tokio::sync::oneshot::channel::<Option<serde_json::Value>>();
            let sender = std::sync::Arc::new(std::sync::Mutex::new(Some(sender)));
            // 先把调用排进当前事务；引擎不在、对象或方法缺失时 dispatched=false。
            let dispatched = match JsEngineSlot::current() {
                Some(engine) => with_engine_js(&engine, |ctx| -> bool {
                    let value = match load_ref(&ctx, reference) {
                        Ok(value) => value,
                        Err(_) => return false,
                    };
                    let Some(object) = value.as_object() else {
                        return false;
                    };
                    let get_suggestions: Option<Value> =
                        object.get("getSuggestions").ok().flatten();
                    let Some(function) = get_suggestions
                        .as_ref()
                        .and_then(|value| value.as_function())
                    else {
                        return false;
                    };
                    let lines_value = match strings_to_js(&ctx, &lines) {
                        Ok(array) => array.into_value(),
                        Err(_) => return false,
                    };
                    let options_object = match Object::new(ctx.clone()) {
                        Ok(object) => object,
                        Err(_) => return false,
                    };
                    // TS 的编辑器总是传 `{ signal, force }`（`editor.ts:2374-2379`）。
                    let _ = options_object.set("force", force);
                    // TS 的 `GetSuggestionsOptions` 是 `{ signal: AbortSignal; force?: boolean }`
                    // （`autocomplete.ts:268-297`）；仓库里的示例直接读 `options.signal.aborted`
                    // （`github-issue-autocomplete.ts:105`），缺少 `signal` 会让 provider 抛错。
                    if let Ok(signal) = abort_signal_for_token(&ctx, &options.signal) {
                        let _ = options_object.set("signal", signal);
                    }
                    let call = function.call((
                        This(object.clone()),
                        lines_value,
                        cursor_line as f64,
                        cursor_col as f64,
                        options_object,
                    ));
                    let Ok(result) = call else {
                        let _ = ctx.catch();
                        return false;
                    };
                    let result: Value = result;
                    subscribe_to_suggestions(&ctx, result, &sender)
                }),
                None => false,
            };
            if !dispatched {
                // JS 侧不可用：交给宿主传入的 provider（`addAutocompleteProvider` 的原入参）。
                let mut fallback = fallback.lock().await;
                return fallback
                    .get_suggestions(&lines, cursor_line, cursor_col, options)
                    .await;
            }
            // resolve 值按 `{ items, prefix }` 解析；reject、形状不符或引擎丢失都按“无建议”返回。
            let json = receiver.await.ok().flatten();
            let json = json?;
            let items = json.get("items")?.as_array()?;
            let mut suggestions = Vec::with_capacity(items.len());
            for item in items {
                let value = item.get("value")?.as_str()?.to_owned();
                let label = item
                    .get("label")
                    .and_then(|label| label.as_str())
                    .unwrap_or(&value)
                    .to_owned();
                let mut parsed = AutocompleteItem::new(value, label);
                parsed.description = item
                    .get("description")
                    .and_then(|description| description.as_str())
                    .map(str::to_owned);
                suggestions.push(parsed);
            }
            let prefix = json
                .get("prefix")
                .and_then(|prefix| prefix.as_str())
                .unwrap_or("")
                .to_owned();
            Some(kiana_tui::autocomplete::AutocompleteSuggestions {
                items: suggestions,
                prefix,
            })
        })
    }

    fn apply_completion(
        &self,
        lines: &[String],
        cursor_line: usize,
        cursor_col: usize,
        item: &AutocompleteItem,
        prefix: &str,
    ) -> kiana_tui::autocomplete::ApplyCompletionResult {
        let engine = JsEngineSlot::current();
        if let Some(engine) = engine {
            let reference = self.reference;
            if let Some(result) = with_engine_js(
                &engine,
                |ctx| -> Option<kiana_tui::autocomplete::ApplyCompletionResult> {
                    let value = load_ref(&ctx, reference).ok()?;
                    let object = value.as_object()?;
                    let lines_value = strings_to_js(&ctx, lines).ok()?.into_value();
                    let item_value = json_to_value(
                        &ctx,
                        &serde_json::json!({
                            "value": item.value,
                            "label": item.label,
                            "description": item.description,
                        }),
                    )
                    .ok()?;
                    let result: Value = call_method(
                        &ctx,
                        object,
                        "applyCompletion",
                        &[
                            JsArg::Json(serde_json::json!(lines)),
                            JsArg::num(cursor_line as f64),
                            JsArg::num(cursor_col as f64),
                            JsArg::Json(serde_json::json!({
                                "value": item.value,
                                "label": item.label,
                                "description": item.description,
                            })),
                            JsArg::str(prefix),
                        ],
                    )
                    .ok()??;
                    let _ = (lines_value, item_value);
                    let json = value_to_json(&ctx, result).ok()?;
                    let lines = json
                        .get("lines")?
                        .as_array()?
                        .iter()
                        .filter_map(|line| line.as_str().map(str::to_owned))
                        .collect::<Vec<_>>();
                    Some(kiana_tui::autocomplete::ApplyCompletionResult {
                        lines,
                        cursor_line: json.get("cursorLine")?.as_u64()? as usize,
                        cursor_col: json.get("cursorCol")?.as_u64()? as usize,
                    })
                },
            ) {
                return result;
            }
        }
        let fallback = self.fallback.try_lock();
        match fallback {
            Ok(fallback) => fallback.apply_completion(lines, cursor_line, cursor_col, item, prefix),
            Err(_) => kiana_tui::autocomplete::ApplyCompletionResult {
                lines: lines.to_vec(),
                cursor_line,
                cursor_col,
            },
        }
    }

    fn should_trigger_file_completion(
        &self,
        lines: &[String],
        cursor_line: usize,
        cursor_col: usize,
    ) -> bool {
        let Some(engine) = JsEngineSlot::current() else {
            return true;
        };
        let reference = self.reference;
        with_engine_js(&engine, |ctx| -> Option<bool> {
            let value = load_ref(&ctx, reference).ok()?;
            let object = value.as_object()?;
            call_method(
                &ctx,
                object,
                "shouldTriggerFileCompletion",
                &[
                    JsArg::Json(serde_json::json!(lines)),
                    JsArg::num(cursor_line as f64),
                    JsArg::num(cursor_col as f64),
                ],
            )
            .ok()
            .flatten()
        })
        .unwrap_or(true)
    }
}

/// `addAutocompleteProvider(factory)` 的工厂桥。
///
/// 工厂收到一个指向宿主 provider 的原生句柄，返回值被包成 `JsAutocompleteProviderWrapper`
/// （JS 方法优先，`fallback` 指向原 provider）。引擎不可用或工厂调用失败时直接返回
/// `FallbackProvider`，行为退化为宿主 provider 本身。
pub(super) fn autocomplete_factory_from_ref(reference: u64) -> AutocompleteProviderFactory {
    Arc::new(
        move |current: Box<dyn AutocompleteProvider>| -> Box<dyn AutocompleteProvider> {
            let current = Arc::new(tokio::sync::Mutex::new(current));
            let Some(engine) = JsEngineSlot::current() else {
                return Box::new(FallbackProvider(current));
            };
            let outcome = with_engine_js(&engine, |ctx| -> Option<Box<dyn AutocompleteProvider>> {
                let handle = PROVIDER_SEQ.with(|seq| {
                    let handle = seq.get().wrapping_add(1).max(1);
                    seq.set(handle);
                    handle
                });
                PROVIDER_HANDLES.with(|handles| {
                    handles.borrow_mut().insert(handle, Arc::clone(&current));
                });
                let provider_value =
                    Class::instance(ctx.clone(), JsAutocompleteProvider { handle })
                        .ok()?
                        .into_value();
                let result =
                    adapter::call_ref_with_values(&ctx, reference, None, vec![provider_value])
                        .ok()?;
                let object = result.as_object()?;
                let provider_reference = store_ref(&ctx, object.clone().into_value()).ok()?;
                Some(Box::new(JsAutocompleteProviderWrapper {
                    reference: provider_reference,
                    fallback: Arc::clone(&current),
                }) as Box<dyn AutocompleteProvider>)
            });
            outcome.unwrap_or_else(|| Box::new(FallbackProvider(current)))
        },
    )
}

/// JS provider 的兜底：没有宿主 provider 时返回“无建议”。
pub(super) struct NullAutocompleteProvider;

impl AutocompleteProvider for NullAutocompleteProvider {
    fn get_suggestions<'a>(
        &'a mut self,
        _lines: &'a [String],
        _cursor_line: usize,
        _cursor_col: usize,
        _options: &'a kiana_tui::autocomplete::GetSuggestionsOptions,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Option<kiana_tui::autocomplete::AutocompleteSuggestions>,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async { None })
    }

    fn apply_completion(
        &self,
        lines: &[String],
        cursor_line: usize,
        cursor_col: usize,
        _item: &AutocompleteItem,
        _prefix: &str,
    ) -> kiana_tui::autocomplete::ApplyCompletionResult {
        kiana_tui::autocomplete::ApplyCompletionResult {
            lines: lines.to_vec(),
            cursor_line,
            cursor_col,
        }
    }
}

/// 引擎不可用时的 provider 兜底（代理到原 provider）。
pub(super) struct FallbackProvider(
    pub(super) Arc<tokio::sync::Mutex<Box<dyn AutocompleteProvider>>>,
);

impl AutocompleteProvider for FallbackProvider {
    fn trigger_characters(&self) -> Option<Vec<char>> {
        self.0
            .try_lock()
            .ok()
            .and_then(|provider| provider.trigger_characters())
    }

    fn get_suggestions<'a>(
        &'a mut self,
        lines: &'a [String],
        cursor_line: usize,
        cursor_col: usize,
        options: &'a kiana_tui::autocomplete::GetSuggestionsOptions,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Option<kiana_tui::autocomplete::AutocompleteSuggestions>,
                > + Send
                + 'a,
        >,
    > {
        let lines = lines.to_vec();
        let options = options.clone();
        let provider = Arc::clone(&self.0);
        Box::pin(async move {
            let mut provider = provider.lock().await;
            provider
                .get_suggestions(&lines, cursor_line, cursor_col, &options)
                .await
        })
    }

    fn apply_completion(
        &self,
        lines: &[String],
        cursor_line: usize,
        cursor_col: usize,
        item: &AutocompleteItem,
        prefix: &str,
    ) -> kiana_tui::autocomplete::ApplyCompletionResult {
        match self.0.try_lock() {
            Ok(provider) => provider.apply_completion(lines, cursor_line, cursor_col, item, prefix),
            Err(_) => kiana_tui::autocomplete::ApplyCompletionResult {
                lines: lines.to_vec(),
                cursor_line,
                cursor_col,
            },
        }
    }
}
