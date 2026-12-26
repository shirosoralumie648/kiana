//! 沙箱策略。

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use crate::execution_policy::{SandboxDecision, SandboxDenial};
use crate::network_policy::NetworkPolicy;
use crate::proxy::ManagedProxyConfig;

#[path = "unreadable.rs"]
pub(crate) mod unreadable;
use unreadable::PathSource;

/// 一条命令被允许看到/写入的世界。
///
/// 文件系统有三种基础模式。敏感路径和细粒度网络选项可叠加到受限模式上，审批和
/// per-tool 规则由上层负责。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SandboxPolicy {
    /// 整个文件系统只读。
    ///
    /// 后端会提供私有可写临时目录，受限策略不因此授予宿主临时目录的写入权限。
    ReadOnly {
        /// 是否保留宿主网络命名空间。
        network_access: bool,
    },
    /// 整个文件系统只读，但列出的根目录可写；可写的根目录内还能再指定只读子路径
    /// （默认 `.git` / `.kiana`）。
    WorkspaceWrite {
        /// 可写根目录。
        writable_roots: Vec<PathBuf>,
        /// 即使位于可写根目录内也保持只读的子路径。
        ///
        /// bubblewrap 用后置 `--ro-bind` 施加；Landlock 的 path-beneath 规则只有加法，
        /// 无法表达这种减法，因此 Landlock 回退不保证该字段生效。
        read_only_subpaths: Vec<PathBuf>,
        /// 是否保留宿主网络命名空间。
        network_access: bool,
    },
    /// 不做任何隔离。
    DangerFullAccess,
    /// 在原有文件系统策略上追加敏感路径或细粒度网络配置。
    Configured(Box<ConfiguredSandboxPolicy>),
}

/// 通过 [`SandboxPolicy`] 的 builder 添加的配置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfiguredSandboxPolicy {
    base: SandboxPolicy,
    unreadable_paths: Vec<PathBuf>,
    inherited_ambient_paths: Vec<PathBuf>,
    /// 显式允许沙箱读取的宿主路径，例如超大 stdin 的临时文件。
    ///
    /// 只影响子进程沙箱的挂载/读取规则，不改变文件工具的权限判断。
    readable_paths: Vec<PathBuf>,
    network_policy: Option<NetworkPolicy>,
    managed_proxy: Option<ManagedProxyConfig>,
    git_worktree_writes: bool,
}

/// 可写根目录下默认保持只读的目录名。
///
/// `.git` 防止模型改写历史/钩子；`.kiana` 是 Kiana 自己的会话与本地产物目录。
/// 与 Codex 的 `.git` / `.agents` / `.codex` 对应，但用 Kiana 自己的目录名。
pub const DEFAULT_PROTECTED_SUBDIR_NAMES: [&str; 2] = [".git", ".kiana"];

impl SandboxPolicy {
    /// 只读、无网络。
    pub fn read_only() -> Self {
        Self::ReadOnly {
            network_access: false,
        }
    }

    /// 只读、保留网络。
    pub fn read_only_with_network() -> Self {
        Self::ReadOnly {
            network_access: true,
        }
    }

    /// 单根 workspace-write：`root` 可写，默认保护 `.git` / `.kiana`，无网络。
    pub fn workspace_write(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let read_only_subpaths = default_protected_subpaths(&root);
        Self::WorkspaceWrite {
            writable_roots: vec![root],
            read_only_subpaths,
            network_access: false,
        }
    }

    /// 多根 workspace-write；每个根下默认保护 `.git` / `.kiana`。
    pub fn workspace_write_with_roots(roots: Vec<PathBuf>) -> Self {
        let mut read_only_subpaths = Vec::new();
        for root in &roots {
            read_only_subpaths.extend(default_protected_subpaths(root));
        }
        Self::WorkspaceWrite {
            writable_roots: roots,
            read_only_subpaths,
            network_access: false,
        }
    }

    /// 完全放行。
    pub fn danger_full_access() -> Self {
        Self::DangerFullAccess
    }

    /// 是否需要隔离。
    pub fn requires_sandbox(&self) -> bool {
        !matches!(self.base_policy(), Self::DangerFullAccess)
    }

