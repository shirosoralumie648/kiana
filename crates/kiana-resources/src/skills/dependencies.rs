//! 技能依赖声明（`requires`）与内容哈希（用于检测会话中途文件变化）。

use std::path::Path;

use serde_json::Value;

use kiana_core::frontmatter::parse_frontmatter;

use super::definition::{SkillDefinition, string_list, string_value};
use super::frontmatter::SkillFrontmatter;

/// 技能声明的依赖：MCP 服务、命令行工具和 Kiana 工具。
///
/// `requires` frontmatter 支持常见别名：
/// - MCP：`mcp` / `mcp_servers` / `mcp-servers`；
/// - 命令行工具：`commands` / `command` / `bins` / `cli`；
/// - Kiana 工具：`tools` / `kiana_tools` / `kiana-tools`。
///
/// 每个字段接受字符串（逗号/换行分隔）或字符串数组。未声明任何依赖时全部为空，
/// 不会影响旧技能。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillRequirements {
    /// 需要的 MCP 服务名（不含 `mcp__` 前缀）。
    pub mcp_servers: Vec<String>,
    /// 需要在 `PATH` 中找到的可执行命令。
    pub commands: Vec<String>,
    /// 需要的 Kiana 工具名。
    pub tools: Vec<String>,
}

impl SkillRequirements {
    /// 从 `requires` 的原始 JSON 值解析；非法形状按“无依赖”处理。
    pub fn from_value(value: Option<&Value>) -> Self {
        let Some(Value::Object(object)) = value else {
            return Self::default();
        };
        let mut mcp_servers = Vec::new();
        let mut commands = Vec::new();
        let mut tools = Vec::new();
        for (key, value) in object {
            match key.as_str() {
                "mcp" | "mcp_servers" | "mcp-servers" | "mcpServers" => {
                    extend_unique(&mut mcp_servers, string_list(Some(value)));
                }
                "commands" | "command" | "bins" | "cli" => {
                    extend_unique(&mut commands, string_list(Some(value)));
                }
                "tools" | "kiana_tools" | "kiana-tools" | "kianaTools" => {
                    extend_unique(&mut tools, string_list(Some(value)));
                }
                _ => {}
            }
        }
        SkillRequirements {
            mcp_servers,
            commands,
            tools,
        }
    }

    /// 是否没有任何依赖声明。
    pub fn is_empty(&self) -> bool {
        self.mcp_servers.is_empty() && self.commands.is_empty() && self.tools.is_empty()
    }
}

/// 当前会话能提供的依赖。缺失项由 [`SkillDependencyContext::missing`] 统一计算。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillDependencyContext {
    /// 当前可用的 MCP 服务名。
    pub mcp_servers: Vec<String>,
    /// 当前在 `PATH` 中找到的命令。
    pub commands: Vec<String>,
    /// 当前可用的 Kiana 工具名。
    pub tools: Vec<String>,
}

impl SkillDependencyContext {
    /// 计算某技能缺少的依赖，返回人类可读的条目（如 `MCP server github`）。
    pub fn missing(&self, requirements: &SkillRequirements) -> Vec<String> {
        let mut missing = Vec::new();
        let available_servers: Vec<String> = self
            .mcp_servers
            .iter()
            .map(|name| normalize_mcp_name(name))
            .collect();
        for server in &requirements.mcp_servers {
            if !available_servers.contains(&normalize_mcp_name(server)) {
                missing.push(format!("MCP server {server}"));
            }
        }
        for command in &requirements.commands {
            if !self.commands.iter().any(|item| item == command) {
                missing.push(format!("command {command}"));
            }
        }
        for tool in &requirements.tools {
            if !self.tools.iter().any(|item| item == tool) {
                missing.push(format!("tool {tool}"));
            }
        }
        missing
    }
}

/// 从工具名列表里找出已连接的 MCP 服务（`mcp__<server>__<tool>`）。
///
/// 返回去重后的 server 名（保留首次出现顺序）；资源工具（`list_mcp_resources`
/// 等）没有 server 段，不计入。
pub fn detect_mcp_servers<'a>(tool_names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut servers = Vec::new();
    for name in tool_names {
        let Some(rest) = name.strip_prefix("mcp__") else {
            continue;
        };
        let server = rest.split("__").next().unwrap_or_default();
        if server.is_empty() {
            continue;
        }
        if !servers.iter().any(|item: &String| item == server) {
            servers.push(server.to_string());
        }
    }
    servers
}

/// 命令是否能在当前 `PATH` 中找到（含带路径分隔符的直接路径）。
pub fn command_in_path(command: &str) -> bool {
    let command = command.trim();
    if command.is_empty() {
        return false;
    }
    if command.contains('/') || command.contains('\\') {
        return Path::new(command).is_file();
    }
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&paths) {
        let candidate = dir.join(command);
        if is_executable_file(&candidate) {
            return true;
        }
        #[cfg(windows)]
        {
            let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".into());
            for ext in pathext.split(';').filter(|ext| !ext.is_empty()) {
                let candidate = dir.join(format!("{command}{ext}"));
                if is_executable_file(&candidate) {
                    return true;
                }
            }
        }
    }
    false
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn normalize_mcp_name(name: &str) -> String {
    name.replace('-', "_").to_ascii_lowercase()
}

fn extend_unique(target: &mut Vec<String>, items: Vec<String>) {
    for item in items {
        if !target.iter().any(|existing| existing == &item) {
            target.push(item);
        }
    }
}

/// 技能文件快照：版本号与内容哈希（用于检测会话中途文件变化）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillFileSnapshot {
    /// frontmatter 的 `version`（没有时为 `None`）。
    pub version: Option<String>,
    /// `version` + 正文的哈希。
    pub hash: String,
}

/// 计算技能内容哈希（`version` 与正文的 FNV-1a 64 位十六进制）。
///
/// 不包含 frontmatter 的其它字段：改描述或权限不会让正在执行的会话误报内容变化。
pub fn skill_content_hash(version: Option<&str>, content: &str) -> String {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(PRIME);
        }
    };
    feed(version.unwrap_or_default().as_bytes());
    feed(&[0]);
    feed(content.as_bytes());
    format!("{hash:016x}")
}

/// 已加载技能定义的内容哈希。
pub fn skill_definition_hash(definition: &SkillDefinition) -> String {
    skill_content_hash(definition.metadata.version.as_deref(), &definition.content)
}

/// 从磁盘上的技能文件读取快照；文件不存在或不可读时返回 `None`。
pub fn skill_file_snapshot(path: &Path) -> Option<SkillFileSnapshot> {
    let bytes = std::fs::read(path).ok()?;
    let raw = String::from_utf8_lossy(&bytes);
    let (version, body) = match parse_frontmatter(&raw) {
        Ok(parsed) => {
            let frontmatter = SkillFrontmatter::from_map(&parsed.frontmatter);
            (string_value(frontmatter.version.as_ref()), parsed.body)
        }
        Err(_) => (None, raw.into_owned()),
    };
    Some(SkillFileSnapshot {
        hash: skill_content_hash(version.as_deref(), &body),
        version,
    })
}

/// 从磁盘上的技能文件计算内容哈希；读不到时返回 `None`。
pub fn skill_file_hash(path: &Path) -> Option<String> {
    skill_file_snapshot(path).map(|snapshot| snapshot.hash)
}
