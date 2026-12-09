// Node 形状错误的单一来源。同一个 JSON 对象走两条路：
//
// - 同步原语：`throw_node_error` 用 `make_error_object` 直接物化成 Error 实例并 `ctx.throw`；
// - 异步 kind：`HostValue::Json(node_error(...))` 投给 promise，JS 侧
//   `__kiana_node_internal.promise` 看到 `__kianaError` 标记后调用 `nodeError` 物化。
//
// 两条路径必须字段一致（`code`/`errno`/`syscall`/`path`/`dest` 等），否则同步与异步 API
// 抛出的错误形状会分叉；`js/prelude_node.js` 的 `nodeError` 是异步侧的字段清单。
use rquickjs::{Ctx, Function, Object, Value};

/// 构造 Node 错误对象（`Error`/`TypeError`/`RangeError`…）并抛出。
///
/// 物化失败时返回 `make_error_object` 的错误（此时没有挂起 JS 异常，调用方看到的是
/// rquickjs 层的失败）；成功时用 `ctx.throw` 挂起异常并返回错误信号。
pub fn throw_node_error(ctx: &Ctx<'_>, json: serde_json::Value) -> rquickjs::Error {
    match make_error_object(ctx, &json) {
        Ok(value) => ctx.throw(value),
        Err(error) => error,
    }
}

/// Node 错误值的 JSON 形状。
///
/// `__kianaError: true` 是给 JS 侧识别“这是一条宿主错误”的标记；`name` 决定同步路径用哪个
/// 构造器（`TypeError`/`RangeError`…），其余可选字段原样成为错误对象的同名属性。
/// 未提供的字段不会出现在 JSON 里，JS 侧也就不会设置对应属性（`undefined` 与“没有该属性”
/// 在 Node 的检查里通常等价）。
pub fn node_error(
    name: &str,
    message: String,
    code: Option<&str>,
    errno: Option<i32>,
    syscall: Option<&str>,
    path: Option<&str>,
) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    map.insert("__kianaError".into(), serde_json::Value::Bool(true));
    map.insert("name".into(), serde_json::Value::String(name.to_owned()));
    map.insert("message".into(), serde_json::Value::String(message));
    if let Some(code) = code {
        map.insert("code".into(), serde_json::Value::String(code.to_owned()));
    }
    if let Some(errno) = errno {
        map.insert("errno".into(), serde_json::Value::Number(errno.into()));
    }
    if let Some(syscall) = syscall {
        map.insert(
            "syscall".into(),
            serde_json::Value::String(syscall.to_owned()),
        );
    }
    if let Some(path) = path {
        map.insert("path".into(), serde_json::Value::String(path.to_owned()));
    }
    serde_json::Value::Object(map)
}

