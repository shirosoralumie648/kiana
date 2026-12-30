//! Upgrades older session entry formats to the current JSONL version.

use super::entry::normalize_role_to_custom;
use super::entry_ids::generate_id;
#[cfg(not(target_arch = "wasm32"))]
use super::js::js_version_number;
#[cfg(not(target_arch = "wasm32"))]
use super::stored_entry::StoredFileEntry;
use super::{CURRENT_SESSION_VERSION, FileEntry, SessionEntry};

// ---------------------------------------------------------------------------
// 迁移
// ---------------------------------------------------------------------------

/// v1 → v2：添加 id/parentId 树结构（原地修改）。
///
/// 对每个 `FileEntry::Entry` 的非 header 条目：生成新 id、把上一条目的 id 作为 parentId
/// （第一条为 `None`，序列化为 `"parentId":null`）、把 header 的 `version` 改成 2。
/// `FileEntry::Raw`（`JSON.parse` 得到的非对象真值）无法附加字段：它的 `set_id` /
/// `set_parent_id` 是 no-op，不会写入 id/parentId；但 `prev_id` 仍会前进，后续条目可能
/// 指向一个根本没有落盘的 id（TS 直接对原始值赋 `entry.id`/`entry.parentId`，Rust 无法
/// 在非对象值上附加字段，这是一处能力差异）。compaction 条目额外把
/// v1 的 `firstKeptEntryIndex` 换成目标条目的 id 并删除旧键；索引必须是有限的非负整数
/// 且目标不是 header，否则只删除旧键、不设置 `firstKeptEntryId`。
///
/// 注意源码的行为：`ids` 集合从不插入新 id，因此冲突检测退化为「永不冲突」；这里照抄
/// （TS 的 `generateId(ids)` 同样传入空集合）。
fn migrate_v1_to_v2(entries: &mut [FileEntry]) {
    let mut prev_id: Option<String> = None;
    let len = entries.len();
    for index in 0..len {
        if entries[index].kind() == "session" {
            entries[index].set_version(2.0);
            continue;
        }
        // `generateId(ids)`：ids 恒为空集合。
        let id = generate_id(|_| false);
        entries[index].set_id(id.clone());
        entries[index].set_parent_id(prev_id.clone());

        if entries[index].kind() == "compaction" {
            // TS 只把 number 类型的索引当作可转换值；`entries[index]` 可能是 header，
            // 所以要再过滤目标类型。
            let target_id = match &entries[index] {
                FileEntry::Entry(SessionEntry::Compaction(compaction)) => compaction
                    .first_kept_entry_index
                    .filter(|value| value.is_finite() && value.fract() == 0.0 && *value >= 0.0)
                    .map(|value| value as usize)
                    .and_then(|target| entries.get(target))
                    .filter(|target| target.kind() != "session")
                    .map(|target| target.id().to_string()),
                _ => None,
            };
            entries[index].convert_first_kept_entry_index(target_id);
        }
        prev_id = Some(id);
    }
}

/// v2 → v3：把 `hookMessage` role 重命名为 `custom`（原地修改）。
///
/// 只处理 message 条目且消息 `role == "hookMessage"`；header 的 `version` 改为 3。其它
/// 条目原样保留（包括未知类型与 keep 原始对象的条目——`StoredFileEntry` 版本会同步改
/// `raw`，见 `migrate_stored_v2_to_v3`）。
fn migrate_v2_to_v3(entries: &mut [FileEntry]) {
    for entry in entries.iter_mut() {
        if entry.kind() == "session" {
            entry.set_version(3.0);
            continue;
        }
        if let FileEntry::Entry(SessionEntry::Message(message_entry)) = entry
            && message_entry.message.role() == "hookMessage"
        {
            normalize_role_to_custom(&mut message_entry.message);
        }
    }
}

/// 运行所有必要迁移；有迁移时返回 true。
///
/// 版本取“第一个 `type == "session"` 的条目”的 `version`，缺省按 1 处理（v1 文件没有
/// 该字段）。`NaN`（无法转换的值）与任何数比较都为 false，因此不会触发任何迁移，但仍
/// 返回 true——“有迁移，条目需要写回”。本函数唯一调用方 `migrate_session_entries` 是只读
/// 内存操作；真正据此重写文件的是 `load_entries` 里的 `migrate_stored_to_current_version`。
fn migrate_to_current_version(entries: &mut [FileEntry]) -> bool {
    let version = entries
        .iter()
        .find(|entry| entry.kind() == "session")
        .and_then(FileEntry::version)
        .unwrap_or(1.0);
    if version >= CURRENT_SESSION_VERSION {
        return false;
    }
    if version < 2.0 {
        migrate_v1_to_v2(entries);
    }
    if version < 3.0 {
        migrate_v2_to_v3(entries);
    }
    if version < 4.0 {
        // Historical usage has no cache-read evidence. Leave every entry intact;
        // absent evidence is deliberately interpreted as unknown.
        for entry in entries.iter_mut().filter(|entry| entry.kind() == "session") {
            entry.set_version(4.0);
        }
    }
    true
}

