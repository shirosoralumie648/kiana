//! Filesystem operations used by apply_patch and its injectable test backends.

use std::path::Path;

use async_trait::async_trait;

use crate::read::{ToolOperationError, read_file_bytes, write_file_bytes};

/// 文件元数据（`apply_patch` 只需要存在性/类型）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApplyPatchMetadata {
    /// 路径是否存在。
    pub exists: bool,
    /// 是否是普通文件（目录返回 false）。
    pub is_file: bool,
}

/// `apply_patch` 的文件操作抽象（测试可注入失败）。
// `async_trait` 展开的 Future 方法自带 `#[must_use]`，clippy 看不到宏内属性。
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait ApplyPatchOperations: Send + Sync {
    /// 读取原始字节。
    async fn read_file(&self, absolute_path: &Path) -> Result<Vec<u8>, ToolOperationError>;
    /// 写入原始字节。
    async fn write_file(
        &self,
        absolute_path: &Path,
        contents: &[u8],
    ) -> Result<(), ToolOperationError>;
    /// Optional native permissions for a move or rollback.
    async fn permissions(
        &self,
        _path: &Path,
    ) -> Result<Option<std::fs::Permissions>, ToolOperationError> {
        Ok(None)
    }
    async fn set_permissions(
        &self,
        _path: &Path,
        _permissions: std::fs::Permissions,
    ) -> Result<(), ToolOperationError> {
        Ok(())
    }
    /// Replace content and permissions together when supported. The error flag
    /// indicates whether rollback must restore the target after a failed call.
    async fn replace_file(
        &self,
        path: &Path,
        contents: &[u8],
        permissions: Option<std::fs::Permissions>,
    ) -> Result<(), (ToolOperationError, bool)> {
        self.write_file(path, contents)
            .await
            .map_err(|error| (error, true))?;
        if let Some(permissions) = permissions {
            self.set_permissions(path, permissions)
                .await
                .map_err(|error| (error, true))?;
        }
        Ok(())
    }
    /// 删除文件。
    async fn remove_file(&self, absolute_path: &Path) -> Result<(), ToolOperationError>;
    /// 递归创建目录。
    async fn create_dir_all(&self, absolute_path: &Path) -> Result<(), ToolOperationError>;
    /// 查询元数据；不存在返回 `exists=false`，其它 IO 错误原样返回。
    async fn metadata(
        &self,
        absolute_path: &Path,
    ) -> Result<ApplyPatchMetadata, ToolOperationError>;
}

/// 本地文件系统实现。
#[derive(Debug, Default, Clone, Copy)]
pub struct LocalApplyPatchOperations;

#[async_trait]
impl ApplyPatchOperations for LocalApplyPatchOperations {
    async fn read_file(&self, absolute_path: &Path) -> Result<Vec<u8>, ToolOperationError> {
        read_file_bytes(absolute_path).await
    }

    async fn write_file(
        &self,
        absolute_path: &Path,
        contents: &[u8],
    ) -> Result<(), ToolOperationError> {
        write_file_bytes(absolute_path, contents).await
    }

    async fn permissions(
        &self,
        path: &Path,
    ) -> Result<Option<std::fs::Permissions>, ToolOperationError> {
        tokio::fs::symlink_metadata(path)
            .await
            .map(|metadata| Some(metadata.permissions()))
            .map_err(|error| ToolOperationError::from_io("stat", path, error))
    }

    async fn replace_file(
        &self,
        path: &Path,
        contents: &[u8],
        permissions: Option<std::fs::Permissions>,
    ) -> Result<(), (ToolOperationError, bool)> {
        crate::atomic_write::write_atomic_with_permissions(path, contents, permissions).await
    }

    async fn remove_file(&self, absolute_path: &Path) -> Result<(), ToolOperationError> {
        crate::atomic_write::reject_terminal_link(absolute_path)?;
        tokio::fs::remove_file(absolute_path)
            .await
            .map_err(|error| ToolOperationError::from_io("unlink", absolute_path, error))
    }

    async fn create_dir_all(&self, absolute_path: &Path) -> Result<(), ToolOperationError> {
        tokio::fs::create_dir_all(absolute_path)
            .await
            .map_err(|error| ToolOperationError::from_io("mkdir", absolute_path, error))
    }

    async fn metadata(
        &self,
        absolute_path: &Path,
    ) -> Result<ApplyPatchMetadata, ToolOperationError> {
        match tokio::fs::symlink_metadata(absolute_path).await {
            Ok(metadata) => Ok(ApplyPatchMetadata {
                exists: true,
                is_file: metadata.is_file(),
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(ApplyPatchMetadata {
                exists: false,
                is_file: false,
            }),
            Err(error) => Err(ToolOperationError::from_io("stat", absolute_path, error)),
        }
    }
}
