use std::rc::Rc;
use std::sync::Arc;

use kiana_ai::types::JsonValue;
#[cfg(feature = "tui")]
use kiana_ext_api::LocalBoxFuture;
#[cfg(feature = "tui")]
use kiana_ext_api::tool_types::ToolRendererResolver;
#[cfg(feature = "tui")]
use kiana_ext_api::types::{EntryRenderer, MessageRenderer};
use kiana_ext_api::types::{FlagType, FlagValue, MarkdownTransformer, ShortcutHandler};
use rquickjs::{Ctx, Function, Object, Value};

use crate::engine::EngineResult;

use super::api_entry::ApiEntry;
use super::command_handlers::{JsCommandHandler, JsShortcutHandler, command_receiver};
use super::host_object::throw_message;
use super::js_callbacks::{JsArg, JsCallResult, JsCallback};
#[cfg(feature = "tui")]
use super::js_renderers::{js_entry_renderer, js_message_renderer, js_tool_renderer_resolver};
use super::js_tools::tool_definition_from_js;
use super::js_values::{
    get_function, get_string, js_map_key, js_string_coerce, js_template_value, js_typeof,
    legacy_property_read_error,
};

pub(super) fn install_tool_registration<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
    entry: &Rc<ApiEntry>,
) -> EngineResult<()> {
    {
        let entry = Rc::clone(entry);
        host.set(
            "registerTool",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, tool: Value<'js>| -> EngineResult<()> {
                    // TS: `typeof tool.parameters !== "object" ...`。`tool` 为 undefined/null 时
                    // 读取 `.parameters` 本身就是 TypeError（文案带具体值）。
                    if tool.is_undefined() || tool.is_null() {
                        let what = if tool.is_null() { "null" } else { "undefined" };
                        return throw_message(
                            &ctx,
                            legacy_property_read_error(what, "parameters"),
                        );
                    }
                    let object = tool.as_object();
                    // `typeof 5..parameters` 是 `"undefined"`（不抛错），所以非对象值走
                    // “must define an object parameter schema”分支；名字按 TS 模板字符串插值
                    // （缺失 → `"undefined"`）。
                    let name_value = match &object {
                        Some(object) => object.get::<_, Value<'js>>("name")?,
                        None => Value::new_undefined(ctx.clone()),
                    };
                    let name = js_template_value(&name_value);
                    let invalid = match &object {
                        Some(object) => {
                            let parameters = object.get::<_, Value<'js>>("parameters")?;
                            // TS：`typeof p !== "object" || p === null || Array.isArray(p)`。
                            // QuickJS 的 `is_object()` 对函数也为 true，因此函数必须单独排除
                            // （`typeof fn === "function"`）。
                            !parameters.is_object()
                                || parameters.is_function()
                                || parameters.is_null()
                                || parameters.is_array()
                        }
                        None => true,
                    };
                    if invalid {
                        return throw_message(
                            &ctx,
                            format!(
                                "Tool \"{name}\" registered by extension \"{}\" must define an object parameter schema.",
                                entry.path()
                            ),
                        );
                    }
                    let object = object.expect("valid parameters implies an object tool");
                    let mut definition = tool_definition_from_js(&ctx, object)?;
                    // TS 以 `tool.name` 的原始值作为 Map 键（缺失即 `undefined`）；Rust 的键是
                    // 字符串，采用模板字符串的字符串化结果。
                    definition.name = name;
                    if let Err(message) = entry.register_tool_checked(definition) {
                        return throw_message(&ctx, message);
                    }
                    Ok(())
                },
            )?,
        )?;
    }
    Ok(())
}

