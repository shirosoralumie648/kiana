//! 【云端 / 远控纯契约】出站 WSS 连接上的远控帧及目标设备的本地策略天花板，与本地子进程 [`crate::KianaClient`] 零耦合。
//!
//! 宿主验证连接对端的设备身份，并在派发任务之前应用本地天花板、工具权限和沙箱策略。

use std::{
    collections::BTreeSet,
    path::{Component, Path, PathBuf, Prefix},
};

use thiserror::Error;

pub use kiana_protocol::mesh_sync::{
    MAX_MESH_FRAME_BYTES,
    peer::{
        E2eeAlgorithm, E2eeEnvelope, MeshFrame, MeshPermission, MeshProtocolError, MeshTaskStatus,
        RemoteTaskAccess,
    },
};

/// 由目标设备根据可信本地设置创建的权限上限。默认拒绝全部权限、路径和写工具。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalPolicyCeiling {
    permissions: BTreeSet<MeshPermission>,
    workspace_roots: BTreeSet<PathBuf>,
    write_tools: BTreeSet<String>,
}

/// Invalid local workspace root in a mesh access policy.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MeshPolicyError {
    /// `LocalPolicyCeiling::new` 遇到不是规范本地绝对路径的工作区根目录。
    #[error("invalid resolved local workspace root: {0:?}")]
    InvalidWorkspaceRoot(PathBuf),
}

/// 远程权限申请与目标设备本地上限的交集。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EffectiveTaskAccess {
    permissions: BTreeSet<MeshPermission>,
    workspace_roots: BTreeSet<PathBuf>,
    write_tools: BTreeSet<String>,
}

impl LocalPolicyCeiling {
    /// 根据目标设备的工作区根目录创建策略。调用方须解析符号链接，提供规范的本地绝对路径。
    pub fn new(
        permissions: impl IntoIterator<Item = MeshPermission>,
        workspace_roots: impl IntoIterator<Item = PathBuf>,
        write_tools: impl IntoIterator<Item = String>,
    ) -> Result<Self, MeshPolicyError> {
        let workspace_roots: BTreeSet<_> = workspace_roots.into_iter().collect();
        if let Some(path) = workspace_roots.iter().find(|path| !is_resolved_path(path)) {
            return Err(MeshPolicyError::InvalidWorkspaceRoot(path.clone()));
        }
        Ok(Self {
            permissions: permissions.into_iter().collect(),
            workspace_roots,
            write_tools: write_tools
                .into_iter()
                .filter(|tool| !tool.is_empty())
                .collect(),
        })
    }

    /// 将请求裁剪到本地允许的权限、工作区根目录和写工具。
    ///
    /// `resolve_on_device` 由目标设备提供，须解析工作区路径及其符号链接。无法解析时拒绝该路径。
    /// Windows 网络路径和有歧义的路径组件会在解析前被拒绝。解析产生的 I/O 仍须遵守本机策略。
    /// 请求上级目录时，授权范围收窄到其中允许的本地根目录。按规范路径的组件比较，区分大小写。
    pub fn clamp(
        &self,
        requested: &RemoteTaskAccess,
        mut resolve_on_device: impl FnMut(&str) -> Option<PathBuf>,
    ) -> EffectiveTaskAccess {
        use MeshPermission::{Execute, ReadWorkspace, WriteWorkspace};

        let mut permissions: BTreeSet<_> = self
            .permissions
            .intersection(&requested.permissions)
            .copied()
            .collect();
        let mut write_tools: BTreeSet<_> = self
            .write_tools
            .intersection(&requested.write_tools)
            .filter(|_| permissions.contains(&WriteWorkspace))
            .cloned()
            .collect();
        if write_tools.is_empty() {
            permissions.remove(&WriteWorkspace);
        }

        let mut workspace_roots = BTreeSet::new();
        let path_permissions = [ReadWorkspace, WriteWorkspace, Execute];
        if !self.workspace_roots.is_empty()
            && path_permissions
                .iter()
                .any(|permission| permissions.contains(permission))
        {
            let resolved = requested
                .workspace_paths
                .iter()
                .filter(|path| is_local_request_path(path))
                .filter_map(|path| resolve_on_device(path))
                .filter(|path| is_resolved_path(path));
            for root in resolved {
                for local_root in &self.workspace_roots {
                    if root.starts_with(local_root) {
                        workspace_roots.insert(root.clone());
                    } else if local_root.starts_with(&root) {
                        workspace_roots.insert(local_root.clone());
                    }
                }
            }
        }
        if workspace_roots.is_empty() {
            for permission in path_permissions {
                permissions.remove(&permission);
            }
            write_tools.clear();
        }

        EffectiveTaskAccess {
            permissions,
            workspace_roots,
            write_tools,
        }
    }
}

