use std::fmt::{self, Display, Formatter};
use std::path::PathBuf;

use crate::{NetworkPolicy, SandboxManager, SandboxPolicy, SandboxType};

/// 进程的读取边界。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SandboxReadScope {
    /// 策略允许的宿主路径，具体范围由选择的后端确定。
    Policy,
    /// 宿主文件在隔离规则和系统权限允许时可读。
    HostExceptDenied,
    /// Landlock 只允许读取规则集放行的路径。
    LandlockAllowlist,
    Unrestricted,
    NoExecution,
}

/// 可呈现在诊断界面的沙箱边界。由策略生成时，后端及其可用性尚未确定。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SandboxSummary {
    pub policy: &'static str,
    pub backend: Option<SandboxType>,
    pub available: Option<bool>,
    pub degraded: bool,
    /// Stays visible for the lifetime of a Landlock manager for status surfaces.
    pub landlock_degradation_warning: Option<String>,
    /// The file tools enforce these paths even though child processes have no OS isolation.
    pub application_path_guards_only: bool,
    pub read_scope: SandboxReadScope,
    /// 受限策略的配置根。不含后端提供的私有临时目录。
    pub writable_roots: Vec<PathBuf>,
    pub read_only_subpaths: Vec<PathBuf>,
    /// 后端是否能在可写根内执行只读子路径规则。
    pub protects_read_only_subpaths: Option<bool>,
    pub unreadable_paths: Vec<PathBuf>,
    /// 后端不可用时没有可执行的网络策略。
    pub network: Option<NetworkPolicy>,
    pub managed_proxy_allowed_domains: Vec<String>,
    pub managed_proxy_denied_domains: Vec<String>,
    pub managed_proxy_preset_version: Option<u16>,
    pub private_temp: bool,
}

impl SandboxPolicy {
    /// 描述配置边界。由 manager 生成的摘要会包含所选后端。
    pub fn summary(&self) -> SandboxSummary {
        let proxy = self.managed_proxy();
        let read_scope = if self.requires_sandbox() {
            SandboxReadScope::Policy
        } else {
            SandboxReadScope::Unrestricted
        };
        SandboxSummary {
            policy: self.label(),
            backend: None,
            available: None,
            degraded: false,
            landlock_degradation_warning: None,
            application_path_guards_only: false,
            read_scope,
            writable_roots: self.writable_roots().to_vec(),
            read_only_subpaths: self.read_only_subpaths().to_vec(),
            protects_read_only_subpaths: None,
            unreadable_paths: self.unreadable_paths(),
            network: Some(self.network_policy()),
            managed_proxy_allowed_domains: proxy
                .map_or_else(Vec::new, |rules| rules.allowed_domains()),
            managed_proxy_denied_domains: proxy
                .map_or_else(Vec::new, |rules| rules.denied_domains()),
            managed_proxy_preset_version: proxy.map(|_| crate::proxy::PROXY_PRESET_VERSION),
            private_temp: false,
        }
    }
}

impl SandboxManager {
    /// 描述当前后端、降级状态及其可执行的边界。
    pub fn summary(&self) -> SandboxSummary {
        let mut summary = self.policy().summary();
        let backend = self.sandbox_type();
        let available = self.is_available();
        summary.backend = Some(backend);
        summary.available = Some(available);
        summary.degraded = self.degradation().is_some();
        if available && backend == SandboxType::LinuxLandlock {
            summary.landlock_degradation_warning = Some(match self.degradation() {
                Some(degradation) => degradation.message(),
                None => String::from(
                    "Landlock shares the host mount and PID namespaces and cannot enforce \
                     configured read-only subpaths inside writable roots.",
                ),
            });
        }
        summary.protects_read_only_subpaths = Some(self.enforces_read_only_subpaths());
        summary.private_temp = available && backend.is_sandboxed();
        summary.read_scope = match (available, backend) {
            (false, _) => {
                summary.network = None;
                SandboxReadScope::NoExecution
            }
            (true, SandboxType::None) => {
                summary.network = Some(NetworkPolicy::FullAccess);
                let files = self.policy().for_file_tools(self.cwd(), cfg!(windows));
                summary.application_path_guards_only =
                    files.requires_sandbox() || !summary.unreadable_paths.is_empty();
                summary.writable_roots = files.writable_roots().to_vec();
                summary.read_only_subpaths = files.read_only_subpaths().to_vec();
                summary.unreadable_paths = files.unreadable_paths();
                SandboxReadScope::Unrestricted
            }
            (true, SandboxType::LinuxLandlock) => SandboxReadScope::LandlockAllowlist,
            (true, _) => SandboxReadScope::HostExceptDenied,
        };
        summary
    }
}

