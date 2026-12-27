//! 清单的汇总与选择：去重、已导入状态、项目信任、目标冲突和勾选。

use std::collections::HashMap;

use super::discover::DiscoverContext;
use super::target::{TargetState, check_target};
use super::types::{Action, Entry, PendingHooksFile, StateFile, Status};
use super::util::short_hash;
use super::verify::{AppliedState, verify_applied};

/// 去掉重复条目；同一 id 但内容不同时追加短摘要，保证 id 稳定且不冲突。
pub fn dedupe_entries(entries: &mut Vec<Entry>) {
    let mut kept: Vec<Entry> = Vec::new();
    let mut ids: HashMap<String, usize> = HashMap::new();
    for mut entry in entries.drain(..) {
        if let Some(&index) = ids.get(&entry.item.id) {
            let existing = &kept[index];
            if same_entry(existing, &entry) {
                continue;
            }
            let seed = format!(
                "{}|{}|{}|{}",
                entry.item.source, entry.item.target, entry.payload_digest, entry.item.kind
            );
            let mut candidate = format!("{}-{}", entry.item.id, short_hash(&seed));
            let mut salt = 0u32;
            while ids.contains_key(&candidate) {
                salt += 1;
                candidate = format!(
                    "{}-{}",
                    entry.item.id,
                    short_hash(&format!("{seed}|{salt}"))
                );
            }
            entry.item.id = candidate;
        }
        ids.insert(entry.item.id.clone(), kept.len());
        kept.push(entry);
    }
    *entries = kept;
}

fn same_entry(left: &Entry, right: &Entry) -> bool {
    left.item.id == right.item.id
        && left.item.tool == right.item.tool
        && left.item.kind == right.item.kind
        && left.item.scope == right.item.scope
        && left.item.source == right.item.source
        && left.item.target == right.item.target
        && left.item.status == right.item.status
        && left.source_digest == right.source_digest
        && left.payload_digest == right.payload_digest
}

/// 读取 `state.json`，标记已导入、来源变化或目标被外部修改的项。
pub fn apply_state(
    entries: &mut [Entry],
    state: &StateFile,
    pending: &PendingHooksFile,
    agent_dir: &str,
) {
    for entry in entries.iter_mut() {
        if matches!(entry.action, Action::None)
            || entry.item.status == Status::CannotImport.as_str()
        {
            continue;
        }
        let Some((import_id, applied)) = latest_applied(state, entry) else {
            continue;
        };
        match verify_applied(import_id, applied, agent_dir, pending) {
            AppliedState::Intact => {
                if applied.source_digest == entry.source_digest
                    && applied.payload_digest == entry.payload_digest
                {
                    entry.item.already_imported = true;
                    entry.item.importable = false;
                    entry.item.selected = false;
                    entry.item.selected_by_default = false;
                    entry.item.reason = if entry.item.kind == "hook" {
                        "已暂存待审核，无需重复暂存".to_string()
                    } else {
                        "已导入，无需重复写入".to_string()
                    };
                } else {
                    entry.item.status = Status::NeedsChanges.as_str().to_string();
                    entry.item.already_imported = false;
                    entry.item.importable = false;
                    entry.item.selected = false;
                    entry.item.selected_by_default = false;
                    entry.item.reason = "来源已变化，需重新确认".to_string();
                }
            }
            AppliedState::Deleted => {}
            AppliedState::Modified => {
                entry.item.status = Status::NeedsChanges.as_str().to_string();
                entry.item.already_imported = false;
                entry.item.importable = false;
                entry.item.selected = false;
                entry.item.selected_by_default = false;
                entry.item.reason = if entry.item.kind == "hook" {
                    "已暂存的 hook 被外部修改，不会自动覆盖".to_string()
                } else {
                    "目标已被外部修改，不会自动覆盖".to_string()
                };
            }
        }
    }
}

fn latest_applied<'a>(
    state: &'a StateFile,
    entry: &Entry,
) -> Option<(&'a str, &'a super::types::AppliedItem)> {
    for batch in state.batches.iter().rev() {
        for applied in batch.items.iter().rev() {
            if applied.item_id != entry.item.id
                || applied.tool != entry.item.tool
                || applied.kind != entry.item.kind
                || applied.scope != entry.item.scope
                || applied.target != entry.item.target
            {
                continue;
            }
            if applied.cwd.as_deref() != entry.project_cwd.as_deref() {
                continue;
            }
            return Some((batch.import_id.as_str(), applied));
        }
    }
    None
}

