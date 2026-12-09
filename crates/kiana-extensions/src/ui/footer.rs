use std::sync::Arc;

use rquickjs::class::Trace;
use rquickjs::{Array, Class, Ctx, Function, JsLifetime, Value};

use crate::engine::EngineResult;

use super::adapter::{JsEngineSlot, call_ref, with_active_ctx, with_engine_js};
use super::values::store_function_ref;

// ===========================================================================
// ReadonlyFooterDataProvider
// ===========================================================================

/// 实时的只读状态表（TS `ReadonlyMap<string, string>`，`footer-data-provider.ts:134-137`）。
///
/// 每次成员调用都重新读取 provider 的 `IndexMap`，因此 `setStatus()` 之后同一个对象立即
/// 反映新值；JS 侧由 `__kiana_make_status_map` 补上 `Map` 风格的 `forEach`/`Symbol.iterator`。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "ExtensionStatusMap")]
pub struct JsFooterStatuses {
    #[qjs(skip_trace)]
    provider: Option<Arc<dyn kiana_ext_api::ui::ReadonlyFooterDataProvider>>,
}

impl JsFooterStatuses {
    fn from_provider(provider: Arc<dyn kiana_ext_api::ui::ReadonlyFooterDataProvider>) -> Self {
        JsFooterStatuses {
            provider: Some(provider),
        }
    }

    /// provider 当前的 `(key, value)` 快照：每次成员调用都重新读取，顺序沿用
    /// `get_extension_statuses()` 的迭代顺序；`keys`/`values`/`entries` 都基于它。
    fn snapshot(&self) -> Vec<(String, String)> {
        self.provider
            .as_ref()
            .map(|provider| provider.get_extension_statuses().into_iter().collect())
            .unwrap_or_default()
    }
}

#[rquickjs::methods]
impl JsFooterStatuses {
    /// 原生构造器不对外开放。
    #[qjs(constructor)]
    fn new() -> EngineResult<Self> {
        Ok(JsFooterStatuses { provider: None })
    }

    /// `size`（实时）。
    #[qjs(get, rename = "size")]
    fn size(&self) -> f64 {
        self.snapshot().len() as f64
    }

    /// `get(key)`：缺失返回 `undefined`。
    #[qjs(rename = "get")]
    fn get<'js>(&self, ctx: Ctx<'js>, key: String) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            match self
                .snapshot()
                .into_iter()
                .find(|(candidate, _)| *candidate == key)
            {
                Some((_, value)) => {
                    Ok(rquickjs::String::from_str(ctx.clone(), &value)?.into_value())
                }
                None => Ok(Value::new_undefined(ctx)),
            }
        })
    }

    /// `has(key)`。
    #[qjs(rename = "has")]
    fn has(&self, key: String) -> bool {
        self.snapshot()
            .iter()
            .any(|(candidate, _)| *candidate == key)
    }

    /// `keys()`：按插入序返回键数组（JS 包装层转成迭代器）。
    #[qjs(rename = "keys")]
    fn keys<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Array<'js>> {
        let array = Array::new(ctx.clone())?;
        for (index, (key, _)) in self.snapshot().into_iter().enumerate() {
            array.set(index, rquickjs::String::from_str(ctx.clone(), &key)?)?;
        }
        Ok(array)
    }

    /// `values()`：按插入序返回值数组。
    #[qjs(rename = "values")]
    fn values<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Array<'js>> {
        let array = Array::new(ctx.clone())?;
        for (index, (_, value)) in self.snapshot().into_iter().enumerate() {
            array.set(index, rquickjs::String::from_str(ctx.clone(), &value)?)?;
        }
        Ok(array)
    }

    /// `entries()`：按插入序返回 `[key, value]` 数组的数组。
    #[qjs(rename = "entries")]
    fn entries<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Array<'js>> {
        let array = Array::new(ctx.clone())?;
        for (index, (key, value)) in self.snapshot().into_iter().enumerate() {
            let pair = Array::new(ctx.clone())?;
            pair.set(0, rquickjs::String::from_str(ctx.clone(), &key)?)?;
            pair.set(1, rquickjs::String::from_str(ctx.clone(), &value)?)?;
            array.set(index, pair)?;
        }
        Ok(array)
    }
}

