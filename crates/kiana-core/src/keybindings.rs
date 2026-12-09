//! keybindings.ts。
//!
//! 键位定义与配置解析。下游包通过 TS 的 declaration merging 增加键位（`app.*`）；Rust 侧
//! [`KeybindingsManager`] 接受任意 `String` 定义表，因此扩展无需改类型。
//!
//! ## 数据结构
//!
//! [`KeybindingsManager`] 持有以下配置和解析结果：
//!
//! - `definitions`：键位 id → 默认键与描述（[`KeybindingDefinitions`] 是 `IndexMap`，
//!   **顺序即源码顺序**，决定 `get_resolved_bindings` 的键顺序）；
//! - `user_bindings`：用户配置（[`KeybindingsConfig`]）。键不存在 = 用默认值；显式空列表 =
//!   解绑；
//! - `keys_by_id`：`rebuild()` 的产物，每个定义 id 一条最终键列表；
//! - `conflicts`：只在**用户绑定之间**检测到的重复键；
//! - `warnings`：无法识别的动作或按键，以及可用的拼写建议。
//!
//! ## rebuild 的执行顺序
//!
//! 1. 清空解析结果与诊断；
//! 2. 按用户配置的插入顺序遍历，记录无效动作和按键；对有效按键去重并登记声明者；
//! 3. 按登记的插入顺序，把声明者多于一个的键写成 [`KeybindingConflict`]；
//! 4. 按 `definitions` 顺序，为每个动作选键。无有效覆盖时使用默认键，显式空列表表示解绑。
//!
//! 默认表里不同 id 共用同一个键（如 `up`）不算冲突。
//!
//! ## 调用方
//!
//! - TUI 的 `keybindings` 模块保存线程级管理器，输入分发通过 [`KeybindingsManager::matches`] 检查绑定。
//! - 扩展可以调用 [`KeybindingsManager::get_keys`] 展示按键提示。
//! - `kiana-config` 用 [`tui_keybindings`] 的默认键位构造包含应用动作的管理器。

use indexmap::IndexMap;

use crate::keys::{KeyId, matches_key};

mod defaults;
mod resolution;
pub use defaults::{tui_keybindings, tui_keybindings_static};
pub use resolution::KeybindingWarning;

// =============================================================================
// 键位 id 与定义
// =============================================================================

/// `Keybindings` 接口的 49 个键位 id（**【逐字】**顺序即源码顺序）。
///
/// 这个数组同时锁定默认表的**键集合与键顺序**：单元测试
/// `default_table_matches_the_interface_id_set` 与
/// `resolves_single_keys_to_single_values_in_definition_order` 会把它与 [`tui_keybindings`]
/// 的实际键顺序逐项比较。不要按字母排序。
pub const KEYBINDING_IDS: [&str; 49] = [
    // 编辑器导航与编辑（24）
    "tui.editor.cursorUp",
    "tui.editor.cursorDown",
    "tui.editor.historyPrevious",
    "tui.editor.historyNext",
    "tui.editor.cursorLeft",
    "tui.editor.cursorRight",
    "tui.editor.cursorWordLeft",
    "tui.editor.cursorWordRight",
    "tui.editor.cursorLineStart",
    "tui.editor.cursorLineEnd",
    "tui.editor.jumpForward",
    "tui.editor.jumpBackward",
    "tui.editor.pageUp",
    "tui.editor.pageDown",
    "tui.editor.deleteCharBackward",
    "tui.editor.deleteCharForward",
    "tui.editor.deleteWordBackward",
    "tui.editor.deleteWordForward",
    "tui.editor.deleteToLineStart",
    "tui.editor.deleteToLineEnd",
    "tui.editor.yank",
    "tui.editor.yankPop",
    "tui.editor.undo",
    "tui.editor.expandPaste",
    // 通用输入（4）
    "tui.input.newLine",
    "tui.input.submit",
    "tui.input.tab",
    "tui.input.copy",
    // 通用选择（6）
    "tui.select.up",
    "tui.select.down",
    "tui.select.pageUp",
    "tui.select.pageDown",
    "tui.select.confirm",
    "tui.select.cancel",
    // 备用屏视口导航（15）
    "tui.altScreen.pageUp",
    "tui.altScreen.pageDown",
    "tui.altScreen.halfPageUp",
    "tui.altScreen.halfPageDown",
    "tui.altScreen.lineUp",
    "tui.altScreen.lineDown",
    "tui.altScreen.previousPrompt",
    "tui.altScreen.nextPrompt",
    "tui.altScreen.search",
    "tui.altScreen.searchNext",
    "tui.altScreen.searchPrevious",
    "tui.altScreen.searchClose",
    "tui.altScreen.top",
    "tui.altScreen.bottom",
    "tui.altScreen.toggleMouse",
];

/// 键位 id（TS `Keybinding = keyof Keybindings`）。
pub type Keybinding = &'static str;

