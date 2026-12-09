//! Creates and validates session IDs and generates unique entry IDs within a session.

use super::SessionManagerError;

// ---------------------------------------------------------------------------
// ID 生成
// ---------------------------------------------------------------------------

/// `createSessionId()`：UUIDv7。
///
/// UUIDv7 带时间前缀，便于按创建时间粗略排序；生成失败（例如系统时间异常）时退回
/// `uuid` crate 的 v4 字符串，保证本函数不会失败。
///
/// TS: `session-manager.ts#createSessionId`
pub fn create_session_id() -> String {
    kiana_ai::utils::uuid::uuidv7(None).unwrap_or_else(|_| uuid::Uuid::new_v4().to_string())
}

/// `assertValidSessionId(id)`。
///
/// 校验规则等价于正则 `^[A-Za-z0-9](?:[A-Za-z0-9._-]*[A-Za-z0-9])?$`：非空、首尾必须是
/// ASCII 字母/数字、中间只允许字母/数字与 `-` `_` `.`。只允许 ASCII，所以非 ASCII 字符
/// （如 `é`）一律拒绝；失败返回 [`SessionManagerError::InvalidSessionId`]（文案是当前稳定
/// 契约，改动需同步测试）。
///
/// TS: `session-manager.ts#assertValidSessionId`
pub fn assert_valid_session_id(id: &str) -> Result<(), SessionManagerError> {
    fn is_alnum(c: char) -> bool {
        c.is_ascii_alphanumeric()
    }
    let chars: Vec<char> = id.chars().collect();
    let valid = !chars.is_empty()
        && is_alnum(chars[0])
        && is_alnum(chars[chars.len() - 1])
        && chars
            .iter()
            .all(|c| is_alnum(*c) || matches!(c, '-' | '_' | '.'));
    if valid {
        Ok(())
    } else {
        Err(SessionManagerError::InvalidSessionId)
    }
}

/// `generateId(byId)`：8 位小写十六进制，冲突时最多重试 100 次，最后回退完整 UUID。
///
/// TS: `session-manager.ts#generateId`
///
/// 实现：前 100 次取 v4 UUID 的前 8 个十六进制字符（`simple()` 为无连字符小写形式），
/// 被 `has` 判定冲突就重试；仍冲突时返回完整 UUID 字符串。
///
/// TS 的 `randomUUID().slice(0, 8)` 与本实现都不保证具体取值，只保证“8 位十六进制 +
/// 冲突重试 100 次 + 完整 UUID 兜底”的形状。
pub(super) fn generate_id(mut has: impl FnMut(&str) -> bool) -> String {
    for _ in 0..100 {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let short = id[..8].to_string();
        if !has(&short) {
            return short;
        }
    }
    uuid::Uuid::new_v4().to_string()
}
