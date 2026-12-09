use super::{SshFailure, is_js_space};

/// 如何用系统 `ssh` 访问一台机器。
///
/// TS: packages/env/src/ssh.ts#SshTarget
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshTarget {
    /// 主机名或 `~/.ssh/config` 的别名。
    pub host: String,
    /// 登录用户。
    pub user: Option<String>,
    /// 端口。
    pub port: Option<u32>,
    /// 身份文件。
    pub identity_file: Option<String>,
    /// 本应用信任的 host key 文件；`accept_host_key` 往里加。
    pub known_hosts_file: String,
    /// key 存取用的名字，与别名、端口、跳板无关，例如 `kiana-env-<env name>`。
    pub host_key_alias: String,
    /// `ssh` 程序；默认 `ssh`。
    pub ssh: Option<String>,
    /// 代替 `~/.ssh/config` 的配置文件（`-F`）。
    pub config_file: Option<String>,
}

impl SshTarget {
    /// 必填字段的构造器。
    ///
    /// 其余字段（user/port/identity_file/ssh/config_file）都是 `None`。
    pub fn new(
        host: impl Into<String>,
        known_hosts_file: impl Into<String>,
        host_key_alias: impl Into<String>,
    ) -> Self {
        SshTarget {
            host: host.into(),
            user: None,
            port: None,
            identity_file: None,
            known_hosts_file: known_hosts_file.into(),
            host_key_alias: host_key_alias.into(),
            ssh: None,
            config_file: None,
        }
    }
}

fn is_control(character: char) -> bool {
    let code = character as u32;
    code <= 0x1f || code == 0x7f
}

/// 没有前导 `-`（会被 `ssh` 当成选项），也没有空白或控制字符。
///
/// 这些值会直接进入 `ssh` 命令行；空串同样拒绝。诊断只描述字段，避免回显凭据。
pub(super) fn check_field(name: &str, value: &str) -> Result<(), SshFailure> {
    let invalid = value.is_empty()
        || value.starts_with('-')
        || (name == "host key alias" && value.contains(['*', '?', ',', '!']))
        || value.chars().any(|c| is_js_space(c) || is_control(c));
    if invalid {
        let required = if name == "host key alias" {
            "Use a non-empty value without whitespace, control characters, pattern characters, or a leading dash."
        } else {
            "Use a non-empty value without whitespace, control characters, or a leading dash."
        };
        return Err(SshFailure::Other(format!("Invalid SSH {name}. {required}")));
    }
    Ok(())
}

/// 给会展开 `%` 记号的 `ssh` 选项用的路径：加引号，`%` 写成字面量。
///
/// 路径被放进 `-o Name=value` 的单个 argv 元素里；双引号会在 `ssh` 解析该选项时结束引用，
/// 控制字符会破坏选项文本，两者都直接拒绝（空格可以保留在引号内，不做限制）。
fn config_path(name: &str, path: &str) -> Result<String, SshFailure> {
    let invalid = path.is_empty()
        || path
            .chars()
            .any(|character| character == '"' || is_control(character));
    if invalid {
        return Err(SshFailure::Other(format!(
            "Invalid SSH {name} path. Use a non-empty path without double quotes or control characters."
        )));
    }
    Ok(format!("\"{}\"", path.replace('%', "%%")))
}

/// `sshArguments(target)`（`strictHostKeys = true`、`knownHostsFile = target.knownHostsFile`）。
///
/// 构造访问 `target` 的完整 `ssh` 参数（不含远端命令）：使用目标自己的 known-hosts 文件并严格
/// 校验 host key。返回的 Vec 以 `--` 和 `host` 结尾，调用方把远端命令作为下一个（最后一个）
/// 参数追加。只做参数拼装与字段校验，不启动进程；非法字段返回 [`SshFailure::Other`]。
///
/// TS: packages/env/src/ssh.ts#sshArguments
pub fn ssh_arguments(target: &SshTarget) -> Result<Vec<String>, SshFailure> {
    ssh_arguments_with(target, true, &target.known_hosts_file)
}

