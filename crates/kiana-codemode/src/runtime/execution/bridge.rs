//! 解码 VM 发给宿主的消息，并分派输出、工具调用和脚本终态。
//! 桥接载荷解码失败和宿主回调失败分别保留各自的错误文本。

use std::sync::Arc;

use serde_json::Value;

use crate::runtime::protocol::{CallTarget, is_worker_to_host_message};
use crate::types::{
    CodemodeDuring, CodemodeError, CodemodeErrorKind, CodemodeOutputItem, CodemodeStoreWrites,
};

use super::{Execution, call_host, panic_message};

/// 桥接载荷无法解码。
///
/// TS: `execution.ts#BridgeError`（脚本可能改写了内建，使 prelude 送出畸形数据）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BridgeError(String);

impl std::fmt::Display for BridgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl BridgeError {
    pub(super) fn new(message: impl Into<String>) -> Self {
        BridgeError(message.into())
    }
}

/// `JSON.parse(json)`，失败 → `BridgeError("<what> is not valid JSON")`。
///
/// TS: `execution.ts#parseBridgeJson`。
fn parse_bridge_json(json: &str, what: &str) -> Result<Value, BridgeError> {
    kiana_json::js_parse::parse(json)
        .map_err(|_| BridgeError::new(format!("{what} is not valid JSON")))
}

/// 消息里的一个字段是「字符串」还是 `undefined`（键缺失）。
///
/// TS 的守卫只校验 `type`；其余字段在解构时被读取，类型错了也不会在这里报错，而是带着
/// 原始值继续（例如 `{"type":"done","ok":true,"value":5}` 的 `value` 是数字 5，
/// `message.value === undefined` 为假 → `parseBridgeJson(5, "return value")` →
/// `JSON.parse(5)` 得到 `5`）。所以这里只在字段是**字符串**时取字符串，其余一律按
/// `undefined` 处理，把「保留原值」的语义交给调用方。
///
/// 返回 `None` 表示 TS 的 `undefined`（键缺失、或值不是字符串——后者在 TS 里会以别的
/// 方式失败，见各调用点）。
fn string_field(object: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    match object.get(key) {
        Some(Value::String(text)) => Some(text.clone()),
        _ => None,
    }
}

/// JS 的数值字段 → `u64`：`1` 与 `1.0` 是同一个数（`serde_json` 的 `as_u64` 只认前者的
/// 表示），因此整数取整后接受；负数/非有限值返回 [`None`]；大于 `u64::MAX as f64` 的值返回
/// [`None`]，但恰好等于该值的输入（2^64）会经 Rust 浮点转整数的饱和语义得到 `u64::MAX`
/// （冻结的协议字段是 `u64`，见模块文档）。
fn js_u64(value: Option<&Value>) -> Option<u64> {
    let number = value?.as_f64()?;
    if !number.is_finite() || number.fract() != 0.0 || number < 0.0 || number > u64::MAX as f64 {
        return None;
    }
    Some(number as u64)
}

/// `JSON.parse(value)` 的兜底：TS 在类型不是字符串时会让 `JSON.parse` 走 `String(value)`
/// 之前的 `ToString` 步骤。
///
/// TS 的 `JSON.parse(5)` → `5`；`JSON.parse(null)` → `null`；`JSON.parse(true)` → `true`；
/// `JSON.parse(undefined)` 抛 `SyntaxError: "undefined" is not valid JSON`（V8 的
/// `JSON.parse` 对非字符串先做 `ToString`）。
pub(super) fn parse_bridge_value(value: Option<&Value>, what: &str) -> Result<Value, BridgeError> {
    match value {
        Some(Value::String(text)) => parse_bridge_json(text, what),
        // TS: `JSON.parse(undefined)` → `SyntaxError`，模板是 `"undefined" is not valid JSON`；
        // 桥接层统一成 `<what> is not valid JSON`。
        None => Err(BridgeError::new(format!("{what} is not valid JSON"))),
        // 非字符串：`ToString(value)` 后再 `JSON.parse`（数字/布尔/null 的文本都是合法 JSON）。
        Some(other) => parse_bridge_json(&kiana_json::js_string::js_string(Some(other)), what),
    }
}

