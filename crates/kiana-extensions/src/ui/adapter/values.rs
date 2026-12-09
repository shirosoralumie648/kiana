use rquickjs::function::Args;
use rquickjs::{Array, Ctx, Exception, Function, Object, Value};

use super::load_ref;

// ===========================================================================
// 调用辅助
// ===========================================================================

/// 一个 JS 调用参数。
#[derive(Clone, Debug)]
pub enum JsArg {
    /// `undefined`
    Undefined,
    /// `null`
    Null,
    /// 布尔
    Bool(bool),
    /// 数字（JS 的 Number）
    Number(f64),
    /// 字符串
    String(String),
    /// JSON 值（对象按键序物化）
    Json(serde_json::Value),
    /// 已保存的 JS 引用
    Ref(u64),
}

impl JsArg {
    pub(super) fn into_js<'js>(self, ctx: &Ctx<'js>) -> rquickjs::Result<Value<'js>> {
        match self {
            JsArg::Undefined => Ok(Value::new_undefined(ctx.clone())),
            JsArg::Null => Ok(Value::new_null(ctx.clone())),
            JsArg::Bool(value) => Ok(Value::new_bool(ctx.clone(), value)),
            JsArg::Number(value) => Ok(Value::new_number(ctx.clone(), value)),
            JsArg::String(value) => {
                Ok(rquickjs::String::from_str(ctx.clone(), &value)?.into_value())
            }
            JsArg::Json(value) => json_to_value(ctx, &value),
            JsArg::Ref(id) => load_ref(ctx, id),
        }
    }

    /// 便捷构造：`&str`。
    pub fn str(value: impl Into<String>) -> JsArg {
        JsArg::String(value.into())
    }

    /// 便捷构造：f64。
    pub fn num(value: impl Into<f64>) -> JsArg {
        JsArg::Number(value.into())
    }
}

/// `serde_json::Value` → JS 值（对象键序保留；依赖 `serde_json` 的 `preserve_order`，
/// 工作区已在 `Cargo.toml` 打开该特性）。
///
/// 数字统一物化成 JS Number（`serde_json::Number::as_f64`）；数组按下标 `set`，对象按
/// 迭代顺序逐键 `set`。
pub fn json_to_value<'js>(
    ctx: &Ctx<'js>,
    value: &serde_json::Value,
) -> rquickjs::Result<Value<'js>> {
    match value {
        serde_json::Value::Null => Ok(Value::new_null(ctx.clone())),
        serde_json::Value::Bool(value) => Ok(Value::new_bool(ctx.clone(), *value)),
        serde_json::Value::Number(number) => Ok(Value::new_number(
            ctx.clone(),
            number.as_f64().unwrap_or(f64::NAN),
        )),
        serde_json::Value::String(text) => {
            Ok(rquickjs::String::from_str(ctx.clone(), text)?.into_value())
        }
        serde_json::Value::Array(items) => {
            let array = Array::new(ctx.clone())?;
            for (index, item) in items.iter().enumerate() {
                array.set(index, json_to_value(ctx, item)?)?;
            }
            Ok(array.into_value())
        }
        serde_json::Value::Object(object) => {
            let result = Object::new(ctx.clone())?;
            for (key, item) in object {
                result.set(key.as_str(), json_to_value(ctx, item)?)?;
            }
            Ok(result.into_value())
        }
    }
}

/// JS 值 → `serde_json::Value`（`undefined` → `null`）。
///
/// 语义就是 `JSON.stringify`：顶层 `undefined`/函数/Symbol 得到 `None`（→ `null`）；
/// 循环引用等让 `JSON.stringify` 抛错的情况以 `Err` 返回；字符串化成功但反序列化失败时
/// 回退 `Null`（`unwrap_or`）。
pub fn value_to_json<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
) -> rquickjs::Result<serde_json::Value> {
    match ctx.json_stringify(value)? {
        Some(text) => {
            let text = text.to_string()?;
            Ok(kiana_json::parse_native(&text).unwrap_or(serde_json::Value::Null))
        }
        None => Ok(serde_json::Value::Null),
    }
}

/// 读取 JS 数组为 `Vec<String>`（非字符串元素按 JS `String()` 语义转换）。
///
/// 下限是 0、上限在进入循环时取一次 `Array::len`。数组空洞读出来是 `undefined`，
/// 按 `String(undefined)` 变成字符串 `"undefined"`。
pub fn strings_from_array<'js>(array: &Array<'js>) -> rquickjs::Result<Vec<String>> {
    let mut result = Vec::with_capacity(array.len());
    for index in 0..array.len() {
        let value: Value<'js> = array.get(index)?;
        result.push(js_string(&value)?);
    }
    Ok(result)
}

/// `String(value)`。
///
/// 每次调用都从 `globalThis` 重新取 `String` 函数，因此扩展若覆盖了全局 `String`，
/// 这里的转换结果也随之改变；对象值走 JS 自己的 `toString`/`valueOf`。
pub fn js_string<'js>(value: &Value<'js>) -> rquickjs::Result<String> {
    let ctx = value.ctx();
    let string: rquickjs::String<'js> = ctx
        .globals()
        .get::<_, Function<'js>>("String")?
        .call((value.clone(),))?;
    string.to_string()
}

/// 以 `this = receiver` 调用一个函数值。
///
/// `receiver = None` 时以 `this = undefined` 调用（`Args::new` 的初始值）；参数按传入顺序
/// 入栈。`this` 或参数的 `IntoJs` 出错时提前返回 `Err`，函数不会被调用。
pub fn call_with_this<'js, R>(
    ctx: &Ctx<'js>,
    function: &Function<'js>,
    receiver: Option<Value<'js>>,
    args: Vec<Value<'js>>,
) -> rquickjs::Result<R>
where
    R: rquickjs::FromJs<'js>,
{
    let mut call_args = Args::new(ctx.clone(), args.len());
    if let Some(receiver) = receiver {
        call_args.this(receiver)?;
    }
    for arg in args {
        call_args.push_arg(arg)?;
    }
    call_args.apply(function)
}

