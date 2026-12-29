//! Constructs branch tree views from indexed session entries.

use std::collections::HashSet;

use indexmap::IndexMap;

use crate::messages::js_date_time;

use super::super::stored_entry::{ParentIdRef, StoredFileEntry};
use super::super::{FileEntry, SessionTreeNode, js_to_string};
use super::SessionManager;
use super::branch::is_branch_selection;

impl SessionManager {
    /// `getTree()`。
    ///
    /// 返回森林（正常会话只有一个根）：`parentId === null` 或 `parentId === entry.id` 的
    /// 条目是根，父链断开的孤立条目也作为根返回。children 按解析后的 `timestamp` 升序
    /// （`NaN` 相等，稳定排序），根保持文件顺序。
    ///
    /// 只用能表示成 [`SessionEntry`](super::super::SessionEntry) 的对象条目建节点：文件里的非对象原始值被丢弃
    /// （TS 会为它们建 `id: undefined` 的节点）。父节点查找按 id 后写覆盖先写（与
    /// `Map.set` 一致），但每个条目仍各自成为一个节点、按自己的 `parentId` 挂载。
    /// 构建使用显式栈（避免深树递归爆栈），并用 `visited` 防止环形 `parentId` 死循环。
    /// TS: session-manager.ts#SessionManager.getTree
    pub fn get_tree(&self) -> Vec<SessionTreeNode> {
        // TS 遍历 `getEntries()`（含非对象值）；Rust 的 [`SessionEntry`] 无法表示非对象值，
        // 因此只为对象条目建节点（非对象值生成的 `undefined` 键节点会丢失，见模块文档）。
        // A legacy reader may have appended dialogue under a selection marker.
        // Keep such ancestors to preserve their real parent chains.
        let parent_ids: HashSet<_> = self
            .file_entries
            .iter()
            .filter_map(|stored| match stored.parent_id_ref() {
                ParentIdRef::Str(id) => Some(id),
                _ => None,
            })
            .collect();
        let entries: Vec<&StoredFileEntry> = self
            .file_entries
            .iter()
            .filter(|stored| match &stored.entry {
                FileEntry::Entry(entry) => {
                    !is_branch_selection(entry) || parent_ids.contains(entry.id())
                }
                _ => false,
            })
            // `getEntries()` 过滤 `e.type !== "session"`（包括解析失败的 session 条目）。
            .filter(|stored| stored.kind() != "session")
            .collect();
        let mut nodes: Vec<SessionTreeNode> = entries
            .iter()
            .map(|stored| {
                let entry = match &stored.entry {
                    FileEntry::Entry(entry) => entry,
                    FileEntry::Header(_) | FileEntry::Raw(_) => unreachable!("filtered to entries"),
                };
                let id = stored.string_id();
                SessionTreeNode {
                    entry: entry.clone(),
                    children: Vec::new(),
                    // TS `labelsById.get(entry.id)`：非字符串 id 不会命中字符串键。
                    label: id.and_then(|id| self.labels_by_id.get(id)).cloned(),
                    label_timestamp: id
                        .and_then(|id| self.label_timestamps_by_id.get(id))
                        .and_then(|value| value.as_ref())
                        .map(|value| js_to_string(Some(value))),
                }
            })
            .collect();

        let (roots, children) = sorted_tree_children(&entries);

        // 显式栈的后序构建（避免深树递归）；环形 parentId 通过 visited 保护。
        let mut arena: Vec<Option<SessionTreeNode>> = nodes.drain(..).map(Some).collect();
        let mut visited = vec![false; entries.len()];
        let mut stack: Vec<(usize, bool)> = roots.iter().map(|index| (*index, false)).collect();
        while let Some((index, expanded)) = stack.pop() {
            if expanded {
                let child_nodes: Vec<SessionTreeNode> = children[index]
                    .iter()
                    .filter_map(|child| arena[*child].take())
                    .collect();
                if let Some(node) = arena[index].as_mut() {
                    node.children = child_nodes;
                }
                continue;
            }
            if visited[index] {
                continue;
            }
            visited[index] = true;
            stack.push((index, true));
            for child in children[index].iter().rev() {
                if !visited[*child] {
                    stack.push((*child, false));
                }
            }
        }

        let mut tree: Vec<SessionTreeNode> = Vec::with_capacity(roots.len());
        for root in roots {
            if let Some(node) = arena[root].take() {
                tree.push(node);
            }
        }
        tree
    }
}

fn sorted_tree_children(entries: &[&StoredFileEntry]) -> (Vec<usize>, Vec<Vec<usize>>) {
    // TS 的 `nodeMap` 以 `entry.id` 原值为键。Rust 只保留字符串键与 `undefined` 键
    // （`None`）；同键后者覆盖前者，与 `Map.set` 一致。
    let mut index_by_id: IndexMap<Option<String>, usize> = IndexMap::new();
    for (index, stored) in entries.iter().enumerate() {
        index_by_id.insert(stored.string_id().map(str::to_string), index);
    }

    let mut roots: Vec<usize> = Vec::new();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); entries.len()];
    for (index, stored) in entries.iter().enumerate() {
        let entry_key = stored.string_id();
        // TS：`parentId === null || parentId === entry.id` → root。
        let is_root = match stored.parent_id_ref() {
            ParentIdRef::Null => true,
            // 字符串 parentId 只能与字符串 id 相等（`undefined === undefined` 在下方处理）。
            ParentIdRef::Str(parent_id) => Some(parent_id) == entry_key,
            // 非字符串 parentId 无法命中字符串键；索引也无法表示原始非字符串键。
            ParentIdRef::Other => false,
            // 缺省 parentId（`undefined`）：`undefined === undefined` 时是根。
            ParentIdRef::Undefined => entry_key.is_none(),
        };
        if is_root {
            roots.push(index);
            continue;
        }
        // `nodeMap.get(entry.parentId)`：缺省时查 `undefined` 键节点，非字符串键无法表示。
        let parent_index = match stored.parent_id_ref() {
            ParentIdRef::Undefined => index_by_id.get(&None).copied(),
            ParentIdRef::Str(parent_id) => index_by_id.get(&Some(parent_id.to_string())).copied(),
            ParentIdRef::Null | ParentIdRef::Other => None,
        };
        match parent_index {
            Some(parent_index) => children[parent_index].push(index),
            None => roots.push(index),
        }
    }

    // children 按解析后的 timestamp 升序（NaN 视为相等，稳定排序）。
    for child_indices in children.iter_mut() {
        child_indices.sort_by(|a, b| {
            let a_time = entries[*a]
                .timestamp()
                .map(js_date_time)
                .unwrap_or(f64::NAN);
            let b_time = entries[*b]
                .timestamp()
                .map(js_date_time)
                .unwrap_or(f64::NAN);
            if a_time.is_nan() || b_time.is_nan() {
                std::cmp::Ordering::Equal
            } else {
                a_time
                    .partial_cmp(&b_time)
                    .unwrap_or(std::cmp::Ordering::Equal)
            }
        });
    }
    (roots, children)
}
