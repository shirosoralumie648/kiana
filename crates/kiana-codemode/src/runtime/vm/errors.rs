//! 保存 VM 失败类型，并生成脚本异常、宿主错误和 Wasm 陷阱的文本。
//! 这些文案由启动错误以及宿主协议的失败消息使用。

use std::fmt;

use super::StartVmError;
use super::clock::js_to_uint32;
use crate::runtime::diagnostics::{CallSite, memory_limit_message};

/// 宿主函数「抛进」wasm 的错误（TS 里是 WASI shim 抛出的 JS 异常）。
///
/// wasmtime 的宿主函数只能通过 `Err` 中止 wasm 调用（等价于 trap）；这里把 JS 异常的名字
/// 与文案带在错误对象上，由 [`wasm_failure`] 还原成 `crash` 的 `Name: message`，即同一个
/// 异常抛到 `startVm`/`deliver` 时应呈现的形态。
#[derive(Debug)]
pub(super) struct HostThrown {
    /// `RangeError` 等。
    pub(super) name: &'static str,
    /// `error.message`。
    pub(super) message: String,
}

impl fmt::Display for HostThrown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.name, self.message)
    }
}

impl std::error::Error for HostThrown {}

/// `String.prototype.trimEnd()` 的空白集合（ECMAScript 的 `WhiteSpace` + `LineTerminator`）。
///
/// 不能直接用 `str::trim_end`：Rust 的 `char::is_whitespace` 不是这个集合——它把 U+0085
/// 当空白（ECMAScript 不算），却不含 U+FEFF（ECMAScript 的 `WhiteSpace` 含）。`stack`
/// 文本是稳定的用户可见输出（由锁定测试比对），所以这里逐项列出。
pub(super) fn js_trim_end(text: &str) -> &str {
    text.trim_end_matches(|ch: char| {
        matches!(
            ch,
            '\u{0009}'
                | '\u{000A}'
                | '\u{000B}'
                | '\u{000C}'
                | '\u{000D}'
                | '\u{0020}'
                | '\u{00A0}'
                | '\u{1680}'
                | '\u{2000}'
                ..='\u{200A}'
                    | '\u{2028}'
                    | '\u{2029}'
                    | '\u{202F}'
                    | '\u{205F}'
                    | '\u{3000}'
                    | '\u{FEFF}'
        )
    })
}

// ---- guest 值（`JSValueHandle` 的堆盒） ----

/// `JSException`：guest 抛出的错误，读出的三个字段。
///
/// TS: `JSException`（`name` 缺省为 `"Error"`，`message` 缺省退回 `handle.toString()`，
/// `stack` 未定义时为 `undefined`）。
pub(super) struct JsException {
    pub(super) name: String,
    pub(super) message: String,
    pub(super) stack: Option<String>,
}

/// 宿主侧的 `Error`（VM 回调之外的失败），[`crash_message`] 拼成 `Name: message`。
pub(super) struct HostFailure {
    pub(super) name: &'static str,
    pub(super) message: String,
}

impl HostFailure {
    pub(super) fn new(message: impl Into<String>) -> Self {
        HostFailure {
            name: "Error",
            message: message.into(),
        }
    }
}

/// VM 里发生的一次失败：guest 异常或宿主侧错误。
pub(super) enum Failure {
    /// guest 抛出的错误（可能带栈）。
    Js(JsException),
    /// 宿主侧的错误（`new Error("…")`）。
    Host(HostFailure),
}

impl Failure {
    pub(super) fn during_prelude(self, memory_limit: Option<f64>) -> Self {
        match self {
            // QuickJS reports allocation failure during parsing as a syntax error.
            Self::Js(error) if error.name == "SyntaxError" && error.message == "out of memory" => {
                Self::Host(HostFailure {
                    name: "InternalError",
                    message: memory_limit_message(memory_limit.map(js_to_uint32)),
                })
            }
            failure => failure,
        }
    }

    /// TS 的 `crashMessage(error)`：`error instanceof Error ? name + ": " + message : String(error)`。
    ///
    /// 这里两支都是 `Error`，所以总是 `Name: message`。
    pub(super) fn crash_text(&self) -> String {
        match self {
            Failure::Js(error) => format!("{}: {}", error.name, error.message),
            Failure::Host(error) => format!("{}: {}", error.name, error.message),
        }
    }
}

// ---- 错误文本 ----

/// `describeException(error)`：`done` 的失败载荷。
///
/// TS: `describeException`（`JSON.stringify({ name, message, stack })`，`stack` 在
/// `trimEnd` 后非空时是 `head + "\n" + stack`，否则是 `head`；`head` 在 `message` 为空时
/// 只有 `name`）。
///
/// 返回值是 JSON **文本**，直接放进 `done` 的 `error` 字段（协议里是 `String`）。没有可用
/// 的 `stack` 时，JSON 里的 `stack` 键就是 `head`（`name`，或 `name: message`）；
/// `done.error` 始终是整段 JSON 文本（含 `name`/`message`/`stack` 三个键），不是其中
/// 某一个字段。
pub(super) fn describe_exception(error: &JsException) -> String {
    let head = if error.message.is_empty() {
        error.name.clone()
    } else {
        format!("{}: {}", error.name, error.message)
    };
    let trimmed = error.stack.as_deref().map(js_trim_end);
    let stack = match trimmed {
        Some(text) if !text.is_empty() => format!("{head}\n{text}"),
        _ => head,
    };
    let mut map = serde_json::Map::new();
    map.insert(
        "name".to_string(),
        serde_json::Value::String(error.name.clone()),
    );
    map.insert(
        "message".to_string(),
        serde_json::Value::String(error.message.clone()),
    );
    map.insert("stack".to_string(), serde_json::Value::String(stack));
    kiana_json::js_object::stringify(&serde_json::Value::Object(map))
}