/// 解码 `writes`：`[key, json]` 是写入，`[key]` 是删除。
///
/// TS: `execution.ts#parseStoreWrites`。参数是 `JSON.parse` 之后的值；调用方负责先按
/// [`parse_bridge_value`] 的规则解析（TS 的 `JSON.parse(5)` 会先 `ToString` 再解析）。
fn parse_store_writes_value(entries: &Value) -> Result<CodemodeStoreWrites, BridgeError> {
    let Value::Array(entries) = entries else {
        return Err(BridgeError::new("store writes are not an array"));
    };
    let mut writes = CodemodeStoreWrites::default();
    for entry in entries {
        let Value::Array(entry) = entry else {
            return Err(BridgeError::new("store writes contain a malformed entry"));
        };
        let malformed = || BridgeError::new("store writes contain a malformed entry");
        let Some(Value::String(key)) = entry.first() else {
            return Err(malformed());
        };
        let value = match entry.len() {
            1 => None,
            2 => match entry.get(1) {
                Some(Value::String(value)) => Some(value),
                _ => return Err(malformed()),
            },
            _ => return Err(malformed()),
        };
        match value {
            None => writes.delete.push(key.clone()),
            Some(value) => {
                let parsed = parse_bridge_json(
                    value,
                    &format!("store value for {}", kiana_json::js_string::js_quote(key)),
                )?;
                writes.set.insert(key.clone(), parsed);
            }
        }
    }
    Ok(writes)
}

/// `{ seq, issued }` 的 `during`（确定性模式）。
///
/// TS: `during === undefined ? {} : { during: { seq: during.seq, issued: during.issued } }`
/// （`execution.ts#finish`）。字段缺失时 `undefined`；冻结的 [`CodemodeDuring`] 是两个
/// `u64`，因此缺失的字段取 0（真实 prelude 永远给数字）。
///
/// 非对象（含 `null`）在这里当作缺失：TS 对 `null` 会抛 TypeError，而那个 throw 发生在
/// `finish()` 内部、`finished` 已置位之后，结果 promise 因此永不结算、`close()` 也挂住
/// （node 26 实测）——一个不可取的崩溃路径，见模块文档。
fn parse_during(value: Option<&Value>) -> Option<CodemodeDuring> {
    let Some(Value::Object(object)) = value else {
        return None;
    };
    Some(CodemodeDuring {
        seq: js_u64(object.get("seq")).unwrap_or(0),
        issued: js_u64(object.get("issued")).unwrap_or(0),
    })
}

/// 解码脚本错误 `{ name?, message, stack? }`（`JSON.parse` 之后的值）。
///
/// TS: `execution.ts#parseScriptError`。调用方先用 [`parse_bridge_value`] 解析。
fn parse_script_error_value(parsed: &Value) -> Result<CodemodeError, BridgeError> {
    let object = match parsed {
        Value::Object(object) => Some(object),
        // TS 的 `typeof parsed !== "object" || parsed === null`：数组能走到解构，但取不到字段，
        // 于是落到 "script error is malformed"。
        Value::Array(_) => None,
        _ => return Err(BridgeError::new("script error is not an object")),
    };
    let Some(object) = object else {
        return Err(BridgeError::new("script error is malformed"));
    };
    let message = match object.get("message") {
        Some(Value::String(message)) => message.clone(),
        _ => return Err(BridgeError::new("script error is malformed")),
    };
    let name = match object.get("name") {
        None => None,
        Some(Value::String(name)) => Some(name.clone()),
        Some(_) => return Err(BridgeError::new("script error is malformed")),
    };
    let stack = match object.get("stack") {
        None => None,
        Some(Value::String(stack)) => Some(stack.clone()),
        Some(_) => return Err(BridgeError::new("script error is malformed")),
    };
    Ok(CodemodeError {
        kind: CodemodeErrorKind::Script,
        name,
        message,
        stack,
    })
}

/// 宿主处理 VM 消息时的失败。
#[derive(Debug)]
pub(super) enum HostFailure {
    /// 桥接载荷无法解码，最终文案是 `Sandbox bridge broken: …`。
    Bridge(BridgeError),
    /// 宿主回调 panic（或缺少必填回调），最终文案是 `Sandbox host failed: …`。
    Host(String),
    ToolCallLimitExceeded {
        scope: &'static str,
        limit: usize,
    },
}

