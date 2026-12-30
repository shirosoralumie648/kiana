//! Rebuilds and maintains entry, branch, and label indexes.

use kiana_ai::types::JsonValue;

use super::super::FileEntry;
use super::super::js::js_map_key_eq;
use super::super::stored_entry::apply_label_entry;
use super::branch::is_branch_selection;
use super::{LeafPointer, SessionManager};

impl SessionManager {
    /// `_buildIndex`：从 `file_entries` 重建 `by_id`、标签表与 leaf 指针。
    ///
    /// 跳过 header；字符串 id 进 `by_id` 并推进 leaf；非字符串 id 记录到
    /// `other_index_keys` / `undefined_index_key`，并按 TS 的 `leafId = entry.id` 语义更新
    /// `LeafPointer`。非对象的原始值没有 `id` 属性，同样按 `undefined` 处理。label 条目在
    /// 扫描过程中即时应用（后出现者覆盖先前的），因此无需第二遍。
    pub(super) fn build_index(&mut self) {
        self.invalidate_projection();
        let SessionManager {
            file_entries,
            by_id,
            other_index_keys,
            undefined_index_key,
            leaf_id,
            leaf_selected,
            labels_by_id,
            label_timestamps_by_id,
            ..
        } = self;
        by_id.clear();
        other_index_keys.clear();
        *undefined_index_key = false;
        labels_by_id.clear();
        label_timestamps_by_id.clear();
        *leaf_id = LeafPointer::Null;
        *leaf_selected = false;
        for stored in file_entries.iter() {
            if stored.kind() == "session" {
                continue;
            }
            if let FileEntry::Entry(entry) = &stored.entry {
                // TS 的 `byId.set(entry.id, entry)` 以原始值为键；只有字符串 id 能被
                // 字符串查询命中，其余键单独计数（`getEntryCount` == `byId.size`）。
                match stored.string_id() {
                    Some(id) => {
                        by_id.insert(id.to_string(), entry.clone());
                        *leaf_id = if is_branch_selection(entry) {
                            entry.parent_id().map_or(LeafPointer::Null, |parent| {
                                LeafPointer::Id(parent.to_owned())
                            })
                        } else {
                            LeafPointer::Id(id.to_string())
                        };
                    }
                    None => {
                        // TS `leafId = entry.id`：`id: null` 时 leaf 就是 `null`（追加写
                        // `"parentId":null`）；其它非字符串值保留原值（导出时按原类型
                        // 写出），除原始 JSON 视图外按 `undefined` 处理。
                        *leaf_id = match stored.raw_id_value() {
                            Some(JsonValue::Null) => LeafPointer::Null,
                            Some(value) => LeafPointer::Other(value.clone()),
                            None => LeafPointer::Undefined,
                        };
                        match stored.raw_id_value() {
                            // `id` 缺省（对象没有该键）：Map 键是 `undefined`。
                            None => *undefined_index_key = true,
                            Some(value) => {
                                if !other_index_keys
                                    .iter()
                                    .any(|existing| js_map_key_eq(existing, value))
                                {
                                    other_index_keys.push(value.clone());
                                }
                            }
                        }
                    }
                }
            } else {
                // 非对象值没有 `id` 属性（`entry.id === undefined`）。
                *leaf_id = LeafPointer::Undefined;
                *undefined_index_key = true;
            }
            if stored.kind() == "label"
                && let FileEntry::Entry(entry) = &stored.entry
            {
                apply_label_entry(stored, entry, labels_by_id, label_timestamps_by_id);
            }
        }
    }
}