pub(super) fn install_command_registration<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
    entry: &Rc<ApiEntry>,
) -> EngineResult<()> {
    {
        let entry = Rc::clone(entry);
        host.set(
            "registerCommand",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, name: Value<'js>, options: Value<'js>| -> EngineResult<()> {
                    let name = name.as_string().map(|text| text.to_string().unwrap_or_default());
                    if name.as_deref().unwrap_or("").is_empty() {
                        return throw_message(
                            &ctx,
                            format!(
                                "Command registered by extension \"{}\" must have a non-empty string name. Use kiana.registerCommand(\"name\", {{ description, handler }}).",
                                entry.path()
                            ),
                        );
                    }
                    let name = name.unwrap_or_default();
                    let options = options.as_object();
                    let handler = options
                        .and_then(|options| get_function(options, "handler").ok().flatten());
                    let Some(handler) = handler else {
                        return throw_message(
                            &ctx,
                            format!(
                                "Command \"/{name}\" registered by extension \"{}\" must define handler().",
                                entry.path()
                            ),
                        );
                    };
                    let description = options
                        .and_then(|options| get_string(options, "description").ok().flatten());
                    #[cfg(feature = "tui")]
                    let get_argument_completions = options
                        .and_then(|options| get_function(options, "getArgumentCompletions").ok().flatten())
                        .map(|function| {
                            let callback = JsCallback::new(&ctx, function);
                            Arc::new(move |prefix: String| {
                                let callback = callback;
                                Box::pin(async move {
                                    let value = callback
                                        .call_async(vec![JsArg::Json(JsonValue::String(prefix))])
                                        .await
                                        .ok()?;
                                    if value.is_null() {
                                        return None;
                                    }
                                    let values = value.as_array()?;
                                    Some(
                                        values
                                            .iter()
                                            .map(|item| kiana_tui::autocomplete::AutocompleteItem {
                                                value: item
                                                    .get("value")
                                                    .and_then(|value| value.as_str())
                                                    .unwrap_or_default()
                                                    .to_string(),
                                                label: item
                                                    .get("label")
                                                    .and_then(|value| value.as_str())
                                                    .unwrap_or_default()
                                                    .to_string(),
                                                description: item
                                                    .get("description")
                                                    .and_then(|value| value.as_str())
                                                    .map(str::to_string),
                                            })
                                            .collect(),
                                    )
                                }) as LocalBoxFuture<'static, Option<Vec<kiana_tui::autocomplete::AutocompleteItem>>>
                            }) as kiana_ext_api::types::ArgumentCompletionsFn
                        });
                    let receiver = match options {
                        Some(options) => Some(command_receiver(&ctx, &name, options)?),
                        None => None,
                    };
                    let callback = match receiver {
                        Some(receiver) => JsCallback::new_with_this(&ctx, handler, receiver.into_value()),
                        None => JsCallback::new(&ctx, handler),
                    };
                    let handler = JsCommandHandler {
                        callback,
                        // TS `_tryExecuteExtensionCommand` 的 `emitError` 用
                        // `extensionPath: "command:" + commandName`（agent-session.ts:2197），
                        // 不是扩展文件路径。
                        extension_path: format!("command:{name}"),
                    };
                    if let Err(message) = entry.register_command_checked(
                        &name,
                        description,
                        #[cfg(feature = "tui")]
                        get_argument_completions,
                        handler.into_handler(),
                    ) {
                        return throw_message(&ctx, message);
                    }
                    Ok(())
                },
            )?,
        )?;
    }
    Ok(())
}

pub(super) fn install_shortcut_registration<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
    entry: &Rc<ApiEntry>,
) -> EngineResult<()> {
    {
        let entry = Rc::clone(entry);
        host.set(
            "registerShortcut",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, shortcut: String, options: Value<'js>| -> EngineResult<()> {
                    let options_object = options.as_object();
                    let handler = options_object
                        .and_then(|options| get_function(options, "handler").ok().flatten());
                    let description = options_object
                        .and_then(|options| get_string(options, "description").ok().flatten());
                    let handler: ShortcutHandler = match handler {
                        Some(function) => JsShortcutHandler {
                            callback: JsCallback::new(&ctx, function),
                            extension_path: entry.path(),
                        }
                        .into_handler(),
                        // TS 原样保存 `options.handler`（缺失/非函数也保存）；调用时才抛
                        // `TypeError: handler is not a function`。
                        None => {
                            Arc::new(|_| Box::pin(async { panic!("handler is not a function") }))
                        }
                    };
                    if let Err(message) =
                        entry.register_shortcut_checked(&shortcut, description, handler)
                    {
                        return throw_message(&ctx, message);
                    }
                    Ok(())
                },
            )?,
        )?;
    }
    Ok(())
}