impl From<BridgeError> for HostFailure {
    fn from(error: BridgeError) -> Self {
        HostFailure::Bridge(error)
    }
}

impl Execution {
    /// launcher 的一条消息：失败在宿主侧结算，不会逃进 launcher 的传输层。
    ///
    /// TS: `execution.ts#Execution.receive`。
    pub(super) fn receive(self: &Arc<Self>, message: Value) {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.handle_message(&message)
        }));
        let error = match outcome {
            Ok(Ok(())) => return,
            Ok(Err(HostFailure::Bridge(error))) => CodemodeError::new(
                CodemodeErrorKind::Sandbox,
                format!(
                    "Sandbox bridge broken: {error}. The script may have modified built-ins such as a prototype's toJSON."
                ),
            ),
            Ok(Err(HostFailure::Host(message))) => CodemodeError::new(
                CodemodeErrorKind::Sandbox,
                format!("Sandbox host failed: {message}"),
            ),
            Ok(Err(HostFailure::ToolCallLimitExceeded { scope, limit })) => CodemodeError {
                kind: CodemodeErrorKind::Script,
                name: Some("ToolCallLimitExceeded".to_owned()),
                message: format!("Maximum {scope} tool calls exceeded (limit: {limit})"),
                stack: None,
            },
            Err(payload) => CodemodeError::new(
                CodemodeErrorKind::Sandbox,
                format!("Sandbox host failed: {}", panic_message(payload)),
            ),
        };
        self.finish(Some(error), None, None, None);
    }

    /// TS: `execution.ts#Execution.handleMessage`。
    fn handle_message(self: &Arc<Self>, message: &Value) -> Result<(), HostFailure> {
        if self.is_finished() {
            return Ok(());
        }
        if !is_worker_to_host_message(message) {
            return Err(BridgeError::new("unknown message from the worker").into());
        }
        // TS 的守卫只校验 `type`，其余字段在解构时按原样读取。这里因此按字段**结构化**解码，
        // 不整体走 serde：整体反序列化会把「类型不对」变成 serde 文本（`Sandbox host failed: …`），
        // 而 TS 要么安静接受（例如 `{"type":"output"}` 推入 `undefined`），要么把它交给桥接层
        // 的解析器（例如 `value: 5` 经 `JSON.parse(5)` 得到 `5`）。
        let object = match message {
            Value::Object(object) => object,
            // `is_worker_to_host_message` 要求对象，这里不可能到。
            _ => return Err(BridgeError::new("unknown message from the worker").into()),
        };
        let type_name = object
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match type_name {
            "output" => {
                // TS: `output.push(message.item)`——**不校验**、也不会抛错：任何值（含
                // `undefined`）都进 `output`。冻结的 `CodemodeOutputItem` 只能表示规范的两支
                // （`{type:"text",text}` / `{type:"image",data,mimeType}`），其余形状（缺
                // `item`、类型不对、未知 `type`）无法表达，这里跳过该项而不是让整次执行以
                // `Sandbox host failed: …` 结束——TS 永远不会因为一条 output 消息失败。真实
                // prelude 只产生规范形状。
                if let Some(item) = object.get("item")
                    && let Ok(item) = serde_json::from_value::<CodemodeOutputItem>(item.clone())
                {
                    if let CodemodeOutputItem::Text {
                        text,
                        console: Some(true),
                    } = &item
                    {
                        self.emit(|| crate::runtime::execution::CodemodeEvent::ConsoleOutput {
                            text: text.clone(),
                        });
                    }
                    let mut output = self.output.lock().expect("output mutex");
                    if !self.is_finished() {
                        output.push(item);
                    }
                }
                Ok(())
            }
            "call" => {
                // TS 的 `const { id, name, target } = message` 是原样取值：`id` 不是数字时
                // `pending.has(undefined)` 为假，调用会照常登记（`pending` 用 `undefined` 作键），
                // 于是 `onCall` 收到 `id: undefined`。Rust 的冻结协议里 `id` 是 `u64`，这里只在
                // 它是非负整数（`1` 与 `1.0` 等价）时接受，否则当作 `0`（这条消息不会与任何
                // 真实调用相同；真实 prelude 永远发数字）。
                let id = js_u64(object.get("id")).unwrap_or(0);
                // TS: `const isTool = message.target === "tool"`（execute 路径）/
                // `target === "tool" ? … : undefined`（`forwardCall` 的记录）。判定的是
                // **是否等于 `"tool"`**，所以缺失、`null`、任何别的字符串都落到 globals 一侧。
                let target = match object.get("target").and_then(Value::as_str) {
                    Some("tool") => CallTarget::Tool,
                    _ => CallTarget::Global,
                };
                let name = string_field(object, "name").unwrap_or_default();
                let args = object.get("args").cloned();
                match self.control.clone() {
                    Some(control) => self.forward_call(id, target, name, args, &control),
                    None => self.handle_call(id, target, name, args),
                }
            }
            "started" => {
                if let Some(on_started) = self
                    .control
                    .as_ref()
                    .and_then(|control| control.on_started.clone())
                {
                    // TS: `onStarted(message.fingerprint)`——指纹缺失时是 `undefined`。冻结的回调
                    // 收 `String`，用空串表示（真实 prelude 永远给字符串）。
                    let fingerprint = string_field(object, "fingerprint").unwrap_or_default();
                    call_host(|| on_started(fingerprint)).map_err(HostFailure::Host)?;
                }
                Ok(())
            }
            "idle" => {
                if let Some(on_idle) = self
                    .control
                    .as_ref()
                    .and_then(|control| control.on_idle.clone())
                {
                    // TS: 缺失字段是 `undefined`；`u64` 用 0 表示（真实 prelude 永远给数字）。
                    let seq = js_u64(object.get("seq")).unwrap_or(0);
                    let issued = js_u64(object.get("issued")).unwrap_or(0);
                    call_host(|| on_idle(seq, issued)).map_err(HostFailure::Host)?;
                }
                Ok(())
            }
            "done" => self.handle_done(object),
            "crash" => {
                // TS: `{ kind: "sandbox", message: message.message }`；缺失时 `message` 是
                // `undefined`（JSON 里无该键）。`CodemodeError.message` 是 `String`，用空串。
                let message = string_field(object, "message").unwrap_or_default();
                self.finish(
                    Some(CodemodeError::new(CodemodeErrorKind::Sandbox, message)),
                    None,
                    None,
                    None,
                );
                Ok(())
            }
            // `is_worker_to_host_message` 已经限定过 type。
            _ => Err(BridgeError::new("unknown message from the worker").into()),
        }
    }

    /// `done` 的两支：按 `message.ok` 判别（TS 用 `if (!message.ok)`，任何 falsy 值都走失败支）。
    fn handle_done(
        self: &Arc<Self>,
        object: &serde_json::Map<String, Value>,
    ) -> Result<(), HostFailure> {
        // 先解码、后 `finish()`（`finish` 一旦开始就不得再抛错）。
        let during = parse_during(object.get("during"));
        let ok = match object.get("ok") {
            Some(Value::Bool(ok)) => *ok,
            // TS 的 `if (!message.ok)` 是 JS 真值判断：缺失与 `null` 是 falsy；非零数、非空串、
            // 数组与对象都是 truthy（下面各分支一一对应）。
            Some(Value::Null) => false,
            Some(Value::Number(number)) => number.as_f64().is_some_and(|v| v != 0.0),
            Some(Value::String(text)) => !text.is_empty(),
            Some(Value::Array(_)) | Some(Value::Object(_)) => true,
            None => false,
        };
        if !ok {
            let error = parse_script_error_value(&parse_bridge_value(
                object.get("error"),
                "script error",
            )?)?;
            self.finish(Some(error), None, None, during);
            return Ok(());
        }
        // TS: `message.value === undefined ? undefined : parseBridgeJson(message.value, "return value")`。
        let value = match object.get("value") {
            None => None,
            Some(raw) => Some(parse_bridge_value(Some(raw), "return value")?),
        };
        // TS: `parseStoreWrites(message.writes)`；`writes` 缺失时 `parseBridgeJson(undefined, …)`
        // 也抛（`JSON.parse(undefined)` → SyntaxError），落到同一条 bridge 错误。
        let writes =
            parse_store_writes_value(&parse_bridge_value(object.get("writes"), "store writes")?)?;
        self.finish(None, value, Some(writes), during);
        Ok(())
    }
}