/// 调用引用 `id` 指向的函数；`this` 由 `receiver` 指定。
///
/// 引用不存在（含已释放）或指向的不是函数时抛 JS 异常（消息 `value is not a function`），
/// 以 `Err` 返回，不区分这两种情况；需要区分时先自行 [`load_ref`] 检查。
pub fn call_ref<'js, R>(
    ctx: &Ctx<'js>,
    id: u64,
    receiver: Option<Value<'js>>,
    args: &[JsArg],
) -> rquickjs::Result<R>
where
    R: rquickjs::FromJs<'js>,
{
    let value = load_ref(ctx, id)?;
    let Some(function) = value.as_function() else {
        return Err(Exception::throw_message(ctx, "value is not a function"));
    };
    let mut js_args = Vec::with_capacity(args.len());
    for arg in args {
        js_args.push(arg.clone().into_js(ctx)?);
    }
    call_with_this(ctx, function, receiver, js_args)
}

/// 调用引用 `id` 指向的函数，参数是现成的 JS 值（用于把新构造的代理对象传给 JS 工厂）。
pub fn call_ref_with_values<'js>(
    ctx: &Ctx<'js>,
    id: u64,
    receiver: Option<Value<'js>>,
    args: Vec<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
    let value = load_ref(ctx, id)?;
    let Some(function) = value.as_function() else {
        return Err(Exception::throw_message(ctx, "value is not a function"));
    };
    call_with_this(ctx, function, receiver, args)
}

/// 通过 `this` 对象调用 `name` 方法；方法缺失时返回 `Ok(None)`。
///
/// “缺失”包括属性不存在与属性存在但不是函数，两者都返回 `Ok(None)`（TS 的可选方法
/// `obj.name?.(...)` 语义）。`Ok(Some(_))` 中的返回值经 `R::from_js` 转换，转换失败则
/// 返回 `Err`。
pub fn call_method<'js, R>(
    ctx: &Ctx<'js>,
    receiver: &Object<'js>,
    name: &str,
    args: &[JsArg],
) -> rquickjs::Result<Option<R>>
where
    R: rquickjs::FromJs<'js>,
{
    let member: Value<'js> = receiver.get(name)?;
    let Some(function) = member.as_function() else {
        return Ok(None);
    };
    let mut js_args = Vec::with_capacity(args.len());
    for arg in args {
        js_args.push(arg.clone().into_js(ctx)?);
    }
    let value =
        call_with_this::<Value<'js>>(ctx, function, Some(receiver.clone().into_value()), js_args)?;
    Ok(Some(R::from_js(ctx, value)?))
}

/// 读取 JS 对象上的可选字段（缺失与 `undefined` 都返回 `None`）。
///
/// `null` 也折叠为 `None`；其它类型按 JS `String()` 转换（对象走 `toString`）。
pub fn opt_string<'js>(object: &Object<'js>, key: &str) -> rquickjs::Result<Option<String>> {
    let value: Value<'js> = object.get(key)?;
    if value.is_undefined() || value.is_null() {
        return Ok(None);
    }
    Ok(Some(js_string(&value)?))
}

/// 读取 JS 对象上的数字字段（按 JS `Number()` 语义）。
///
/// 缺失、`undefined` 与 `null` 都返回 `None`——注意 `null` **不会**像 JS `Number(null)`
/// 那样变成 0，而是与“未提供”等价。
pub fn opt_number<'js>(object: &Object<'js>, key: &str) -> rquickjs::Result<Option<f64>> {
    let value: Value<'js> = object.get(key)?;
    if value.is_undefined() || value.is_null() {
        return Ok(None);
    }
    let ctx = object.ctx();
    let number: f64 = ctx
        .globals()
        .get::<_, Function<'js>>("Number")?
        .call((value,))?;
    Ok(Some(number))
}

/// 读取 JS 对象上的布尔字段（按 JS truthiness）。
///
/// 缺失、`undefined` 与 `null` 都返回 `None`；其余值经 [`js_truthy`] 转成布尔
/// （`0`、空串为假，对象/函数为真）。
pub fn opt_bool<'js>(object: &Object<'js>, key: &str) -> rquickjs::Result<Option<bool>> {
    let value: Value<'js> = object.get(key)?;
    if value.is_undefined() || value.is_null() {
        return Ok(None);
    }
    Ok(Some(js_truthy(&value)))
}

/// JS `Boolean(value)`（TO-BOOL 抽象操作）。
///
/// `undefined`/`null` 为假（调用方通常已折叠成 `None`）；`0`、`-0`、`NaN`、空串为假；
/// 其余数字/字符串以及对象、函数、Symbol、BigInt 为真。
///
/// 实现只检查布尔、数字、字符串三种原生类型，其余一律落到最后的 `true`。因此 BigInt
/// `0n` 在这里为真，而 ECMAScript 的 TO-BOOL 规定它为假；其余调用点读取的都是 TS 里
/// 声明为布尔/数字的字段（或如 `TuiProxy::unfocus` 用它判定整个 `options` 对象的真值），
/// 只有扩展传入异常类型时才会碰到这个差异。
pub fn js_truthy(value: &Value<'_>) -> bool {
    if let Some(flag) = value.as_bool() {
        return flag;
    }
    if let Some(number) = value.as_number() {
        return number != 0.0 && !number.is_nan();
    }
    if let Some(text) = value.as_string() {
        return text
            .to_string()
            .map(|text| !text.is_empty())
            .unwrap_or(true);
    }
    true
}