/// 项目未受信时，项目级目标一律不可导入。
pub fn apply_trust(entries: &mut [Entry], ctx: &DiscoverContext) {
    if ctx.project_trusted {
        return;
    }
    for entry in entries.iter_mut() {
        if entry.item.scope == "project" && entry.item.importable {
            entry.item.status = Status::NeedsChanges.as_str().to_string();
            entry.item.importable = false;
            entry.item.selected = false;
            entry.item.selected_by_default = false;
            entry.item.reason = "项目未受信任，请先在 Kiana 中信任该项目后再导入".to_string();
        }
    }
}

/// 检查目标位置是否已有相同内容或冲突。
pub fn apply_targets(entries: &mut [Entry], ctx: &DiscoverContext, pending: &PendingHooksFile) {
    for entry in entries.iter_mut() {
        if !entry.item.importable || matches!(entry.action, Action::None) {
            continue;
        }
        match check_target(entry, ctx, pending) {
            TargetState::Clear => {}
            TargetState::AlreadySame(reason) => {
                entry.item.already_imported = true;
                entry.item.importable = false;
                entry.item.selected = false;
                entry.item.selected_by_default = false;
                entry.item.reason = reason;
            }
            TargetState::Conflict(reason) => {
                entry.item.status = Status::NeedsChanges.as_str().to_string();
                entry.item.importable = false;
                entry.item.selected = false;
                entry.item.selected_by_default = false;
                entry.item.reason = reason;
            }
        }
    }
}

/// 两个条目写入同一唯一槽位时，后者标为冲突，避免重复写入。
pub fn apply_cross_item_conflicts(entries: &mut [Entry]) {
    let mut seen: HashMap<String, String> = HashMap::new();
    for entry in entries.iter_mut() {
        if !entry.item.importable {
            continue;
        }
        let Some(slot) = conflict_slot(entry) else {
            continue;
        };
        if let Some(first) = seen.get(&slot) {
            entry.item.status = Status::NeedsChanges.as_str().to_string();
            entry.item.importable = false;
            entry.item.selected = false;
            entry.item.selected_by_default = false;
            entry.item.reason = format!("与 {first} 目标冲突，不会重复写入");
        } else {
            seen.insert(slot, entry.item.id.clone());
        }
    }
}

fn conflict_slot(entry: &Entry) -> Option<String> {
    let target = entry.item.target.as_str();
    match &entry.action {
        Action::CreateFile { .. } => Some(format!("file:{target}")),
        Action::Skill { .. } => Some(format!("skill:{target}")),
        Action::Mcp { name, .. } => Some(format!("mcp:{target}:{name}")),
        Action::PermissionRule { bucket, rule } => Some(format!("perm:{target}:{bucket}:{rule}")),
        Action::PermissionDir { dir } => Some(format!("perm:{target}:additionalDirectories:{dir}")),
        Action::PermissionMode { .. } => Some(format!("mode:{target}")),
        Action::PermissionKey { key, .. } => Some(format!("pkey:{target}:{key}")),
        Action::Setting { key_path, .. } => Some(format!("setting:{target}:{key_path}")),
        Action::None | Action::AppendBlock { .. } | Action::Hook { .. } => None,
    }
}

/// 默认只勾选可用的 `usable` 项。
pub fn select_defaults(entries: &mut [Entry]) {
    for entry in entries.iter_mut() {
        let selected = entry.item.status == Status::Usable.as_str()
            && entry.item.importable
            && !entry.item.already_supported
            && !entry.item.already_imported;
        entry.item.selected_by_default = selected;
        entry.item.selected = selected;
    }
}

/// 应用 `--select` 与 `--skip`；未知 id 或不可导入项返回参数错误。
pub fn apply_selection(
    entries: &mut [Entry],
    select: &[String],
    skip: &[String],
) -> Result<(), String> {
    for id in select {
        let entry = entries
            .iter_mut()
            .find(|entry| &entry.item.id == id)
            .ok_or_else(|| format!("未知的 item id：{id}"))?;
        if !entry.item.importable {
            return Err(format!("不能选择不可导入的项：{id}：{}", entry.item.reason));
        }
        entry.item.selected = true;
    }
    for id in skip {
        let entry = entries
            .iter_mut()
            .find(|entry| &entry.item.id == id)
            .ok_or_else(|| format!("未知的 item id：{id}"))?;
        entry.item.selected = false;
    }
    Ok(())
}