/// 把 [`node_error`] 的形状物化成 JS Error（带 code/errno/syscall/path）。
///
/// 细节与边界：
/// - `name` 是 `TypeError`/`RangeError`/`SyntaxError`/`ReferenceError`/`URIError`/`EvalError`
///   时用对应构造器；`AbortError` 与其它未知名字用 `Error` 构造器再补 `name`；
/// - `code` 为 `ABORT_ERR` 时强制 `name = "AbortError"`；
/// - `message`/`name`/`__kianaError` 不写进属性循环（前两个已由构造器/上面的分支处理）；
/// - `path`/`dest`/`src`/`host`/`address`/`port` 与其它未知键：字符串或 i64 才复制，
///   其它 JSON 类型被忽略；未知键的属性写入失败也被忽略（`let _`），已知键则向上传播。
pub fn make_error_object<'js>(
    ctx: &Ctx<'js>,
    json: &serde_json::Value,
) -> rquickjs::Result<Value<'js>> {
    let name = json
        .get("name")
        .and_then(|value| value.as_str())
        .unwrap_or("Error");
    let message = json
        .get("message")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    let ctor: Function<'js> = match name {
        "TypeError" | "RangeError" | "SyntaxError" | "ReferenceError" | "URIError"
        | "EvalError" => ctx
            .globals()
            .get::<_, Option<Function<'js>>>(name)?
            .unwrap_or(ctx.globals().get("Error")?),
        "AbortError" => ctx.globals().get("Error")?,
        _ => ctx.globals().get("Error")?,
    };
    let object: Object<'js> = ctor.call((message.to_owned(),))?;
    if name != "Error"
        && name != "TypeError"
        && name != "RangeError"
        && name != "SyntaxError"
        && name != "ReferenceError"
        && name != "URIError"
        && name != "EvalError"
    {
        object.set("name", name)?;
    }
    if let Some(map) = json.as_object() {
        for (key, value) in map {
            match key.as_str() {
                "__kianaError" | "message" | "name" => {}
                "code" => {
                    if let Some(text) = value.as_str() {
                        object.set("code", text)?;
                        if text == "ABORT_ERR" {
                            object.set("name", "AbortError")?;
                        }
                    }
                }
                "errno" => {
                    if let Some(number) = value.as_i64() {
                        object.set("errno", number)?;
                    }
                }
                "syscall" | "path" | "dest" | "src" | "host" | "address" | "port" => {
                    if let Some(text) = value.as_str() {
                        object.set(key.as_str(), text)?;
                    } else if let Some(number) = value.as_i64() {
                        object.set(key.as_str(), number)?;
                    }
                }
                _ => {
                    if let Some(text) = value.as_str() {
                        let _ = object.set(key.as_str(), text);
                    } else if let Some(number) = value.as_i64() {
                        let _ = object.set(key.as_str(), number);
                    }
                }
            }
        }
    }
    Ok(object.into_value())
}

/// `std::io::Error` → Node 错误 JSON（`ENOENT: no such file or directory, open '/x'`）。
///
/// 消息固定为 `{code}: {description}, {syscall} '{path}'`；`name` 恒为 `"Error"`。
/// `syscall` 由调用方按 Node 的选择传入（open/read/write/scandir/unlink/…），它同时进入
/// 消息与 `syscall` 属性。
pub fn io_error(syscall: &str, path: &str, error: &std::io::Error) -> serde_json::Value {
    let (errno, code, description) = errno_info(error);
    let message = format!("{code}: {description}, {syscall} '{path}'");
    node_error(
        "Error",
        message,
        Some(code),
        Some(errno),
        Some(syscall),
        Some(path),
    )
}

/// `std::io::Error` → `(errno, code, description)`，errno 采用 Node/libuv 的**负值**约定。
///
/// - Unix：`raw_os_error()` 命中 `ERRNO_TABLE` 时返回 `-raw` 与该平台的 libc 常量；
/// - 否则（所有非 Unix 平台，以及表中没有的 errno）：按 `ErrorKind` 映射到硬编码表，
///   未知 kind 返回 `(-1, "UNKNOWN", "unknown error")`。
///
/// 非 Unix 分支的数值是 POSIX 的常见值，不是从操作系统读到的。
pub fn errno_info(error: &std::io::Error) -> (i32, &'static str, &'static str) {
    #[cfg(unix)]
    {
        if let Some(raw) = error.raw_os_error()
            && let Some(entry) = ERRNO_TABLE.iter().find(|entry| entry.0 == raw)
        {
            // Node/libuv 在 Unix 上把 errno 取负后暴露（`{ errno: -2, code: 'ENOENT' }`）。
            return (-raw, entry.1, entry.2);
        }
    }
    match error.kind() {
        std::io::ErrorKind::NotFound => (-2, "ENOENT", "no such file or directory"),
        std::io::ErrorKind::PermissionDenied => (-13, "EACCES", "permission denied"),
        std::io::ErrorKind::AlreadyExists => (-17, "EEXIST", "file already exists"),
        std::io::ErrorKind::InvalidInput => (-22, "EINVAL", "invalid argument"),
        std::io::ErrorKind::BrokenPipe => (-32, "EPIPE", "broken pipe"),
        std::io::ErrorKind::TimedOut => (-110, "ETIMEDOUT", "connection timed out"),
        std::io::ErrorKind::ConnectionRefused => (-111, "ECONNREFUSED", "connection refused"),
        std::io::ErrorKind::ConnectionReset => (-104, "ECONNRESET", "connection reset by peer"),
        std::io::ErrorKind::AddrInUse => (-98, "EADDRINUSE", "address already in use"),
        std::io::ErrorKind::AddrNotAvailable => (-99, "EADDRNOTAVAIL", "address not available"),
        std::io::ErrorKind::NotADirectory => (-20, "ENOTDIR", "not a directory"),
        std::io::ErrorKind::IsADirectory => (-21, "EISDIR", "illegal operation on a directory"),
        std::io::ErrorKind::DirectoryNotEmpty => (-39, "ENOTEMPTY", "directory not empty"),
        _ => (-1, "UNKNOWN", "unknown error"),
    }
}

