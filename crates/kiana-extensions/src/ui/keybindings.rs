use std::sync::Arc;

use kiana_config::keybindings::KeybindingsManager;
use rquickjs::class::Trace;
use rquickjs::{Array, Ctx, JsLifetime, Object, Value};

use crate::engine::EngineResult;

use super::adapter::{json_to_value, with_active_ctx};
use super::values::strings_to_js;

// ===========================================================================
// KeybindingsManager（编辑器工厂收到的 `keybindings` 参数）
// ===========================================================================

/// 应用键位管理器（TS `KeybindingsManager`）。
///
/// 由编辑器工厂的第三个参数提供实例（原生构造器只能造出空壳）。`getUserBindings()` 把每个
/// 绑定的归一化键列表表示成 `string`（恰好一个键）或 `string[]`（多个/空列表），与 TS 的
/// `KeyId | KeyId[]` 形状一致。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "KeybindingsManager")]
pub struct JsKeybindings {
    #[qjs(skip_trace)]
    inner: Option<Arc<KeybindingsManager>>,
}

impl JsKeybindings {
    /// 从 Rust 管理器构造。
    pub fn from_manager(manager: Arc<KeybindingsManager>) -> Self {
        JsKeybindings {
            inner: Some(manager),
        }
    }
}

#[rquickjs::methods]
impl JsKeybindings {
    /// 原生构造器不对外开放；扩展从编辑器工厂的参数拿到实例。
    #[qjs(constructor)]
    fn new() -> EngineResult<Self> {
        Ok(JsKeybindings { inner: None })
    }

    /// `matches(data, keybinding)`。
    #[qjs(rename = "matches")]
    fn matches(&self, data: String, keybinding: String) -> bool {
        self.inner
            .as_ref()
            .map(|manager| manager.matches(&data, &keybinding))
            .unwrap_or(false)
    }

    /// `getKeys(keybinding)`。
    #[qjs(rename = "getKeys")]
    fn get_keys<'js>(&self, ctx: Ctx<'js>, keybinding: String) -> EngineResult<Array<'js>> {
        with_active_ctx(ctx.clone(), || {
            let keys = self
                .inner
                .as_ref()
                .map(|manager| manager.get_keys(&keybinding))
                .unwrap_or_default();
            strings_to_js(&ctx, &keys)
        })
    }

    /// `getDefinition(keybinding)`：原样返回定义条目 `{ defaultKeys, description? }`
    /// （`keybindings.ts:63-66、282-284`；`defaultKeys` 保持 `KeyId | KeyId[]` 的原始形状）。
    #[qjs(rename = "getDefinition")]
    fn get_definition<'js>(&self, ctx: Ctx<'js>, keybinding: String) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            let Some(definition) = self
                .inner
                .as_ref()
                .and_then(|manager| manager.get_definition(&keybinding))
            else {
                return Ok(Value::new_undefined(ctx.clone()));
            };
            let object = Object::new(ctx.clone())?;
            let default_keys = match &definition.default_keys {
                kiana_config::keybindings::KeyIdList::One(key) => {
                    rquickjs::String::from_str(ctx.clone(), key)?.into_value()
                }
                kiana_config::keybindings::KeyIdList::Many(keys) => {
                    strings_to_js(&ctx, keys)?.into_value()
                }
            };
            object.set("defaultKeys", default_keys)?;
            if let Some(description) = definition.description.as_deref() {
                object.set(
                    "description",
                    rquickjs::String::from_str(ctx.clone(), description)?,
                )?;
            }
            Ok(object.into_value())
        })
    }

    /// `getUserBindings()`。
    #[qjs(rename = "getUserBindings")]
    fn get_user_bindings<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            let bindings = self
                .inner
                .as_ref()
                .map(|manager| manager.get_user_bindings())
                .unwrap_or_default();
            let mut json = serde_json::Map::new();
            for (name, keys) in bindings.iter() {
                let keys = keys.normalize();
                let value = if keys.len() == 1 {
                    serde_json::Value::String(keys[0].clone())
                } else {
                    serde_json::Value::Array(
                        keys.into_iter().map(serde_json::Value::String).collect(),
                    )
                };
                json.insert(name.clone(), value);
            }
            json_to_value(&ctx, &serde_json::Value::Object(json))
        })
    }
}
