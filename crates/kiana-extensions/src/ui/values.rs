#[cfg(feature = "tui")]
use std::cell::RefCell;

use rquickjs::function::Opt;
#[cfg(feature = "tui")]
use rquickjs::{Array, Function, Object};
use rquickjs::{Ctx, Exception, Value};

use crate::engine::EngineResult;

#[cfg(feature = "tui")]
use super::adapter::{self, JsArg, call_method, js_string, value_to_json};
use super::adapter::{store_ref, strings_from_array};

// ===========================================================================
// JS 值 → Rust 的小工具
// ===========================================================================

/// 读取 optional 参数为 `Option<Value>`（缺失 / `undefined` / `null` 都是 `None`）。
pub(super) fn opt_value<'js>(value: &Opt<Value<'js>>) -> Option<Value<'js>> {
    match value {
        Opt(Some(value)) if !value.is_undefined() && !value.is_null() => Some(value.clone()),
        _ => None,
    }
}

/// optional 字符串参数。
#[cfg(feature = "tui")]
pub(super) fn opt_arg_string<'js>(value: &Opt<Value<'js>>) -> Option<String> {
    opt_value(value).and_then(|value| js_string(&value).ok())
}

/// optional 数字参数（JS `Number()` 语义；缺失/`null`/转换抛错都得到 `None`）。
#[cfg(feature = "tui")]
pub(super) fn opt_arg_number<'js>(ctx: &Ctx<'js>, value: &Opt<Value<'js>>) -> Option<f64> {
    let value = opt_value(value)?;
    let number: f64 = ctx
        .globals()
        .get::<_, Function<'js>>("Number")
        .ok()?
        .call((value,))
        .ok()?;
    Some(number)
}

/// `Math.max(0, Math.floor(v))`（TS 组件的 padding 归一）；非有限值（NaN/±∞）按 0 处理，
/// 这是 JS 版本没有的分支（JS 会让 NaN 继续传播）。
#[cfg(feature = "tui")]
pub(super) fn non_negative_floor(value: f64) -> usize {
    if !value.is_finite() {
        return 0;
    }
    value.max(0.0).floor() as usize
}

/// `Math.max(0, Math.floor(v))`，非有限值回退 `fallback`。负数同样钳到 0。
#[cfg(feature = "tui")]
pub(super) fn floor_or(value: f64, fallback: usize) -> usize {
    if value.is_finite() {
        value.max(0.0).floor() as usize
    } else {
        fallback
    }
}

/// 把行数组转换成 JS 数组。
#[cfg(feature = "tui")]
pub(super) fn lines_to_js<'js>(ctx: &Ctx<'js>, lines: Vec<String>) -> EngineResult<Array<'js>> {
    let array = Array::new(ctx.clone())?;
    for (index, line) in lines.into_iter().enumerate() {
        array.set(index, rquickjs::String::from_str(ctx.clone(), &line)?)?;
    }
    Ok(array)
}

/// 把字符串数组转换成 JS 数组。
#[cfg(feature = "tui")]
pub(super) fn strings_to_js<'js>(ctx: &Ctx<'js>, lines: &[String]) -> EngineResult<Array<'js>> {
    let array = Array::new(ctx.clone())?;
    for (index, line) in lines.iter().enumerate() {
        array.set(index, rquickjs::String::from_str(ctx.clone(), line)?)?;
    }
    Ok(array)
}

/// 读取 JS 数组为字符串列表（每一项按 `String()` 转换）。
pub(super) fn array_strings<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> EngineResult<Vec<String>> {
    match value.as_array() {
        Some(array) => strings_from_array(array),
        None => Err(Exception::throw_message(ctx, "expected an array")),
    }
}

/// 从 JS 值中取一个函数并保存为引用。
pub(super) fn store_function_ref<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
) -> EngineResult<Option<u64>> {
    if value.as_function().is_none() {
        return Ok(None);
    }
    Ok(Some(store_ref(ctx, value)?))
}

/// 从对象属性取函数引用（属性缺失/非函数 → `None`）。
#[cfg(feature = "tui")]
pub(super) fn object_fn_ref<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    key: &str,
) -> EngineResult<Option<u64>> {
    let value: Value = object.get(key)?;
    store_function_ref(ctx, value)
}

/// 替换回调槽：写入新引用后释放旧引用（TS 依赖 GC 回收旧闭包）。
#[cfg(feature = "tui")]
pub(super) fn replace_callback_ref<'js>(
    ctx: &Ctx<'js>,
    slot: &RefCell<Option<u64>>,
    value: Opt<Value<'js>>,
) -> EngineResult<()> {
    let reference = match opt_value(&value) {
        Some(value) => store_function_ref(ctx, value)?,
        None => None,
    };
    let previous = slot.replace(reference);
    if let Some(previous) = previous
        && Some(previous) != reference
    {
        adapter::release_ref(previous);
    }
    Ok(())
}

// ===========================================================================
// 鼠标事件桥
// ===========================================================================

/// JS 事件对象 → [`kiana_tui::tui::TuiMouseEvent`]。
#[cfg(feature = "tui")]
pub(super) fn mouse_event_from_js<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
) -> EngineResult<kiana_tui::tui::TuiMouseEvent> {
    let json = value_to_json(ctx, value)?;
    serde_json::from_value(json)
        .map_err(|error| Exception::throw_message(ctx, &format!("invalid mouse event: {error}")))
}

/// [`kiana_tui::tui::TuiMouseEventResult`] → JS 对象（`undefined` 原样返回）。
///
/// TS 的组件结果只有 `handled`/`capture`/`focus`/`render` 四个布尔成员；`focusTarget`
/// 是组件引用，由 `Container.handleMouse`/`dispatchMouseEvent` 在 JS 侧补上
/// （`tui.ts:81-104、383-400`）。Rust 的 [`kiana_tui::tui::MouseFocusTarget`] 是下标/地址，
/// 不能转成组件对象，因此这里省略该字段（JS 容器会按命中的子组件重新写入）。
#[cfg(feature = "tui")]
pub(super) fn mouse_result_to_js<'js>(
    ctx: &Ctx<'js>,
    result: Option<kiana_tui::tui::TuiMouseEventResult>,
) -> EngineResult<Value<'js>> {
    let Some(result) = result else {
        return Ok(Value::new_undefined(ctx.clone()));
    };
    let object = Object::new(ctx.clone())?;
    if let Some(handled) = result.handled {
        object.set("handled", handled)?;
    }
    if let Some(capture) = result.capture {
        object.set("capture", capture)?;
    }
    if let Some(focus) = result.focus {
        object.set("focus", focus)?;
    }
    if let Some(render) = result.render {
        object.set("render", render)?;
    }
    Ok(object.into_value())
}

/// 读取 JS 对象上的函数并调用，返回值丢弃；属性缺失时静默跳过。
#[cfg(feature = "tui")]
pub(super) fn call_object_method<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    name: &str,
    args: &[JsArg],
) -> EngineResult<()> {
    call_method::<Value>(ctx, object, name, args).map(|_| ())
}