pub(super) fn describe_guest_memory_error(
    error: String,
    configured_limit: Option<f64>,
    site: Option<&CallSite>,
) -> String {
    let Ok(serde_json::Value::Object(mut fields)) = kiana_json::js_parse::parse(&error) else {
        return error;
    };
    let name = fields.get("name").and_then(serde_json::Value::as_str);
    let message = fields.get("message").and_then(serde_json::Value::as_str);
    if name != Some("InternalError") || message != Some("out of memory") {
        return error;
    }
    let mut message = memory_limit_message(configured_limit.map(js_to_uint32));
    if let Some(site) = site {
        use std::fmt::Write as _;
        let _ = write!(message, " While processing the result from {site}.");
    }
    if let Some(serde_json::Value::String(stack)) = fields.get_mut("stack")
        && let Some(frames) = stack.strip_prefix("InternalError: out of memory")
    {
        *stack = format!("InternalError: {message}{frames}");
    }
    fields.insert("message".to_owned(), serde_json::Value::String(message));
    kiana_json::js_object::stringify(&serde_json::Value::Object(fields))
}

/// 一次失败对应的 `crash` 载荷文本：`Name: message`。
pub(super) fn crash_message(failure: &Failure) -> String {
    failure.crash_text()
}

/// wasm 调用失败（trap / 宿主抛错 / 类型不匹配）的 `crash` 文本。
///
/// 三种来源：
/// - [`HostThrown`]：WASI 导入「抛」出的异常（如非有限时钟的 `RangeError`），guest 接不住，
///   与 TS 的宿主异常同路径；
/// - [`wasmtime::Trap`]：wasm 帧自己失败。V8（TS 的宿主）把 wasm 栈耗尽报成
///   `RangeError: Maximum call stack size exceeded`、把越界内存访问报成
///   `RuntimeError: memory access out of bounds`；这里按同样的名字与文案翻译，避免
///   wasmtime 的 `wasm trap: …` 前缀泄漏给脚本层；
/// - 其余（实例化/类型不匹配等）：`RuntimeError: <压平后的错误链>`。
pub(super) fn wasm_failure(error: wasmtime::Error) -> Failure {
    if let Some(thrown) = error.downcast_ref::<HostThrown>() {
        return Failure::Host(HostFailure {
            name: thrown.name,
            message: thrown.message.clone(),
        });
    }
    if let Some(trap) = error.downcast_ref::<wasmtime::Trap>() {
        let name = match trap {
            wasmtime::Trap::StackOverflow => "RangeError",
            _ => "RuntimeError",
        };
        return Failure::Host(HostFailure {
            name,
            message: trap_message(trap),
        });
    }
    Failure::Host(HostFailure {
        name: "RuntimeError",
        message: collapse_whitespace(&format!("{error:#}")),
    })
}

/// trap 的 V8 文案（`WebAssembly.RuntimeError: …` 的 message 部分）。
///
/// 只翻译能出现的几种；其余保留 wasmtime 的描述（脚本层本来也不该看到引擎内部文案，
/// 这里宁可如实报告引擎的限制）。
fn trap_message(trap: &wasmtime::Trap) -> String {
    match trap {
        wasmtime::Trap::StackOverflow => "Maximum call stack size exceeded".to_string(),
        wasmtime::Trap::MemoryOutOfBounds => "memory access out of bounds".to_string(),
        wasmtime::Trap::TableOutOfBounds => "table index is out of bounds".to_string(),
        wasmtime::Trap::IndirectCallToNull | wasmtime::Trap::BadSignature => {
            "null function or function signature mismatch".to_string()
        }
        wasmtime::Trap::UnreachableCodeReached => "unreachable".to_string(),
        wasmtime::Trap::IntegerDivisionByZero => "divide by zero".to_string(),
        wasmtime::Trap::IntegerOverflow => "divide result unrepresentable".to_string(),
        wasmtime::Trap::BadConversionToInteger => "invalid conversion to integer".to_string(),
        wasmtime::Trap::HeapMisaligned => "unaligned atomic".to_string(),
        other => collapse_whitespace(&other.to_string()),
    }
}

/// 把多行错误压成一行（`Display` 的 `{:#}` 会带上下文链）。
fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            pending_space = true;
            continue;
        }
        if pending_space && !out.is_empty() {
            out.push(' ');
        }
        pending_space = false;
        out.push(ch);
    }
    out
}

/// 把一次 wasm 调用失败转成 [`StartVmError`]（`QuickJS.create` 期间的失败都走这里）。
pub(super) fn start_error(error: wasmtime::Error) -> StartVmError {
    StartVmError::new(collapse_whitespace(&format!("{error:#}")))
}
