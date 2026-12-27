//! 按工具扫描已知配置路径，生成待解析的导入条目。

mod assets;
mod claude;
mod claude_permissions;
mod claude_settings;
mod codex;
mod cursor;
mod gemini;
mod gemini_commands;
mod mcp;
mod skills;

use std::path::{Path, PathBuf};

use kiana_config::trust::manager::ProjectTrustStore;

use super::types::{Entry, Scope, ScopeArg, TOOL_ORDER, Tool, ToolInfo};
use super::util::home_dir;

pub struct DiscoverContext {
    pub cwd: PathBuf,
    pub cwd_str: String,
    pub agent_dir: PathBuf,
    pub agent_dir_str: String,
    pub home: Option<PathBuf>,
    pub scope: ScopeArg,
    pub project_trusted: bool,
    pub global_instruction_target: PathBuf,
    pub global_override_exists: bool,
}

impl DiscoverContext {
    pub fn new(cwd: &str, agent_dir: &str, scope: ScopeArg) -> Self {
        let cwd_path = PathBuf::from(cwd);
        let agent_path = PathBuf::from(agent_dir);
        let project_trusted = ProjectTrustStore::new(agent_dir)
            .get(cwd)
            .ok()
            .flatten()
            .unwrap_or(false);
        let global_override_exists = agent_path.join("AGENTS.override.md").exists();
        let global_instruction_target = global_instruction_target(&agent_path);
        Self {
            cwd: cwd_path,
            cwd_str: cwd.to_string(),
            agent_dir: agent_path,
            agent_dir_str: agent_dir.to_string(),
            home: home_dir(),
            scope,
            project_trusted,
            global_instruction_target,
            global_override_exists,
        }
    }

    pub fn global_settings_path(&self) -> PathBuf {
        self.agent_dir.join("settings.json")
    }

    pub fn project_settings_path(&self) -> PathBuf {
        self.cwd.join(".kiana").join("settings.json")
    }

    pub fn settings_target(&self, scope: Scope) -> PathBuf {
        match scope {
            Scope::Global => self.global_settings_path(),
            Scope::Project => self.project_settings_path(),
        }
    }

    pub fn mcp_target(&self, scope: Scope) -> PathBuf {
        match scope {
            Scope::Global => self.agent_dir.join("mcp.json"),
            Scope::Project => self.cwd.join(".kiana").join("mcp.json"),
        }
    }

    pub fn skills_root(&self, scope: Scope) -> PathBuf {
        match scope {
            Scope::Global => self.agent_dir.join("skills"),
            Scope::Project => self.cwd.join(".kiana").join("skills"),
        }
    }

    pub fn prompts_root(&self, scope: Scope) -> PathBuf {
        match scope {
            Scope::Global => self.agent_dir.join("prompts"),
            Scope::Project => self.cwd.join(".kiana").join("prompts"),
        }
    }

    pub fn rules_root(&self, scope: Scope) -> PathBuf {
        match scope {
            Scope::Global => self.agent_dir.join("rules"),
            Scope::Project => self.cwd.join(".kiana").join("rules"),
        }
    }

    pub fn project_cwd(&self, scope: Scope) -> Option<String> {
        match scope {
            Scope::Global => None,
            Scope::Project => Some(self.cwd_str.clone()),
        }
    }
}

fn global_instruction_target(agent_dir: &Path) -> PathBuf {
    for name in ["AGENTS.md", "AGENTS.MD", "CLAUDE.md", "CLAUDE.MD"] {
        let candidate = agent_dir.join(name);
        if candidate.exists() {
            return candidate;
        }
    }
    agent_dir.join("AGENTS.md")
}

pub struct Discovered {
    pub tools: Vec<ToolInfo>,
    pub entries: Vec<Entry>,
}

pub fn discover(ctx: &DiscoverContext, selected_tools: &[Tool]) -> Discovered {
    let mut tools = Vec::new();
    let mut entries = Vec::new();
    for tool in TOOL_ORDER {
        let mut sources = Vec::new();
        if selected_tools.contains(&tool) {
            match tool {
                Tool::Claude => claude::scan(ctx, &mut entries, &mut sources),
                Tool::ClaudeDesktop => claude::scan_desktop(ctx, &mut entries, &mut sources),
                Tool::Codex => codex::scan(ctx, &mut entries, &mut sources),
                Tool::Cursor => cursor::scan(ctx, &mut entries, &mut sources),
                Tool::Gemini => gemini::scan(ctx, &mut entries, &mut sources),
            }
        }
        sources.sort();
        sources.dedup();
        tools.push(ToolInfo {
            tool: tool.as_str().to_string(),
            detected: !sources.is_empty(),
            sources,
        });
    }
    Discovered { tools, entries }
}

pub fn note_source(sources: &mut Vec<String>, path: &Path) {
    sources.push(path.to_string_lossy().into_owned());
}
