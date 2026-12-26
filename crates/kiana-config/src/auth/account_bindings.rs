//! 账号绑定文档的持久化存储（#578）。
//!
//! 只保存账号元数据、默认账号与作用域绑定，不保存任何原始密钥。文件与 `auth.json`
//! 复用同一套文件锁与 0600 权限语义，更新时在锁内完成读改写。

use kiana_ai::auth::account_binding::AccountBookDocument;
use kiana_ai::auth::types::AuthError;
use kiana_core::config::get_agent_dir;

use super::storage::{FileAuthStorageBackend, LockResult};

/// 账号绑定文件名。
pub const ACCOUNT_BINDINGS_FILE_NAME: &str = "account-bindings.json";

/// 默认账号绑定文件路径：`<agentDir>/account-bindings.json`。
pub fn default_account_bindings_path() -> String {
    get_agent_dir()
        .join(ACCOUNT_BINDINGS_FILE_NAME)
        .to_string_lossy()
        .into_owned()
}

/// 账号绑定持久化存储。
#[derive(Debug, Clone)]
pub struct AccountBindingsStore {
    backend: FileAuthStorageBackend,
}

impl AccountBindingsStore {
    /// 指定路径构造存储（第一次读写时创建父目录与文件）。
    pub fn new(path: impl AsRef<str>) -> Self {
        Self {
            backend: FileAuthStorageBackend::for_credentials(path.as_ref()),
        }
    }

    /// 使用默认路径构造存储。
    pub fn default_path() -> Self {
        Self::new(default_account_bindings_path())
    }

    /// 规范化后的文件路径。
    pub fn path(&self) -> &str {
        self.backend.path()
    }

    /// 读取账号绑定文档；文件不存在、为空或为 `{}` 时返回空文档。
    pub fn load(&self) -> Result<AccountBookDocument, AuthError> {
        self.backend.with_lock(|current| {
            let document = parse_document(current)?;
            Ok(LockResult::new(document))
        })
    }

    /// 校验后整份写入账号绑定文档。
    pub fn save(&self, document: &AccountBookDocument) -> Result<(), AuthError> {
        document.validate().map_err(AuthError::from)?;
        let next = document.to_json_string();
        self.backend
            .with_lock(|_current| Ok(LockResult::with_next((), next.clone())))?;
        Ok(())
    }

    /// 在文件锁内读取、修改并校验后写回。
    pub fn update<F>(&self, f: F) -> Result<AccountBookDocument, AuthError>
    where
        F: FnOnce(&mut AccountBookDocument) -> Result<(), AuthError>,
    {
        self.backend.with_lock(|current| {
            let mut document = parse_document(current)?;
            f(&mut document)?;
            document.validate().map_err(AuthError::from)?;
            let next = document.to_json_string();
            Ok(LockResult::with_next(document, next))
        })
    }
}

fn parse_document(current: Option<&str>) -> Result<AccountBookDocument, AuthError> {
    let Some(text) = current else {
        return Ok(AccountBookDocument::default());
    };
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return Ok(AccountBookDocument::default());
    }
    AccountBookDocument::from_json_str(text).map_err(AuthError::from)
}