/// Unix errno → Node 的 `(code, description)` 对照表（按线性查找，表很小）。
///
/// 只覆盖常见错误；`libc::E*` 保证数值与目标平台一致。描述文本是 Node 风格的英文短语，
/// 测试断言的只是 `code`/`errno`/`syscall`/`path` 组合，不断言这里的英文。
#[cfg(unix)]
const ERRNO_TABLE: &[(i32, &str, &str)] = &[
    (libc::E2BIG, "E2BIG", "argument list too long"),
    (libc::EACCES, "EACCES", "permission denied"),
    (libc::EADDRINUSE, "EADDRINUSE", "address already in use"),
    (
        libc::EADDRNOTAVAIL,
        "EADDRNOTAVAIL",
        "address not available",
    ),
    (libc::EBADF, "EBADF", "bad file descriptor"),
    (libc::EBUSY, "EBUSY", "resource busy or locked"),
    (
        libc::ECONNABORTED,
        "ECONNABORTED",
        "software caused connection abort",
    ),
    (libc::ECONNREFUSED, "ECONNREFUSED", "connection refused"),
    (libc::ECONNRESET, "ECONNRESET", "connection reset by peer"),
    (libc::EEXIST, "EEXIST", "file already exists"),
    (libc::EISDIR, "EISDIR", "illegal operation on a directory"),
    (libc::ELOOP, "ELOOP", "too many symbolic links encountered"),
    (libc::EMFILE, "EMFILE", "too many open files"),
    (libc::ENAMETOOLONG, "ENAMETOOLONG", "name too long"),
    (libc::ENOENT, "ENOENT", "no such file or directory"),
    (libc::ENOMEM, "ENOMEM", "not enough memory"),
    (libc::ENOSPC, "ENOSPC", "no space left on device"),
    (libc::ENOTDIR, "ENOTDIR", "not a directory"),
    (libc::ENOTEMPTY, "ENOTEMPTY", "directory not empty"),
    (libc::EPERM, "EPERM", "operation not permitted"),
    (libc::EPIPE, "EPIPE", "broken pipe"),
    (libc::EROFS, "EROFS", "read-only file system"),
    (libc::ESPIPE, "ESPIPE", "invalid seek"),
    (libc::ESRCH, "ESRCH", "no such process"),
    (libc::ETIMEDOUT, "ETIMEDOUT", "connection timed out"),
    (libc::EINVAL, "EINVAL", "invalid argument"),
    (libc::ENOSYS, "ENOSYS", "function not implemented"),
    (libc::ENOTSUP, "ENOTSUP", "operation not supported"),
    (libc::EAGAIN, "EAGAIN", "resource temporarily unavailable"),
    (libc::EINTR, "EINTR", "interrupted system call"),
    (libc::EIO, "EIO", "i/o error"),
];
