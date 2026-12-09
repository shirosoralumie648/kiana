use std::path::{Path, PathBuf};

use kiana_policy::{PermissionMode, PermissionRule, RuleDecision};

use super::{PermissionRuleEntry, PermissionRuleScope, PermissionSnapshot};

/// 规则标签页（workspace 是同一面板里的第四个标签，不是规则决策）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RuleTab {
    /// Allow 规则。
    Allow,
    /// Ask 规则。
    Ask,
    /// Deny 规则。
    Deny,
    /// 工作区目录。
    Workspace,
}

impl RuleTab {
    /// 标签顺序（Tab 正向循环）。
    pub const ALL: [RuleTab; 4] = [
        RuleTab::Allow,
        RuleTab::Ask,
        RuleTab::Deny,
        RuleTab::Workspace,
    ];

    /// 标签文本。
    pub fn label(self) -> &'static str {
        match self {
            Self::Allow => "Allow",
            Self::Ask => "Ask",
            Self::Deny => "Deny",
            Self::Workspace => "Workspace",
        }
    }

    /// 对应的规则决策；Workspace 不是规则页，返回 `None`。
    pub fn decision(self) -> Option<RuleDecision> {
        match self {
            Self::Allow => Some(RuleDecision::Allow),
            Self::Ask => Some(RuleDecision::Ask),
            Self::Deny => Some(RuleDecision::Deny),
            Self::Workspace => None,
        }
    }

    /// 空列表提示。
    pub fn empty_message(self) -> &'static str {
        match self {
            Self::Allow => "No allow rules.",
            Self::Ask => "No ask rules.",
            Self::Deny => "No deny rules.",
            Self::Workspace => "No workspace directories.",
        }
    }

    /// 下标（[`Self::ALL`] 顺序）。
    pub fn index(self) -> usize {
        match self {
            Self::Allow => 0,
            Self::Ask => 1,
            Self::Deny => 2,
            Self::Workspace => 3,
        }
    }

    /// 从下标还原；越界回绕到 Allow。
    pub fn from_index(index: isize) -> Self {
        let len = Self::ALL.len() as isize;
        Self::ALL[(index.rem_euclid(len)) as usize]
    }
}
/// 面板底部的一行提示（info = 绿色，error = 红色）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelNotice {
    /// 操作成功的提示。
    Info(String),
    /// 操作失败/被拒绝的提示。
    Error(String),
}

impl PanelNotice {
    /// 成功提示。
    pub fn info(text: impl Into<String>) -> Self {
        Self::Info(text.into())
    }

    /// 错误提示。
    pub fn error(text: impl Into<String>) -> Self {
        Self::Error(text.into())
    }

    /// 是否是错误。
    pub fn is_error(&self) -> bool {
        matches!(self, Self::Error(_))
    }

    /// 文本。
    pub fn text(&self) -> &str {
        match self {
            Self::Info(text) | Self::Error(text) => text,
        }
    }
}

/// 规则/目录要写入的文件作用域（新增时的选择项）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionRuleScopeChoice {
    /// `.kiana/settings.json`（项目受信才可写）。
    Project,
    /// `.kiana/settings.local.json`（项目受信才可写）。
    Local,
    /// `<agent-dir>/settings.json`。
    User,
}

impl PermissionRuleScopeChoice {
    /// 选择顺序（Project 第一项，与 qwen 一致）。
    pub const ALL: [PermissionRuleScopeChoice; 3] = [
        PermissionRuleScopeChoice::Project,
        PermissionRuleScopeChoice::Local,
        PermissionRuleScopeChoice::User,
    ];

    /// 选项标题。
    pub fn label(self) -> &'static str {
        match self {
            Self::Project => "Project settings",
            Self::Local => "Local settings",
            Self::User => "User settings",
        }
    }

    /// 写入的文件（稳定展示文本，不访问文件系统）。
    pub fn file_description(self) -> &'static str {
        match self {
            Self::Project => ".kiana/settings.json",
            Self::Local => ".kiana/settings.local.json",
            Self::User => "<agent-dir>/settings.json",
        }
    }

    /// 对应的快照来源。
    pub fn scope(self) -> PermissionRuleScope {
        match self {
            Self::Project => PermissionRuleScope::Project,
            Self::Local => PermissionRuleScope::Local,
            Self::User => PermissionRuleScope::User,
        }
    }

    /// 是否要求项目受信。
    pub fn requires_trust(self) -> bool {
        matches!(self, Self::Project | Self::Local)
    }
}

/// 模式切换的持久化作用域。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModePersistenceScope {
    /// 只改本会话（默认，避免误持久化）。
    Session,
    /// 写入项目 settings。
    Project,
    /// 写入项目本地 settings。
    Local,
    /// 写入用户 settings。
    User,
}

impl ModePersistenceScope {
    /// 选择顺序（默认 Session 第一项，与 qwen `/approval-mode` 的命令语义一致）。
    pub const ALL: [ModePersistenceScope; 4] = [
        ModePersistenceScope::Session,
        ModePersistenceScope::Project,
        ModePersistenceScope::Local,
        ModePersistenceScope::User,
    ];

    /// 选项标题。
    pub fn label(self) -> &'static str {
        match self {
            Self::Session => "Session only",
            Self::Project => "Project settings",
            Self::Local => "Local settings",
            Self::User => "User settings",
        }
    }

    /// 描述。
    pub fn description(self) -> &'static str {
        match self {
            Self::Session => "this session only",
            Self::Project => ".kiana/settings.json",
            Self::Local => ".kiana/settings.local.json",
            Self::User => "<agent-dir>/settings.json",
        }
    }

    /// Project/Local 需要项目受信。
    pub fn requires_trust(self) -> bool {
        matches!(self, Self::Project | Self::Local)
    }
}