impl Display for SandboxSummary {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let backend = match (self.available, self.backend) {
            (Some(false), _) => "unavailable (commands blocked)",
            (_, Some(backend)) => backend.as_str(),
            (_, None) => "not selected",
        };
        let degraded = if self.degraded { " (degraded)" } else { "" };
        writeln!(f, "Sandbox {} — backend {backend}{degraded}", self.policy)?;
        if let Some(warning) = &self.landlock_degradation_warning {
            writeln!(f, "Landlock warning — {warning}")?;
        }
        let (read, write) = match self.read_scope {
            SandboxReadScope::Policy => ("configured policy", "configured writable roots"),
            SandboxReadScope::HostExceptDenied => {
                ("host files subject to deny rules", "writable roots only")
            }
            SandboxReadScope::LandlockAllowlist => {
                ("Landlock path allowlist", "writable roots only")
            }
            SandboxReadScope::Unrestricted => ("unrestricted", "unrestricted"),
            SandboxReadScope::NoExecution => ("blocked", "blocked"),
        };
        writeln!(f, "Read — {read}")?;
        writeln!(f, "Write — {write}")?;
        if matches!(
            self.read_scope,
            SandboxReadScope::Policy
                | SandboxReadScope::HostExceptDenied
                | SandboxReadScope::LandlockAllowlist
        ) {
            write_paths(f, "Writable roots", &self.writable_roots)?;
            let protection = if self.protects_read_only_subpaths == Some(false) {
                "Configured read-only subpaths (backend cannot enforce)"
            } else {
                "Read-only subpaths"
            };
            write_paths(f, protection, &self.read_only_subpaths)?;
            write_paths(f, "Unreadable paths", &self.unreadable_paths)?;
            if self.read_scope == SandboxReadScope::LandlockAllowlist {
                writeln!(
                    f,
                    "Additional read restrictions — process metadata and credential filenames \
                     (.env, *.pem, *.key in the workspace and scanned home directories)"
                )?;
            }
        }
        if self.application_path_guards_only {
            writeln!(
                f,
                "File tool path guards — enabled (no subprocess isolation)"
            )?;
            write_paths(f, "File tool writable roots", &self.writable_roots)?;
            write_paths(f, "File tool read-only subpaths", &self.read_only_subpaths)?;
            write_paths(f, "File tool unreadable paths", &self.unreadable_paths)?;
        }
        match &self.network {
            Some(NetworkPolicy::Disabled) => writeln!(f, "Network — disabled")?,
            Some(NetworkPolicy::FullAccess) => writeln!(f, "Network — full access")?,
            Some(NetworkPolicy::ProxyOnly { endpoint, .. }) => {
                writeln!(f, "Network — managed proxy at {endpoint}")?;
            }
            None => writeln!(f, "Network — blocked")?,
        }
        if let Some(version) = self.managed_proxy_preset_version {
            writeln!(f, "Managed proxy preset version — {version}")?;
            for (label, domains) in [
                (
                    "Managed proxy allowed domains",
                    &self.managed_proxy_allowed_domains,
                ),
                (
                    "Managed proxy denied domains",
                    &self.managed_proxy_denied_domains,
                ),
            ] {
                if domains.is_empty() {
                    writeln!(f, "{label} — none")?;
                } else {
                    writeln!(f, "{label} — {}", domains.join(", "))?;
                }
            }
        }
        if self.private_temp {
            write!(f, "Temporary directory — private and writable")?;
        }
        Ok(())
    }
}

fn write_paths(f: &mut Formatter<'_>, label: &str, paths: &[PathBuf]) -> fmt::Result {
    write!(f, "{label} —")?;
    if paths.is_empty() {
        writeln!(f, " none")
    } else {
        for (index, path) in paths.iter().enumerate() {
            let separator = if index == 0 { " " } else { ", " };
            write!(f, "{separator}{path:?}")?;
        }
        writeln!(f)
    }
}