/// 一个键位 id 可以绑定一个键或一组键（TS `KeyId | KeyId[]`）。
///
/// 两种形态都用于 [`KeybindingDefinition::default_keys`] 与用户配置；
/// [`KeyIdList::normalize`] 把它们统一成去重后的 `Vec<KeyId>`。`Many` 保留调用方给出的
/// 顺序，`get_keys` / `get_resolved_bindings` 会原样返回这个顺序。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyIdList {
    /// 单个键。
    One(KeyId),
    /// 一组键（顺序即优先级）。
    Many(Vec<KeyId>),
}

impl From<KeyId> for KeyIdList {
    fn from(key: KeyId) -> Self {
        KeyIdList::One(key)
    }
}

impl From<&str> for KeyIdList {
    fn from(key: &str) -> Self {
        KeyIdList::One(key.to_string())
    }
}

impl From<Vec<KeyId>> for KeyIdList {
    fn from(keys: Vec<KeyId>) -> Self {
        KeyIdList::Many(keys)
    }
}

impl From<Vec<&str>> for KeyIdList {
    fn from(keys: Vec<&str>) -> Self {
        KeyIdList::Many(keys.into_iter().map(str::to_string).collect())
    }
}

impl<const N: usize> From<[&str; N]> for KeyIdList {
    fn from(keys: [&str; N]) -> Self {
        KeyIdList::Many(keys.iter().map(|key| (*key).to_string()).collect())
    }
}

impl KeyIdList {
    /// `normalizeKeys(keys)`：去重并保持首次出现顺序。
    ///
    /// `One` 与 `Many` 按同一规则处理；始终返回新的 `Vec`，调用方修改它不会影响管理器。
    pub fn normalize(&self) -> Vec<KeyId> {
        let list: &[KeyId] = match self {
            KeyIdList::One(key) => std::slice::from_ref(key),
            KeyIdList::Many(keys) => keys,
        };
        let mut seen: Vec<&str> = Vec::with_capacity(list.len());
        let mut result = Vec::with_capacity(list.len());
        for key in list {
            if seen.contains(&key.as_str()) {
                continue;
            }
            seen.push(key);
            result.push(key.clone());
        }
        result
    }
}

/// 单个键位定义（TS `KeybindingDefinition`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeybindingDefinition {
    /// 默认键；`[]` 表示默认不绑定。
    pub default_keys: KeyIdList,
    /// 人类可读描述；`None` 对应 TS 的可选字段缺失。
    pub description: Option<String>,
}

impl KeybindingDefinition {
    /// 构造一个带描述的默认定义。
    ///
    /// `default_keys` 经 `Into<KeyIdList>` 转换，可传单个 `&str`、`Vec<&str>` 或数组；
    /// `description` 总是 `Some`。
    pub fn new(default_keys: impl Into<KeyIdList>, description: &str) -> Self {
        KeybindingDefinition {
            default_keys: default_keys.into(),
            description: Some(description.to_string()),
        }
    }
}

/// 键位定义表（TS `KeybindingDefinitions`）。
///
/// 必须是 `IndexMap`：[`KeybindingsManager::get_resolved_bindings`] 的键顺序直接来自这里的
/// 插入顺序，换成 `HashMap` 会让结果顺序不稳定。
pub type KeybindingDefinitions = IndexMap<String, KeybindingDefinition>;

/// 用户键位配置（TS `KeybindingsConfig`）。
///
/// TS 的 `undefined` 表示"使用默认值"，对应 Rust 的**键不存在**；显式空数组表示解绑。
/// 同样是 `IndexMap`：遍历顺序决定 [`KeybindingConflict`] 列表的顺序。
pub type KeybindingsConfig = IndexMap<String, KeyIdList>;

/// 用户绑定之间的直接冲突（TS `KeybindingConflict`）。
///
/// 只统计用户配置里同一个键被多个**已知**键位声明的情况；默认值之间的重复（例如 `up`
/// 同时出现在两个默认项里）不产生冲突。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeybindingConflict {
    /// 被多个键位声明的键。
    pub key: KeyId,
    /// 声明该键的键位 id（按用户配置顺序；同一 id 重复声明只记一次）。
    pub keybindings: Vec<String>,
}

// =============================================================================
// KeybindingsManager
// =============================================================================

/// 键位注册表（TS `KeybindingsManager`）。
///
/// 不变量（由 [`KeybindingsManager::new`] / `rebuild` 维护）：`keys_by_id` 覆盖且仅覆盖
/// `definitions` 中的 id；`conflicts` 只来自用户配置。`Clone` 是深拷贝，克隆体与原体互不影响。
#[derive(Debug, Clone)]
pub struct KeybindingsManager {
    definitions: KeybindingDefinitions,
    user_bindings: KeybindingsConfig,
    keys_by_id: IndexMap<String, Vec<KeyId>>,
    conflicts: Vec<KeybindingConflict>,
    warnings: Vec<KeybindingWarning>,
}