    /// 是否允许子进程直接访问网络。
    pub fn network_access(&self) -> bool {
        matches!(self.network_policy(), NetworkPolicy::FullAccess)
    }

    /// 当前网络策略。
    pub fn network_policy(&self) -> NetworkPolicy {
        match self {
            Self::ReadOnly { network_access } | Self::WorkspaceWrite { network_access, .. } => {
                if *network_access {
                    NetworkPolicy::FullAccess
                } else {
                    NetworkPolicy::Disabled
                }
            }
            Self::DangerFullAccess => NetworkPolicy::FullAccess,
            Self::Configured(settings) => settings
                .network_policy
                .clone()
                .unwrap_or_else(|| settings.base.network_policy()),
        }
    }

    /// 可写根目录；`ReadOnly` 与 `DangerFullAccess` 为空。
    pub fn writable_roots(&self) -> &[PathBuf] {
        match self.base_policy() {
            Self::WorkspaceWrite { writable_roots, .. } => writable_roots,
            _ => &[],
        }
    }

    /// 可写根目录内保持只读的子路径。
    pub fn read_only_subpaths(&self) -> &[PathBuf] {
        match self.base_policy() {
            Self::WorkspaceWrite {
                read_only_subpaths, ..
            } => read_only_subpaths,
            _ => &[],
        }
    }

    /// 修改网络开关；`DangerFullAccess` 保持不变。
    pub fn with_network_access(mut self, enabled: bool) -> Self {
        match &mut self {
            Self::ReadOnly { network_access } | Self::WorkspaceWrite { network_access, .. } => {
                *network_access = enabled
            }
            Self::DangerFullAccess => {}
            Self::Configured(settings) => {
                settings.managed_proxy = None;
                settings.network_policy = Some(if enabled {
                    NetworkPolicy::FullAccess
                } else {
                    NetworkPolicy::Disabled
                });
            }
        }
        self
    }

    /// 修改网络策略；`DangerFullAccess` 保持不变。
    pub fn with_network_policy(self, policy: NetworkPolicy) -> Self {
        match policy {
            NetworkPolicy::Disabled => self.with_network_access(false),
            NetworkPolicy::FullAccess => self.with_network_access(true),
            policy if self.requires_sandbox() => self.configure(|settings| {
                settings.network_policy = Some(policy);
                settings.managed_proxy = None;
            }),
            _ => self,
        }
    }