pub(super) fn install_flags<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
    entry: &Rc<ApiEntry>,
) -> EngineResult<()> {
    {
        let entry = Rc::clone(entry);
        host.set(
            "registerFlag",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, name: Value<'js>, options: Value<'js>| -> EngineResult<()> {
                    // TS 的第一行是 `options.default`（`options` 为 undefined/null 时是
                    // TypeError，文案带具体的 `undefined` / `null`）。
                    if options.is_undefined() || options.is_null() {
                        let what = if options.is_null() { "null" } else { "undefined" };
                        return throw_message(
                            &ctx,
                            legacy_property_read_error(what, "default"),
                        );
                    }
                    // 其它原始值（数字/字符串/布尔）没有 `default`/`type` 属性，TS 照常注册。
                    let object = options.as_object();
                    let display_name = js_string_coerce(&name).unwrap_or_default();
                    let js_key = js_map_key(&name);
                    let description = match &object {
                        Some(object) => get_string(object, "description")?,
                        None => None,
                    };
                    // TS 的类型是 `"boolean" | "string"`，但运行期不校验：缺省/未知类型原样存进
                    // `extension.flags`（Rust 的 `FlagType` 无法表达 undefined/null，按 boolean 存）。
                    // 错误文案里的 `expected ${options.type}` 用 JS 的 `String()` 语义
                    // （`null` → `"null"`，缺省 → `"undefined"`）。
                    let type_value = match &object {
                        Some(object) => object.get::<_, Value<'js>>("type")?,
                        None => Value::new_undefined(ctx.clone()),
                    };
                    let flag_type_name = if type_value.is_undefined() {
                        "undefined".to_string()
                    } else {
                        js_string_coerce(&type_value).unwrap_or_else(|| "undefined".to_string())
                    };
                    let flag_type = match flag_type_name.as_str() {
                        "string" => FlagType::String,
                        _ => FlagType::Boolean,
                    };
                    // TS 用 `options.default !== undefined` 判断是否提供了默认值：
                    // `null` 也是“提供了”（typeof null === "object"），必须参与校验。
                    let default_value = match &object {
                        Some(object) => object.get::<_, Value<'js>>("default")?,
                        None => Value::new_undefined(ctx.clone()),
                    };
                    let default = if default_value.is_undefined() {
                        None
                    } else {
                        let actual = js_typeof(&default_value);
                        if actual != flag_type_name {
                            return throw_message(
                                &ctx,
                                format!(
                                    "Invalid default for flag \"{display_name}\": expected {flag_type_name}, got {actual}"
                                ),
                            );
                        }
                        match flag_type {
                            FlagType::Boolean => Some(FlagValue::Bool(
                                default_value.as_bool().unwrap_or(false),
                            )),
                            FlagType::String => Some(FlagValue::Str(
                                default_value
                                    .as_string()
                                    .map(|text| text.to_string().unwrap_or_default())
                                    .unwrap_or_default(),
                            )),
                        }
                    };
                    if let Err(message) = entry.register_flag_keyed(
                        &display_name,
                        &js_key,
                        description,
                        flag_type,
                        default,
                    ) {
                        return throw_message(&ctx, message);
                    }
                    Ok(())
                },
            )?,
        )?;
    }

    {
        let entry = Rc::clone(entry);
        host.set(
            "getFlag",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, name: Value<'js>| -> EngineResult<Value<'js>> {
                    let js_key = js_map_key(&name);
                    match entry.get_flag_keyed(&js_key) {
                        Ok(value) => flags_value_to_js(&ctx, value),
                        Err(message) => throw_message(&ctx, message),
                    }
                },
            )?,
        )?;
    }
    Ok(())
}