/// 面板的视图状态。
#[derive(Debug, Clone, PartialEq)]
pub enum PermissionsView {
    /// 规则列表（含 `+ Add rule…` 首行）。
    RuleList {
        /// 当前标签页。
        tab: RuleTab,
    },
    /// 模式选择。
    ModeSelect {
        /// Selected permission mode in display order.
        selected: usize,
        /// 返回时回到的标签页。
        return_tab: RuleTab,
    },
    /// 模式持久化作用域选择。
    ModeScopeSelect {
        /// 已选模式。
        mode: PermissionMode,
        /// 选中下标（[`ModePersistenceScope::ALL`] 顺序）。
        selected: usize,
        /// 返回时回到的标签页。
        return_tab: RuleTab,
    },
    /// 输入新规则。
    AddRuleInput {
        /// 输入串。
        text: String,
        /// 解析错误。
        error: Option<String>,
    },
    /// 新规则的作用域选择。
    AddRuleScope {
        /// 已解析规则。
        rule: PermissionRule,
        /// 原始输入（Esc 返回时保留）。
        text: String,
        /// 选中下标（[`PermissionRuleScopeChoice::ALL`] 顺序）。
        selected: usize,
        /// 错误。
        error: Option<String>,
    },
    /// 删除规则确认。
    DeleteRuleConfirm {
        /// 待删除条目。
        entry: PermissionRuleEntry,
        /// 0 = No，1 = Yes。
        selected: usize,
        /// 错误。
        error: Option<String>,
    },
    /// 工作区目录列表（含 `+ Add directory…` 首行）。
    WorkspaceList,
    /// 输入新目录。
    AddDirectoryInput {
        /// 输入串。
        text: String,
        /// 校验错误。
        error: Option<String>,
    },
    /// 新目录的作用域选择。
    AddDirectoryScope {
        /// 归一化后的绝对路径。
        path: PathBuf,
        /// 原始输入（Esc 返回时保留）。
        text: String,
        /// 选中下标。
        selected: usize,
        /// 错误。
        error: Option<String>,
    },
    /// 删除目录确认。
    RemoveDirectoryConfirm {
        /// 待删除根。
        root: PathBuf,
        /// 0 = No，1 = Yes。
        selected: usize,
        /// 错误。
        error: Option<String>,
    },
}

/// 新增规则的写回调。
pub type AddRuleCallback =
    Box<dyn FnMut(&PermissionRule, PermissionRuleScopeChoice) -> Result<(), String>>;

/// 删除规则的写回调。
pub type DeleteRuleCallback = Box<dyn FnMut(&PermissionRuleEntry) -> Result<(), String>>;

/// 切换模式的写回调。
pub type SetModeCallback =
    Box<dyn FnMut(PermissionMode, ModePersistenceScope) -> Result<(), String>>;

/// 新增工作区目录的写回调。
pub type AddDirectoryCallback =
    Box<dyn FnMut(&Path, PermissionRuleScopeChoice) -> Result<WorkspaceWrite, String>>;

/// 删除工作区目录的写回调。
pub type RemoveDirectoryCallback = Box<dyn FnMut(&Path) -> Result<WorkspaceWrite, String>>;

/// Whether a workspace write completed during the callback.
pub enum WorkspaceWrite {
    /// The operation finished.
    Complete,
    /// The host will report the durable result with `complete_workspace_write`.
    Pending,
}

/// 宿主提供的回调面。
pub struct PermissionsCallbacks {
    /// 新增规则。
    pub on_add_rule: AddRuleCallback,
    /// 删除规则（`entry` 含来源与 `removable`）。
    pub on_delete_rule: DeleteRuleCallback,
    /// 切换模式。
    pub on_set_mode: SetModeCallback,
    /// 新增工作区目录。
    pub on_add_directory: AddDirectoryCallback,
    /// 删除工作区目录。
    pub on_remove_directory: RemoveDirectoryCallback,
    /// 重新取快照（`r` 键）。
    pub on_refresh: Box<dyn FnMut()>,
    /// 关闭面板（Esc）。
    pub on_close: Box<dyn FnMut()>,
}

impl Default for PermissionsCallbacks {
    fn default() -> Self {
        Self {
            on_add_rule: Box::new(|_, _| Ok(())),
            on_delete_rule: Box::new(|_| Ok(())),
            on_set_mode: Box::new(|_, _| Ok(())),
            on_add_directory: Box::new(|_, _| Ok(WorkspaceWrite::Complete)),
            on_remove_directory: Box::new(|_| Ok(WorkspaceWrite::Complete)),
            on_refresh: Box::new(|| {}),
            on_close: Box::new(|| {}),
        }
    }
}

/// Options for [`super::PermissionsDialog::new`].
pub struct PermissionsDialogOptions {
    /// 初始快照。
    pub snapshot: PermissionSnapshot,
    /// 会话工作目录（工作区路径校验与 `~` 展开的基准）。
    pub cwd: PathBuf,
    /// 项目是否受信（决定 Project/Local 作用域是否可写）。
    pub project_trusted: bool,
    /// 宿主回调。
    pub callbacks: PermissionsCallbacks,
}