    /// Require an OS-isolated loopback listener backed by this host policy.
    pub fn with_managed_proxy(self, config: ManagedProxyConfig) -> Self {
        if !self.requires_sandbox() {
            return self;
        }
        let network = match self.network_policy() {
            network @ NetworkPolicy::ProxyOnly { .. } => network,
            _ => NetworkPolicy::ProxyOnly {
                endpoint: std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 18423)),
                host_addresses: Vec::new(),
            },
        };
        self.configure(|settings| {
            settings.network_policy = Some(network);
            settings.managed_proxy = Some(config);
        })
    }

    /// The managed proxy rules, when requested by this policy.
    pub fn managed_proxy(&self) -> Option<&ManagedProxyConfig> {
        match self {
            Self::Configured(settings) => settings.managed_proxy.as_ref(),
            _ => None,
        }
    }

    /// Allow scoped writes to validated local Git worktree metadata.
    pub fn with_git_worktree_writes(self) -> Self {
        self.configure(|settings| settings.git_worktree_writes = true)
    }

    pub(crate) fn git_worktree_writes(&self) -> bool {
        matches!(self, Self::Configured(settings) if settings.git_worktree_writes)
    }

    /// 生效的敏感路径，同时包含内置凭证保护和调用方追加的路径。
    pub fn unreadable_paths(&self) -> Vec<PathBuf> {
        let mut paths = self.ambient_unreadable_paths();
        paths.extend(self.explicit_unreadable_paths().iter().cloned());
        paths.into_iter().collect()
    }

    fn ambient_unreadable_paths(&self) -> BTreeSet<PathBuf> {
        let mut paths = if self.requires_sandbox() {
            unreadable::default_unreadable_paths()
        } else {
            BTreeSet::new()
        };
        paths.extend(self.inherited_ambient_paths().iter().cloned());
        paths
    }

    fn explicit_unreadable_paths(&self) -> &[PathBuf] {
        match self {
            Self::Configured(settings) => &settings.unreadable_paths,
            _ => &[],
        }
    }

    fn inherited_ambient_paths(&self) -> &[PathBuf] {
        match self {
            Self::Configured(settings) => &settings.inherited_ambient_paths,
            _ => &[],
        }
    }

    /// 显式允许沙箱读取的宿主路径；`DangerFullAccess` 保持不变。
    ///
    /// 与可写根/只读子路径不同，这些路径不会让宿主临时目录整体可见：
    /// bubblewrap 在私有 `/tmp` 之后逐个 `--ro-bind`，Seatbelt 只把它们加入
    /// 宿主 scratch 读取拒绝的例外。敏感路径仍然优先于这里的读取授权。
    pub fn with_readable_paths(self, paths: Vec<PathBuf>) -> Self {
        if paths.is_empty() || !self.requires_sandbox() {
            return self;
        }
        self.configure(|settings| {
            for path in paths {
                if !settings.readable_paths.contains(&path) {
                    settings.readable_paths.push(path);
                }
            }
        })
    }

    /// 显式允许沙箱读取的宿主路径。
    pub fn readable_paths(&self) -> &[PathBuf] {
        match self {
            Self::Configured(settings) => &settings.readable_paths,
            _ => &[],
        }
    }

    /// 追加敏感路径；相对路径以执行策略的工作目录为基准。
    pub fn with_unreadable_paths(self, paths: Vec<PathBuf>) -> Self {
        if paths.is_empty() {
            return self;
        }
        self.configure(|settings| settings.unreadable_paths.extend(paths))
    }

    /// Protect the active agent directory's credentials whenever OS isolation is requested.
    pub fn with_agent_credentials_unreadable(self, agent_dir: &Path) -> Self {
        if !self.requires_sandbox() {
            return self;
        }
        self.with_unreadable_paths(vec![agent_dir.join("auth.json"), agent_dir.join("keys")])
    }

    /// Inherit denied paths and add their mapped equivalents in a scoped workspace.
    pub fn with_inherited_unreadable_paths(
        self,
        parent: &Self,
        mut remap: impl FnMut(&Path) -> Vec<PathBuf>,
    ) -> Self {
        let parent_ambient = parent.ambient_unreadable_paths();
        let mut ambient: BTreeSet<_> = parent_ambient
            .iter()
            .flat_map(|path| remap(path))
            .chain(parent.inherited_ambient_paths().iter().cloned())
            .collect();
        if !self.requires_sandbox() {
            ambient.extend(parent_ambient);
        }
        let inherited = parent.explicit_unreadable_paths();
        let explicit: BTreeSet<_> = inherited
            .iter()
            .flat_map(|path| remap(path))
            .chain(inherited.iter().cloned())
            .collect();
        if ambient.is_empty() && explicit.is_empty() {
            return self;
        }
        self.configure(|settings| {
            settings.inherited_ambient_paths.extend(ambient);
            settings.unreadable_paths.extend(explicit);
        })
    }

    // The native Windows CLI can request DangerFullAccess to disable the OS
    // backend. Keep its file tools within the workspace and retain explicit
    // denyRead paths while leaving process launch under the original policy.
    pub(crate) fn for_file_tools(&self, cwd: &Path, native_windows: bool) -> Cow<'_, Self> {
        if native_windows && !self.requires_sandbox() {
            Cow::Owned(
                Self::workspace_write(cwd).with_inherited_unreadable_paths(self, |_| Vec::new()),
            )
        } else {
            Cow::Borrowed(self)
        }
    }

    pub(crate) fn unreadable_path_variants(&self, cwd: &Path) -> io::Result<Vec<PathBuf>> {
        Ok(self
            .unreadable_path_variants_by_source(cwd)?
            .into_keys()
            .collect())
    }

    pub(crate) fn unreadable_path_variants_by_source(
        &self,
        cwd: &Path,
    ) -> io::Result<BTreeMap<PathBuf, PathSource>> {
        let ambient =
            unreadable::path_variants(self.ambient_unreadable_paths(), cwd, PathSource::Ambient)?;
        let explicit = unreadable::path_variants(
            self.explicit_unreadable_paths().iter().cloned(),
            cwd,
            PathSource::Explicit,
        )?;
        let mut variants: BTreeMap<_, _> = ambient
            .into_iter()
            .map(|path| (path, PathSource::Ambient))
            .collect();
        variants.extend(
            explicit
                .into_iter()
                .map(|path| (path, PathSource::Explicit)),
        );
        Ok(variants)
    }

    pub(crate) fn anchor_unreadable_paths(&mut self, cwd: &Path) -> io::Result<()> {
        if let Self::Configured(settings) = self {
            for path in settings
                .unreadable_paths
                .iter_mut()
                .chain(&mut settings.inherited_ambient_paths)
                .chain(&mut settings.readable_paths)
                .filter(|path| path.is_relative())
            {
                *path = std::path::absolute(cwd.join(&*path))?;
            }
        }
        Ok(())
    }

    pub(crate) fn check_read_paths(
        &self,
        cwd: &Path,
        paths: &[PathBuf],
    ) -> Result<(), SandboxDenial> {
        if paths.is_empty() {
            return Ok(());
        }
        let protect_credential_filenames = self.requires_sandbox();
        if !protect_credential_filenames
            && self.explicit_unreadable_paths().is_empty()
            && self.inherited_ambient_paths().is_empty()
        {
            return Ok(());
        }
        unreadable::check_read_paths(self, cwd, paths, protect_credential_filenames)
    }

    pub(crate) fn resolve_read(&self, cwd: &Path, paths: &[PathBuf]) -> SandboxDecision {
        match self.check_read_paths(cwd, paths) {
            Ok(()) => SandboxDecision::Allow(self.clone()),
            Err(denial) => SandboxDecision::Deny(denial),
        }
    }

    pub(crate) fn add_writable_roots(&mut self, roots: Vec<PathBuf>) {
        if let Self::WorkspaceWrite {
            writable_roots,
            read_only_subpaths,
            ..
        } = self.base_policy_mut()
        {
            for root in roots {
                if !writable_roots.contains(&root) {
                    read_only_subpaths.extend(default_protected_subpaths(&root));
                    writable_roots.push(root);
                }
            }
        }
    }

    fn configure(self, edit: impl FnOnce(&mut ConfiguredSandboxPolicy)) -> Self {
        let mut settings = match self {
            Self::Configured(settings) => settings,
            base => Box::new(ConfiguredSandboxPolicy {
                base,
                unreadable_paths: Vec::new(),
                inherited_ambient_paths: Vec::new(),
                readable_paths: Vec::new(),
                network_policy: None,
                managed_proxy: None,
                git_worktree_writes: false,
            }),
        };
        edit(&mut settings);
        Self::Configured(settings)
    }

    pub(crate) fn base_policy(&self) -> &Self {
        match self {
            Self::Configured(settings) => &settings.base,
            _ => self,
        }
    }

    pub(crate) fn base_policy_mut(&mut self) -> &mut Self {
        match self {
            Self::Configured(settings) => &mut settings.base,
            policy => policy,
        }
    }

    /// 替换只读子路径；非 `WorkspaceWrite` 保持不变。
    pub fn with_read_only_subpaths(mut self, paths: Vec<PathBuf>) -> Self {
        if let Self::WorkspaceWrite {
            read_only_subpaths, ..
        } = self.base_policy_mut()
        {
            *read_only_subpaths = paths;
        }
        self
    }

    /// 诊断用稳定名称。
    pub fn label(&self) -> &'static str {
        match self {
            Self::ReadOnly { .. } => "read-only",
            Self::WorkspaceWrite { .. } => "workspace-write",
            Self::DangerFullAccess => "danger-full-access",
            Self::Configured(settings) => settings.base.label(),
        }
    }
}

/// 某个根目录下「默认保护」的子路径。
///
/// 返回路径本身，不判断是否存在：bubblewrap 在每次 `spawn` 构造参数时检查，
/// 这样构造 manager 之后才创建的 `.git` 也能被保护。Landlock 不支持减法规则，
/// 不会使用这个列表。
pub fn default_protected_subpaths(root: &std::path::Path) -> Vec<PathBuf> {
    DEFAULT_PROTECTED_SUBDIR_NAMES
        .iter()
        .map(|name| root.join(name))
        .collect()
}