/// 供测试导出：就地迁移条目。
///
/// 只修改传入切片，不读写文件；版本已 >= 4 时不做任何事。header 缺失时按 v1 处理，
/// 会为 `FileEntry::Entry` 的非 header 条目补 id/parentId；`FileEntry::Raw` 无法附加字段
/// （`set_id`/`set_parent_id` 是 no-op），不会被补上——调用方应保证输入确实是按文件顺序
/// 排列的条目。
///
/// TS: `session-manager.ts#migrateSessionEntries`
pub fn migrate_session_entries(entries: &mut [FileEntry]) {
    migrate_to_current_version(entries);
}

/// v1 → v2（保留原始对象版本）：修改同时作用于原始对象与 typed 视图。
///
/// 逻辑与 [`migrate_v1_to_v2`] 相同；差别是 compaction 的 `firstKeptEntryIndex` 优先从
/// `raw` 读取（TS 直接看 `JSON.parse` 结果），并且改 id/parentId/version 时同步更新 `raw`，
/// 保证之后 `rewrite_file` 逐字回放的是迁移后的对象而不是旧内容。
#[cfg(not(target_arch = "wasm32"))]
fn migrate_stored_v1_to_v2(entries: &mut [StoredFileEntry]) {
    let mut prev_id: Option<String> = None;
    let len = entries.len();
    for index in 0..len {
        if entries[index].kind() == "session" {
            entries[index].set_version(2.0);
            continue;
        }
        // `generateId(ids)`：ids 恒为空集合。
        let id = generate_id(|_| false);
        entries[index].set_id(id.clone());
        entries[index].set_parent_id(prev_id.clone());

        if entries[index].kind() == "compaction" {
            let target_id = entries[index]
                .first_kept_entry_index()
                .filter(|value| value.is_finite() && value.fract() == 0.0 && *value >= 0.0)
                .map(|value| value as usize)
                .and_then(|target| entries.get(target))
                .filter(|target| target.kind() != "session")
                .and_then(StoredFileEntry::id_option)
                .map(str::to_string);
            entries[index].convert_first_kept_entry_index(target_id);
        }
        prev_id = Some(id);
    }
}

/// v2 → v3（保留原始对象版本）。
///
/// `migrate_hook_message_role` 同时改 `raw.message.role` 与 typed 消息，二者必须一致，
/// 否则投影（走 typed）与重写（走 raw）会看到不同的 role。
#[cfg(not(target_arch = "wasm32"))]
fn migrate_stored_v2_to_v3(entries: &mut [StoredFileEntry]) {
    for entry in entries.iter_mut() {
        if entry.kind() == "session" {
            entry.set_version(3.0);
            continue;
        }
        entry.migrate_hook_message_role();
    }
}

/// 运行所有必要迁移（保留原始对象版本）；有迁移时返回 true。
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn migrate_stored_to_current_version(entries: &mut [StoredFileEntry]) -> bool {
    let version = entries
        .iter()
        .find(|entry| entry.kind() == "session")
        .map_or(1.0, stored_session_version);
    if version >= CURRENT_SESSION_VERSION {
        return false;
    }
    if version < 2.0 {
        migrate_stored_v1_to_v2(entries);
    }
    if version < 3.0 {
        migrate_stored_v2_to_v3(entries);
    }
    if version < 4.0 {
        for entry in entries.iter_mut().filter(|entry| entry.kind() == "session") {
            entry.set_version(4.0);
        }
    }
    true
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn stored_session_version(header: &StoredFileEntry) -> f64 {
    // TS 直接读取 `JSON.parse` 得到的 `version` 并做 JS 关系比较；有原始对象时优先用它，
    // 避免类型化视图把 `"abc"` 之类无法比较的值误当成 v1。
    match &header.raw {
        Some(raw) => js_version_number(raw.get("version")),
        None => header.entry.version(),
    }
    .unwrap_or(1.0)
}