fn flags_value_to_js<'js>(ctx: &Ctx<'js>, value: Option<FlagValue>) -> EngineResult<Value<'js>> {
    match value {
        Some(FlagValue::Bool(value)) => Ok(Value::new_bool(ctx.clone(), value)),
        Some(FlagValue::Str(value)) => {
            rquickjs::String::from_str(ctx.clone(), &value).map(|s| s.into_value())
        }
        None => Ok(Value::new_undefined(ctx.clone())),
    }
}

/// JS markdown 变换器适配器。
fn js_markdown_transformer<'js>(ctx: &Ctx<'js>, function: Function<'js>) -> MarkdownTransformer {
    let callback = JsCallback::new(ctx, function);
    Arc::new(
        move |markdown: &str, context: &kiana_ext_api::types::MarkdownTransformContext| {
            let context_json = serde_json::to_value(context).unwrap_or(JsonValue::Null);
            match callback.call(vec![
                JsArg::Json(JsonValue::String(markdown.to_string())),
                JsArg::Json(context_json),
            ]) {
                Ok(JsCallResult::Value(JsonValue::String(text))) => text,
                _ => markdown.to_string(),
            }
        },
    )
}

pub(super) fn install_renderers<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
    entry: &Rc<ApiEntry>,
) -> EngineResult<()> {
    #[cfg(feature = "tui")]
    {
        let entry = Rc::clone(entry);
        host.set(
            "registerMessageRenderer",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      custom_type: String,
                      renderer: Value<'js>|
                      -> EngineResult<()> {
                    // TS 不校验函数类型：值原样保存，调用时才抛 TypeError。
                    let renderer: MessageRenderer = match renderer.as_function().cloned() {
                        Some(function) => js_message_renderer(&ctx, function),
                        None => Arc::new(|_, _, _| -> Option<Box<dyn kiana_tui::Component>> {
                            panic!("renderer is not a function")
                        }),
                    };
                    if let Err(message) =
                        entry.register_message_renderer_checked(&custom_type, renderer)
                    {
                        return throw_message(&ctx, message);
                    }
                    Ok(())
                },
            )?,
        )?;
    }

    {
        let entry = Rc::clone(entry);
        host.set(
            "registerMarkdownTransformer",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, transformer: Value<'js>| -> EngineResult<()> {
                    let transformer: MarkdownTransformer = match transformer.as_function().cloned()
                    {
                        Some(function) => js_markdown_transformer(&ctx, function),
                        None => {
                            Arc::new(|_, _| -> String { panic!("transformer is not a function") })
                        }
                    };
                    if let Err(message) = entry.register_markdown_transformer_checked(transformer) {
                        return throw_message(&ctx, message);
                    }
                    Ok(())
                },
            )?,
        )?;
    }

    #[cfg(feature = "tui")]
    {
        let entry = Rc::clone(entry);
        host.set(
            "registerEntryRenderer",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      custom_type: String,
                      renderer: Value<'js>|
                      -> EngineResult<()> {
                    let renderer: EntryRenderer = match renderer.as_function().cloned() {
                        Some(function) => js_entry_renderer(&ctx, function),
                        None => Arc::new(|_, _, _| -> Option<Box<dyn kiana_tui::Component>> {
                            panic!("renderer is not a function")
                        }),
                    };
                    if let Err(message) =
                        entry.register_entry_renderer_checked(&custom_type, renderer)
                    {
                        return throw_message(&ctx, message);
                    }
                    Ok(())
                },
            )?,
        )?;
    }

    #[cfg(feature = "tui")]
    {
        let entry = Rc::clone(entry);
        host.set(
            "registerToolRenderer",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, resolver: Value<'js>| -> EngineResult<()> {
                    let resolver: ToolRendererResolver = match resolver.as_function().cloned() {
                        Some(function) => js_tool_renderer_resolver(&ctx, function),
                        None => Arc::new(|_, _| -> Option<kiana_ext_api::ToolRenderers> {
                            panic!("resolver is not a function")
                        }),
                    };
                    if let Err(message) = entry.register_tool_renderer_checked(resolver) {
                        return throw_message(&ctx, message);
                    }
                    Ok(())
                },
            )?,
        )?;
    }
    Ok(())
}