impl EffectiveTaskAccess {
    /// Returns the permissions granted within the target device’s ceiling.
    pub fn permissions(&self) -> &BTreeSet<MeshPermission> {
        &self.permissions
    }

    /// Returns the workspace roots eligible for remote access.
    pub fn workspace_roots(&self) -> &BTreeSet<PathBuf> {
        &self.workspace_roots
    }

    /// Returns the tool names eligible for remote write requests.
    pub fn write_tools(&self) -> &BTreeSet<String> {
        &self.write_tools
    }

    /// 检查目标设备解析后的实际读取路径，包括符号链接指向的路径。
    pub fn allows_read(&self, resolved_path: &Path) -> bool {
        self.permissions.contains(&MeshPermission::ReadWorkspace) && self.contains(resolved_path)
    }

    /// 检查每个实际写入目标及本地识别的工具名称。调用方须保证实际 I/O 使用已校验的目标，
    /// 包括创建文件时的目标。
    pub fn allows_write(&self, resolved_path: &Path, tool: &str) -> bool {
        self.permissions.contains(&MeshPermission::WriteWorkspace)
            && self.write_tools.contains(tool)
            && self.contains(resolved_path)
    }

    /// 检查命令解析后的工作目录。目标设备的执行沙箱仍须用本地授权约束命令及其子进程。
    pub fn allows_execute(&self, resolved_cwd: &Path) -> bool {
        self.permissions.contains(&MeshPermission::Execute) && self.contains(resolved_cwd)
    }

    fn contains(&self, resolved_path: &Path) -> bool {
        is_resolved_path(resolved_path)
            && self
                .workspace_roots
                .iter()
                .any(|root| resolved_path.starts_with(root))
    }
}

fn is_resolved_path(path: &Path) -> bool {
    path.is_absolute()
        && !path.as_os_str().as_encoded_bytes().contains(&0)
        && (!cfg!(windows) || is_local_windows_path(path))
        && !path
            .components()
            .any(|component| matches!(component, Component::CurDir | Component::ParentDir))
}

fn is_local_request_path(path: &str) -> bool {
    !path.is_empty()
        && !path.as_bytes().contains(&0)
        && (!cfg!(windows) || is_local_windows_path(Path::new(path)))
}

fn is_local_windows_path(path: &Path) -> bool {
    let mut components = path.components().peekable();
    let local_disk = matches!(components.peek(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        && path.is_absolute();
    let raw = path.as_os_str().as_encoded_bytes();
    if matches!(raw.get(..2), Some([b'\\' | b'/', b'\\' | b'/'])) && !local_disk {
        return false;
    }
    // Windows path iteration collapses standalone `.` components.
    if raw
        .split(|byte| matches!(byte, b'\\' | b'/'))
        .any(|part| matches!(part.last(), Some(b'.' | b' ')))
    {
        return false;
    }
    components.all(|component| match component {
        Component::Prefix(_) => local_disk,
        Component::Normal(name) => !name
            .as_encoded_bytes()
            .iter()
            .any(|byte| matches!(byte, b':' | b'/' | b'\\')),
        _ => true,
    })
}

/// 记录特定对端、密钥及通信方向的最高已认证序号。重连沿用密钥时须保留状态，
/// 协商新密钥后使用新的状态。
#[derive(Debug, Default)]
pub struct E2eeReplayWindow {
    last_accepted: Option<u64>,
}

impl E2eeReplayWindow {
    /// Returns the most recent accepted sequence number, if any.
    pub fn last_accepted(&self) -> Option<u64> {
        self.last_accepted
    }

    /// 在认证前预检信封和序号，保留当前防重放状态。
    pub fn check(&self, envelope: &E2eeEnvelope) -> Result<(), MeshProtocolError> {
        envelope.validate()?;
        let received = envelope.aad_seq;
        if let Some(last_accepted) = self.last_accepted
            && received <= last_accepted
        {
            return Err(MeshProtocolError::Replay {
                received,
                last_accepted,
            });
        }
        Ok(())
    }

    /// 调用方验证 AEAD 标签后、交付明文前推进序号。
    pub fn accept_authenticated(
        &mut self,
        envelope: &E2eeEnvelope,
    ) -> Result<(), MeshProtocolError> {
        self.check(envelope)?;
        self.last_accepted = Some(envelope.aad_seq);
        Ok(())
    }
}
