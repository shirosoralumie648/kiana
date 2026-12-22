//! Explicit, read-only project checks. Only inspect files already loaded by
//! the trusted session. Nothing in a declaration is a command or a grant.
pub(super) mod copies;
mod history;
mod instructions;
mod skills;

use super::*;
use std::io::{self, Read};
use std::path::{Component, Path};

const MAX_BYTES: u64 = 512 * 1024;

fn bounded_read(path: &Path) -> Result<String, &'static str> {
    let file = std::fs::File::open(path).map_err(|_| "没有读取权限或文件不可读")?;
    if !file
        .metadata()
        .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_BYTES)
    {
        return Err("文件类型或大小无法核实");
    }
    let mut text = String::new();
    file.take(MAX_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|_| "无法读取 UTF-8 正文")?;
    if text.len() as u64 > MAX_BYTES {
        return Err("文件过大");
    }
    Ok(text)
}

fn printable(value: &str) -> String {
    value
        .chars()
        .filter(|ch| !ch.is_control() || *ch == '\t')
        .collect()
}

/// Test discovery evidence supplied by a trusted host. The project cannot
/// declare its own result. A count records discovery only, never success.
pub struct ProjectTestReceipt {
    /// Canonical project or subproject directory of the test run.
    pub root: PathBuf,
    /// Literal file or directory from the testTarget declaration.
    pub target: String,
    /// Workspace fingerprint recorded when the host ran test discovery.
    pub version: String,
    /// Number of collected tests (including legitimately empty suites).
    pub collected: usize,
}

impl AgentSession {
    fn check_local_reader(&self) -> Result<impl Fn(&Path) -> bool + Send + 'static, String> {
        if !self.is_idle()
            || !self.core.settings_manager.is_project_trusted()
            || self.core.is_pm()
            || self.core.side_active()
            || self.core.remote_tools.is_some()
        {
            return Err("请在空闲的本地受信项目 Agent 中运行检查。".into());
        }
        let policy = self.permission_evaluator();
        let disabled = self.permissions_disabled();
        let cwd = PathBuf::from(&self.core.cwd);
        Ok(move |path: &Path| {
            let Some(path) = path.to_str() else {
                return false;
            };
            let request = PermissionRequest::from_tool_call(
                "read",
                &serde_json::json!({"path": path}),
                cwd.clone(),
            );
            match policy(&request) {
                Some(PermissionDecision::Allow { .. }) => true,
                None => disabled,
                _ => false,
            }
        })
    }

    /// Inspect annotations in the actual prompt snapshot, including already
    /// discovered nested AGENTS.md files. No recursive directory discovery.
    pub async fn check_project_instructions(&self) -> Result<String, String> {
        self.check_project_instructions_with_receipt(None).await
    }

    /// Match existing host evidence against the live Git workspace. Only
    /// hosts authorized to inspect the workspace should supply a receipt.
    pub async fn check_project_instructions_with_receipt(
        &self,
        receipt: Option<ProjectTestReceipt>,
    ) -> Result<String, String> {
        let allowed = self.check_local_reader()?;
        let root = PathBuf::from(&self.core.cwd);
        let files = self.instruction_snapshot().files;
        tokio::task::spawn_blocking(move || {
            instructions::report(&root, &files, &allowed, receipt.as_ref())
        })
        .await
        .map_err(|_| "项目指令检查未完成。".to_string())
    }

    /// Check one chosen skill against a fresh view of the visible catalogue.
    /// Always read the current source so a file change never reuses a report.
    pub async fn check_skill_steps(&self, name: &str) -> Result<String, String> {
        let allowed = self.check_local_reader()?;
        let skill = self
            .resource_loader()
            .get_skills()
            .skills
            .into_iter()
            .find(|s| s.name == name)
            .ok_or("请选择已加载的技能，使用 /skills check <名称>。")?;
        let hidden = self.core.prompt_hidden_tools();
        let definitions = self
            .get_all_tools()
            .into_iter()
            .filter(|t| t.exposure != ToolExposure::Hidden && !hidden.contains(&t.name))
            .map(|t| {
                let output = self.core.get_tool_output_schema(&t.name);
                (t.name, (t.parameters, output))
            })
            .collect();
        tokio::task::spawn_blocking(move || {
            let file = Path::new(&skill.file_path);
            let path = file.canonicalize().map_err(|_| "技能文件不可读。")?;
            if !allowed(file) || !allowed(&path) || !path.is_file() {
                return Err("当前没有读取该技能文件的权限。".to_string());
            }
            let raw = bounded_read(&path)?;
            Ok(skills::report(&skill.file_path, &raw, &definitions))
        })
        .await
        .map_err(|_| "技能检查未完成。".to_string())?
    }
}
