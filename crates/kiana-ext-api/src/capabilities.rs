//! 扩展能力声明与宿主授权模型。

use std::net::IpAddr;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ExtensionApiError;

/// 扩展申请的权限。缺省清单适用于所有扩展来源，包括项目目录，且不申请任何权限。
/// 宿主应独立审批并保管权限集，再以批准后的权限调用 [`check_capability`]。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct ExtensionCapabilityManifest {
    /// 申请的能力与资源上限。
    pub capabilities: ExtensionCapabilities,
}

/// 扩展能力及其范围。默认值为最小权限，资源上限为零。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct ExtensionCapabilities {
    /// 执行宿主授权的 shell 命令。
    pub shell_exec: bool,
    /// 允许读取的规范绝对根路径。
    pub fs_read_roots: Vec<PathBuf>,
    /// 允许写入的规范绝对根路径。
    pub fs_write_roots: Vec<PathBuf>,
    /// 允许访问的精确 DNS 主机名或 IP 地址。
    pub allowed_hosts: Vec<String>,
    /// 访问或修改 provider 请求、响应或流数据。
    pub provider_intercept: bool,
    /// 注册、替换或注销 provider。
    pub provider_register: bool,
    /// 注册或注销 MCP 服务。
    pub mcp_register: bool,
    /// 订阅原始终端输入。
    pub terminal_raw_input: bool,
    /// 修改会话状态。
    pub session_mutate: bool,
    /// 读取会话环境。
    pub env_read: bool,
    /// 单次授予的最大内存页数。
    pub memory_max_pages: u32,
    /// 单次授予的最大 fuel 用量。
    pub fuel: u64,
    /// 单次操作允许的最长时间，单位为毫秒。
    pub timeout_ms: u64,
}

/// 宿主准备执行的具体操作或即将授予的预算。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExtensionCapability<'a> {
    /// 运行宿主授权的 shell 命令；未批准 `shell_exec` 时被拒。
    ShellExec,
    /// 宿主已解析的规范绝对路径。
    FsRead(&'a Path),
    /// 宿主已解析的规范绝对路径。
    FsWrite(&'a Path),
    /// 实际目标主机，不带 scheme、端口或 IPv6 方括号。
    NetworkHost(&'a str),
    /// 读取或改写 provider 的请求、响应与流数据；未批准 `provider_intercept` 时被拒。
    ProviderIntercept,
    /// 注册、替换或注销 provider；未批准 `provider_register` 时被拒。
    ProviderRegister,
    /// 注册或注销 MCP 服务；未批准 `mcp_register` 时被拒。
    McpRegister,
    /// 订阅原始终端输入；未批准 `terminal_raw_input` 时被拒。
    TerminalRawInput,
    /// 修改会话状态；未批准 `session_mutate` 时被拒。
    SessionMutate,
    /// 读取会话环境；未批准 `env_read` 时被拒。
    EnvRead,
    /// 本次要授予的内存页数；为 0 或超过 `memory_max_pages` 时被拒。
    MemoryPages(u32),
    /// 本次要授予的 fuel 用量；为 0 或超过 `fuel` 时被拒。
    Fuel(u64),
    /// 本次操作允许的时长，单位毫秒；为 0 或超过 `timeout_ms` 时被拒。
    TimeoutMs(u64),
}

/// 检查操作是否在宿主已批准的能力范围内。拒绝错误仅记录能力名。
///
/// 宿主负责在实际 I/O 边界解析并固定文件访问目标、检查每次网络连接的目标，
/// 以及在运行时落实获批的内存、fuel 与超时上限。
pub fn check_capability(
    granted: &ExtensionCapabilities,
    capability: ExtensionCapability<'_>,
) -> Result<(), ExtensionApiError> {
    use ExtensionCapability::*;

    let (name, allowed) = match capability {
        ShellExec => ("shell_exec", granted.shell_exec),
        FsRead(path) => ("fs_read_roots", within_roots(path, &granted.fs_read_roots)),
        FsWrite(path) => (
            "fs_write_roots",
            within_roots(path, &granted.fs_write_roots),
        ),
        NetworkHost(host) => (
            "allowed_hosts",
            granted
                .allowed_hosts
                .iter()
                .any(|entry| same_host(host, entry)),
        ),
        ProviderIntercept => ("provider_intercept", granted.provider_intercept),
        ProviderRegister => ("provider_register", granted.provider_register),
        McpRegister => ("mcp_register", granted.mcp_register),
        TerminalRawInput => ("terminal_raw_input", granted.terminal_raw_input),
        SessionMutate => ("session_mutate", granted.session_mutate),
        EnvRead => ("env_read", granted.env_read),
        MemoryPages(pages) => (
            "memory_max_pages",
            pages > 0 && pages <= granted.memory_max_pages,
        ),
        Fuel(fuel) => ("fuel", fuel > 0 && fuel <= granted.fuel),
        TimeoutMs(ms) => ("timeout_ms", ms > 0 && ms <= granted.timeout_ms),
    };
    if allowed {
        Ok(())
    } else {
        Err(ExtensionApiError::CapabilityDenied { capability: name })
    }
}

fn within_roots(path: &Path, roots: &[PathBuf]) -> bool {
    is_absolute_without_parents(path)
        && roots
            .iter()
            .any(|root| is_absolute_without_parents(root) && path.starts_with(root))
}

fn is_absolute_without_parents(path: &Path) -> bool {
    path.is_absolute() && !path.components().any(|part| part == Component::ParentDir)
}

fn same_host(host: &str, allowed: &str) -> bool {
    match (host.parse::<IpAddr>(), allowed.parse::<IpAddr>()) {
        (Ok(host), Ok(allowed)) => host == allowed,
        (Err(_), Err(_)) => {
            let host = host.strip_suffix('.').unwrap_or(host);
            let allowed = allowed.strip_suffix('.').unwrap_or(allowed);
            host.eq_ignore_ascii_case(allowed) && is_dns_name(host)
        }
        _ => false,
    }
}

fn is_dns_name(host: &str) -> bool {
    host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}