impl KeybindingsManager {
    /// `new KeybindingsManager(definitions, userBindings = {})`。
    ///
    /// 构造末尾立即执行一次 `rebuild()`，因此返回时 `keys_by_id` 与 `conflicts` 已经可用。
    pub fn new(mut definitions: KeybindingDefinitions, user_bindings: KeybindingsConfig) -> Self {
        resolution::merge_application_defaults(&mut definitions);
        let mut manager = KeybindingsManager {
            definitions,
            user_bindings,
            keys_by_id: IndexMap::new(),
            conflicts: Vec::new(),
            warnings: Vec::new(),
        };
        manager.rebuild();
        manager
    }

    /// 用默认表构造（`new KeybindingsManager(TUI_KEYBINDINGS)`）。
    ///
    /// 会克隆静态默认表，用户配置为空。
    pub fn with_defaults() -> Self {
        KeybindingsManager::new(tui_keybindings_static().clone(), KeybindingsConfig::new())
    }

    /// `matches(data, keybinding)`：该键位的任一键匹配即 true。
    ///
    /// `data` 必须是**一条完整**的按键序列（与 [`crate::keys::matches_key`] 的约定一致，不做
    /// 前缀匹配）。匹配依赖 Kitty 协议状态，而该状态是线程级 `thread_local`：同一个管理器在
    /// 不同线程、或同一线程协议状态改变后，对同一条输入可能给出不同结果。未知 id 返回 `false`。
    pub fn matches(&self, data: &str, keybinding: &str) -> bool {
        match self.keys_by_id.get(keybinding) {
            Some(keys) => keys.iter().any(|key| matches_key(data, key)),
            None => false,
        }
    }

    /// `getKeys(keybinding)`：返回副本。
    ///
    /// 未知 id，以及被显式空列表解绑的 id，都返回空 `Vec`；调用方常用 `is_empty()` 判断
    /// “默认不绑定”。
    pub fn get_keys(&self, keybinding: &str) -> Vec<KeyId> {
        self.keys_by_id.get(keybinding).cloned().unwrap_or_default()
    }

    /// `getDefinition(keybinding)`。
    ///
    /// 返回表内引用（不是副本）；未知 id 返回 `None`。
    pub fn get_definition(&self, keybinding: &str) -> Option<&KeybindingDefinition> {
        self.definitions.get(keybinding)
    }

    /// `getConflicts()`：深拷贝副本。
    ///
    /// 顺序是冲突键在用户配置中**首次出现**的顺序；每次 `rebuild()` 都会全部重算。
    pub fn get_conflicts(&self) -> Vec<KeybindingConflict> {
        self.conflicts.clone()
    }

    /// Warnings from the latest configuration rebuild, in user configuration order.
    pub fn warnings(&self) -> &[KeybindingWarning] {
        &self.warnings
    }

    /// `setUserBindings(config)`：替换并重建。
    ///
    /// 是整体替换而非合并：新配置里没有出现的 id 会回退到默认键。
    pub fn set_user_bindings(&mut self, user_bindings: KeybindingsConfig) {
        self.user_bindings = user_bindings;
        self.rebuild();
    }

    /// `getUserBindings()`：浅拷贝。
    ///
    /// Rust 的 `Clone` 会把 `KeyIdList` 内的 `Vec` 一并复制，所以修改返回值不会影响管理器。
    pub fn get_user_bindings(&self) -> KeybindingsConfig {
        self.user_bindings.clone()
    }

    /// `getResolvedBindings()`：每个定义 id 一条，1 个键时给出单值。
    ///
    /// 键顺序等于 `definitions` 的插入顺序；未知 id 不会出现（只遍历 `definitions`）。
    /// 0 个键给 `Many(vec![])` 而不是省略该 id——测试
    /// `resolves_single_keys_to_single_values_in_definition_order` 锁定了这个形状。
    pub fn get_resolved_bindings(&self) -> KeybindingsConfig {
        let mut resolved = KeybindingsConfig::new();
        for id in self.definitions.keys() {
            let keys = self.keys_by_id.get(id).cloned().unwrap_or_default();
            let value = if keys.len() == 1 {
                KeyIdList::One(keys.into_iter().next().expect("len 1"))
            } else {
                KeyIdList::Many(keys)
            };
            resolved.insert(id.clone(), value);
        }
        resolved
    }

    /// 定义表（调试/测试用）。
    ///
    /// 返回内部表的共享引用；包含默认键与描述，不包含解析后的结果。
    pub fn definitions(&self) -> &KeybindingDefinitions {
        &self.definitions
    }
}

impl Default for KeybindingsManager {
    fn default() -> Self {
        KeybindingsManager::with_defaults()
    }
}