/// 只读 footer 数据（TS `ReadonlyFooterDataProvider`）。
///
/// `getExtensionStatuses()` 每次调用返回新的 JS 包装对象，但底层是 provider 的实时
/// `IndexMap`：`setStatus()` 之后同一个包装对象立刻看到新值（见 [`JsFooterStatuses`]）。
/// `onBranchChange` 返回的函数只解除订阅；回调的引用 id 在订阅期间保留，本文件没有在
/// 退订时释放它的路径。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "FooterDataProvider")]
pub struct JsFooterData {
    #[qjs(skip_trace)]
    inner: Option<Arc<dyn kiana_ext_api::ui::ReadonlyFooterDataProvider>>,
}

impl JsFooterData {
    /// 从 trait 对象构造。
    pub fn from_provider(provider: Arc<dyn kiana_ext_api::ui::ReadonlyFooterDataProvider>) -> Self {
        JsFooterData {
            inner: Some(provider),
        }
    }
}

#[rquickjs::methods]
impl JsFooterData {
    /// 原生构造器不对外开放。
    #[qjs(constructor)]
    fn new() -> EngineResult<Self> {
        Ok(JsFooterData { inner: None })
    }

    /// `getGitBranch()`：不在仓库中时为 `null`（`footer-data-provider.ts:125-131`）。
    #[qjs(rename = "getGitBranch")]
    fn get_git_branch<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            match self
                .inner
                .as_ref()
                .and_then(|provider| provider.get_git_branch())
            {
                Some(branch) => Ok(rquickjs::String::from_str(ctx.clone(), &branch)?.into_value()),
                None => Ok(Value::new_null(ctx.clone())),
            }
        })
    }

    /// `getExtensionStatuses()`：**实时** `ReadonlyMap`（`footer-data-provider.ts:134-137`）。
    #[qjs(rename = "getExtensionStatuses")]
    fn get_extension_statuses<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            let Some(provider) = self.inner.as_ref() else {
                return Ok(Value::new_undefined(ctx.clone()));
            };
            let instance = Class::instance(
                ctx.clone(),
                JsFooterStatuses::from_provider(Arc::clone(provider)),
            )?;
            let value = instance.into_value();
            let helper: Option<Function> = ctx.globals().get("__kiana_make_status_map")?;
            match helper {
                Some(helper) => Ok(helper.call((value,))?),
                None => Ok(value),
            }
        })
    }

    /// `getAvailableProviderCount()`。
    #[qjs(rename = "getAvailableProviderCount")]
    fn get_available_provider_count(&self) -> f64 {
        self.inner
            .as_ref()
            .map(|provider| provider.get_available_provider_count())
            .unwrap_or(0) as f64
    }

    /// `onBranchChange(callback)`：返回退订函数。
    #[qjs(rename = "onBranchChange")]
    fn on_branch_change<'js>(
        &self,
        ctx: Ctx<'js>,
        callback: Value<'js>,
    ) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            let Some(reference) = store_function_ref(&ctx, callback)? else {
                return Ok(Value::new_undefined(ctx.clone()));
            };
            let Some(provider) = self.inner.as_ref() else {
                return Ok(Value::new_undefined(ctx.clone()));
            };
            let unsubscribe = provider.on_branch_change(Arc::new(move || {
                let Some(engine) = JsEngineSlot::current() else {
                    return;
                };
                let _ = with_engine_js(&engine, |ctx| -> EngineResult<()> {
                    let _ = call_ref::<Value>(&ctx, reference, None, &[]);
                    Ok(())
                });
            }));
            let function = Function::new(ctx, move || {
                unsubscribe();
            })?;
            Ok(function.into_value())
        })
    }
}
