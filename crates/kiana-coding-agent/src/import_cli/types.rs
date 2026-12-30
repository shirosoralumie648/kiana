//! `kiana import` 的清单、内部动作与状态文件结构。

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const TOOL_ORDER: [Tool; 5] = [
    Tool::Claude,
    Tool::ClaudeDesktop,
    Tool::Codex,
    Tool::Cursor,
    Tool::Gemini,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    Claude,
    ClaudeDesktop,
    Codex,
    Cursor,
    Gemini,
}

impl Tool {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::ClaudeDesktop => "claude-desktop",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
            Self::Gemini => "gemini",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "claude" => Some(Self::Claude),
            "claude-desktop" => Some(Self::ClaudeDesktop),
            "codex" => Some(Self::Codex),
            "cursor" => Some(Self::Cursor),
            "gemini" => Some(Self::Gemini),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Global,
    Project,
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Project => "project",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeArg {
    All,
    Global,
    Project,
}

impl ScopeArg {
    pub fn includes(self, scope: Scope) -> bool {
        match self {
            Self::All => true,
            Self::Global => scope == Scope::Global,
            Self::Project => scope == Scope::Project,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Usable,
    NeedsChanges,
    CannotImport,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Usable => "usable",
            Self::NeedsChanges => "needsChanges",
            Self::CannotImport => "cannotImport",
        }
    }
}

#[derive(Clone, Debug)]
pub enum Action {
    None,
    AppendBlock {
        content: String,
    },
    CreateFile {
        content: String,
    },
    Skill {
        files: Vec<FilePayload>,
    },
    Mcp {
        name: String,
        config: Value,
    },
    PermissionRule {
        bucket: String,
        rule: String,
    },
    PermissionMode {
        value: String,
    },
    PermissionDir {
        dir: String,
    },
    PermissionKey {
        key: String,
        value: Value,
    },
    Setting {
        key_path: String,
        value: Value,
    },
    Hook {
        event: String,
        matcher: Option<String>,
        handler: Value,
    },
}

#[derive(Clone, Debug)]
pub struct FilePayload {
    pub rel: String,
    pub bytes: Vec<u8>,
}

/// 清单里对用户可见的一项；字段名按协议用 camelCase。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    pub tool: String,
    pub kind: String,
    pub scope: String,
    pub source: String,
    pub target: String,
    pub status: String,
    pub reason: String,
    pub selected_by_default: bool,
    pub selected: bool,
    pub importable: bool,
    pub already_supported: bool,
    pub already_imported: bool,
    pub requires_review: bool,
    pub needs_login: bool,
    pub secret_keys: Vec<String>,
}

/// 清单项除 id 与工具之外的描述字段。
pub struct ItemSpec<'a> {
    pub kind: &'a str,
    pub scope: Scope,
    pub source: &'a str,
    pub target: &'a str,
    pub status: Status,
    pub reason: &'a str,
}

impl Item {
    pub fn new(id: String, tool: Tool, spec: ItemSpec<'_>) -> Self {
        let ItemSpec {
            kind,
            scope,
            source,
            target,
            status,
            reason,
        } = spec;
        Self {
            id,
            tool: tool.as_str().to_string(),
            kind: kind.to_string(),
            scope: scope.as_str().to_string(),
            source: source.to_string(),
            target: target.to_string(),
            status: status.as_str().to_string(),
            reason: reason.to_string(),
            selected_by_default: false,
            selected: false,
            importable: status == Status::Usable,
            already_supported: false,
            already_imported: false,
            requires_review: false,
            needs_login: false,
            secret_keys: Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub item: Item,
    pub action: Action,
    pub source_digest: String,
    pub payload_digest: String,
    pub login_hint: Option<String>,
    pub reauth_server: Option<String>,
    /// 项目级目标在撤销时需要的项目根目录。
    pub project_cwd: Option<String>,
}

impl Entry {
    pub fn new(item: Item, action: Action) -> Self {
        Self {
            item,
            action,
            source_digest: String::new(),
            payload_digest: String::new(),
            login_hint: None,
            reauth_server: None,
            project_cwd: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolInfo {
    pub tool: String,
    pub detected: bool,
    pub sources: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub usable: usize,
    pub needs_changes: usize,
    pub cannot_import: usize,
    pub selected: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub version: u32,
    pub cwd: String,
    pub agent_dir: String,
    pub tools: Vec<ToolInfo>,
    pub items: Vec<Item>,
    pub summary: Summary,
}

impl Manifest {
    pub fn from_entries(
        cwd: &str,
        agent_dir: &str,
        tools: Vec<ToolInfo>,
        entries: &[Entry],
    ) -> Self {
        let items: Vec<Item> = entries.iter().map(|entry| entry.item.clone()).collect();
        let mut summary = Summary::default();
        for item in &items {
            match item.status.as_str() {
                "usable" => summary.usable += 1,
                "needsChanges" => summary.needs_changes += 1,
                _ => summary.cannot_import += 1,
            }
            if item.selected {
                summary.selected += 1;
            }
        }
        Self {
            version: 1,
            cwd: cwd.to_string(),
            agent_dir: agent_dir.to_string(),
            tools,
            items,
            summary,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultRow {
    pub id: String,
    pub outcome: String,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReauthRow {
    pub server: String,
    pub hint: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyOutput {
    pub manifest: Manifest,
    pub import_id: String,
    pub results: Vec<ResultRow>,
    pub reauth: Vec<ReauthRow>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoOutput {
    pub undone: Vec<String>,
    pub results: Vec<ResultRow>,
}

fn state_version() -> u32 {
    1
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateFile {
    #[serde(default = "state_version")]
    pub version: u32,
    #[serde(default)]
    pub batches: Vec<Batch>,
}

impl Default for StateFile {
    fn default() -> Self {
        Self {
            version: 1,
            batches: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Batch {
    pub import_id: String,
    pub created_at: String,
    pub items: Vec<AppliedItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedItem {
    pub item_id: String,
    pub tool: String,
    pub kind: String,
    pub scope: String,
    pub source: String,
    pub target: String,
    pub source_digest: String,
    pub payload_digest: String,
    pub op: AppliedOp,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub reauth_server: Option<String>,
    #[serde(default)]
    pub login_hint: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AppliedOp {
    Instruction {
        marker_hash: String,
        sep: String,
        block_digest: String,
        created_file: bool,
    },
    File {
        digest: String,
        created_file: bool,
    },
    Skill {
        files: Vec<StoredFile>,
    },
    Mcp {
        name: String,
        config_digest: String,
        created_file: bool,
    },
    PermissionArray {
        bucket: String,
        value_hash: String,
        created_bucket: bool,
        created_file: bool,
    },
    PermissionKey {
        key: String,
        value_digest: String,
        created_key: bool,
        created_file: bool,
    },
    Setting {
        key_path: String,
        value_digest: String,
        created_file: bool,
    },
    Hook {
        digest: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredFile {
    pub rel: String,
    pub sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingHooksFile {
    #[serde(default = "state_version")]
    pub version: u32,
    #[serde(default)]
    pub hooks: Vec<PendingHook>,
}

impl Default for PendingHooksFile {
    fn default() -> Self {
        Self {
            version: 1,
            hooks: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingHook {
    pub import_id: String,
    pub item_id: String,
    pub tool: String,
    pub event: String,
    pub matcher: Option<String>,
    pub handler: Value,
    pub enabled: bool,
    pub digest: String,
}