/// [`ssh_arguments`] 的完整形式。
///
/// `strict_host_keys = true` 用 `StrictHostKeyChecking=yes`，`false` 用 `accept-new`
/// （[`scan_host_key`](super::scan_host_key) 借此把主机出示的 key 记进临时文件）；`known_hosts_file` 覆盖
/// [`SshTarget::known_hosts_file`]（扫描时指向临时目录）。
///
/// 参数顺序本身是契约：本文件的 `ssh_arguments_have_the_documented_order` 测试逐项锁定。
///
/// TS: packages/env/src/ssh.ts#sshArguments
pub fn ssh_arguments_with(
    target: &SshTarget,
    strict_host_keys: bool,
    known_hosts_file: &str,
) -> Result<Vec<String>, SshFailure> {
    check_field("host", &target.host)?;
    check_field("host key alias", &target.host_key_alias)?;
    if let Some(user) = &target.user {
        check_field("user", user)?;
    }
    if let Some(port) = target.port
        && !(1..=65535).contains(&port)
    {
        return Err(SshFailure::Other(format!(
            "Invalid SSH port {port}. Use a port from 1 to 65535."
        )));
    }
    let option = |setting: String| vec!["-o".to_owned(), setting];
    let mut arguments: Vec<String> = Vec::new();
    if let Some(config_file) = &target.config_file {
        arguments.push("-F".to_owned());
        arguments.push(config_file.clone());
    }
    for flag in ["-T", "-a", "-x"] {
        arguments.push(flag.to_owned());
    }
    // 这些设置共同保证 ssh 只做「一条命令」：BatchMode 禁用交互提问；ClearAllForwardings /
    // ForwardAgent / ForwardX11 关掉各类转发；ControlMaster / ControlPath 关掉连接复用；
    // RemoteCommand / PermitLocalCommand 让 ~/.ssh/config 里的命令不生效；SendEnv=-* 不转发
    // locale。UserKnownHostsFile 指向本应用自己的文件，HostKeyAlias 用与主机名、端口、跳板机
    // 无关的固定别名，因此信任记录不会随连接方式变化。
    let settings = vec![
        "BatchMode=yes".to_owned(),
        "ClearAllForwardings=yes".to_owned(),
        "ForwardAgent=no".to_owned(),
        "ForwardX11=no".to_owned(),
        "ControlMaster=no".to_owned(),
        "ControlPath=none".to_owned(),
        "RemoteCommand=none".to_owned(),
        "PermitLocalCommand=no".to_owned(),
        "SendEnv=-*".to_owned(),
        "ConnectTimeout=10".to_owned(),
        "ServerAliveInterval=15".to_owned(),
        format!(
            "StrictHostKeyChecking={}",
            if strict_host_keys {
                "yes"
            } else {
                "accept-new"
            }
        ),
        format!(
            "UserKnownHostsFile={}",
            config_path("known hosts file", known_hosts_file)?
        ),
        "GlobalKnownHostsFile=none".to_owned(),
        "HashKnownHosts=no".to_owned(),
        format!("HostKeyAlias={}", target.host_key_alias),
    ];
    arguments.extend(option_vec(&settings));
    if let Some(user) = &target.user {
        arguments.push("-l".to_owned());
        arguments.push(user.clone());
    }
    if let Some(port) = target.port {
        arguments.push("-p".to_owned());
        arguments.push(port.to_string());
    }
    if let Some(identity_file) = &target.identity_file {
        arguments.extend(option(format!(
            "IdentityFile={}",
            config_path("identity file", identity_file)?
        )));
        arguments.extend(option("IdentitiesOnly=yes".to_owned()));
    }
    arguments.push("--".to_owned());
    arguments.push(target.host.clone());
    Ok(arguments)
}

fn option_vec(settings: &[String]) -> Vec<String> {
    let mut arguments = Vec::with_capacity(settings.len() * 2);
    for setting in settings {
        arguments.push("-o".to_owned());
        arguments.push(setting.clone());
    }
    arguments
}
