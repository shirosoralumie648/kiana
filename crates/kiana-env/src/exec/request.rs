use super::grace_period;
use super::spill::{MAX_SPILL_BYTES, SpillLimits};
use crate::errors::Failure;
use crate::window::Window;
use serde_json::{Map, Value};
use std::time::Duration;

/// 一个 `exec` 请求解析后的形式；字段名与协议 JSON 对应（见 docs/wiki/reference/control-protocol-v3.md 的 `exec` 一节）。
///
/// `command` 与 `argv` 二选一，两者都给时 `command` 优先（`run` 的匹配顺序）；`cwd` 必填。
/// `env` 只应用值为字符串的键（`sys::configure` 忽略其他类型）；`inherit_env` 决定是否继承守护进程
/// 自身环境；`timeout`、`spill`、`window` 为可选项。
pub struct ExecRequest {
    /// 要交给 shell 执行的命令字符串（与 `argv` 二选一）。
    pub command: Option<String>,
    /// 直接执行的参数数组：首元素是程序名，其余是参数（与 `command` 二选一）。
    pub argv: Option<Vec<String>>,
    /// 工作目录，必填；不存在时命令以 `spawn_error` 失败。
    pub cwd: String,
    /// 追加 / 覆盖的环境变量；值为非字符串的键在 `sys::configure` 中被忽略。
    pub env: Map<String, Value>,
    /// 是否继承守护进程自身的环境（协议字段 `inheritEnv`，默认 true）。
    pub inherit_env: bool,
    /// 指定 shell 路径（协议字段 `shellPath`）；路径不存在时失败为 `shell_unavailable`。
    pub shell_path: Option<String>,
    /// Load the shell's login configuration before running the command.
    pub login_shell: bool,
    /// Leave stdin open to receive ordered payload frames.
    pub pipe_stdin: bool,
    /// 整个命令（含输出收集）的超时；由协议字段 `timeoutMs` 换算而来。
    pub timeout: Option<Duration>,
    /// Grace before cancellation or timeout escalates to a forced kill.
    pub grace: Option<Duration>,
    /// 完整输出的溢写阈值 `(afterBytes, afterLines)`；两个字段都必须是 u64。
    pub spill: Option<SpillLimits>,
    /// 输出窗口；指定 `window` 时必须提供完整配置。
    pub window: Option<Window>,
}

impl ExecRequest {
    /// 从请求 JSON 解析；缺少 `cwd` 时返回 `EINVAL`。
    ///
    /// `command` 优先，否则检查 `argv` 的类型。指定 `window` 或 `spill` 时，配置不完整
    /// 或无效会返回 `EINVAL`。`timeoutMs` 用 f64 换算，负数、NaN 或过大的值返回 `EINVAL`。
    pub fn from_json(json: &Value) -> Result<ExecRequest, Failure> {
        let strings = |value: &Value| -> Option<Vec<String>> {
            value
                .as_array()?
                .iter()
                .map(|item| item.as_str().map(str::to_string))
                .collect()
        };
        let cwd = json["cwd"]
            .as_str()
            .ok_or_else(|| Failure::new("EINVAL", "exec needs cwd"))?
            .to_string();
        let command = json["command"].as_str().map(str::to_string);
        let argv = strings(&json["argv"]);
        if command.is_none() && !json["argv"].is_null() && argv.is_none() {
            return Err(Failure::new(
                "EINVAL",
                "exec argv must be a non-empty array of strings; put the executable first",
            ));
        }
        Ok(ExecRequest {
            command,
            argv,
            cwd,
            env: json["env"].as_object().cloned().unwrap_or_default(),
            inherit_env: json["inheritEnv"].as_bool().unwrap_or(true),
            shell_path: json["shellPath"].as_str().map(str::to_string),
            login_shell: json["loginShell"].as_bool().unwrap_or(false),
            pipe_stdin: json["pipeStdin"].as_bool().unwrap_or(false),
            timeout: match json["timeoutMs"].as_f64() {
                Some(ms) => {
                    let timeout = Duration::try_from_secs_f64(ms / 1000.0).map_err(|_| {
                        Failure::new(
                            "EINVAL",
                            "exec timeoutMs must be a non-negative finite number",
                        )
                    })?;
                    // `Duration` 能表示约 5.8e11 年，但 `Instant::now() + timeout` 只能
                    // 表示到平台的 `Instant` 上限；1e22ms 这类值能通过
                    // `try_from_secs_f64`，随后在 `Instant::now() + timeout` 处 panic。
                    // 这里把上限收紧到 10 年：既覆盖任何合理的命令超时，也保证后续
                    // `checked_add` 不会溢出。
                    const MAX_TIMEOUT: Duration = Duration::from_secs(10 * 365 * 24 * 60 * 60);
                    if timeout > MAX_TIMEOUT {
                        return Err(Failure::new(
                            "EINVAL",
                            "exec timeoutMs must be a non-negative finite number",
                        ));
                    }
                    Some(timeout)
                }
                None => None,
            },
            grace: grace_period(json)?,
            spill: json.get("spill").map(spill_limits).transpose()?,
            window: json.get("window").map(Window::from_json).transpose()?,
        })
    }
}

fn spill_limits(value: &Value) -> Result<SpillLimits, Failure> {
    let fields = value
        .as_object()
        .ok_or_else(|| Failure::new("EINVAL", "exec spill must be an object"))?;
    let threshold = |field| {
        fields.get(field).and_then(Value::as_u64).ok_or_else(|| {
            Failure::new(
                "EINVAL",
                format!("exec spill.{field} must be a non-negative integer"),
            )
        })
    };
    let after_bytes = threshold("afterBytes")?;
    let after_lines = threshold("afterLines")?;
    let max_bytes = match fields.get("maxBytes") {
        Some(_) => threshold("maxBytes")?,
        None => MAX_SPILL_BYTES,
    };
    if !(1..=MAX_SPILL_BYTES).contains(&max_bytes) {
        return Err(Failure::new(
            "EINVAL",
            "exec spill.maxBytes must be between 1 byte and the 256 MiB spill limit",
        ));
    }
    // Newline count cannot exceed raw byte count, so both thresholds are unreachable together.
    if after_bytes >= max_bytes && after_lines >= max_bytes {
        return Err(Failure::new(
            "EINVAL",
            "Neither exec spill.afterBytes nor spill.afterLines can trigger before the spill.maxBytes cap (256 MiB spill limit by default); lower at least one threshold",
        ));
    }
    let dir = fields
        .get("dir")
        .map(|dir| {
            dir.as_str()
                .filter(|dir| !dir.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| Failure::new("EINVAL", "exec spill.dir must be a non-empty path"))
        })
        .transpose()?;
    Ok(SpillLimits {
        after_bytes,
        after_lines,
        max_bytes,
        dir,
    })
}
