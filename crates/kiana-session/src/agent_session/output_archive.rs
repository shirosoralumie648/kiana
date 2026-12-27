//! The archive namespace follows the active conversation, including PM Home.
//! No path supplied by a provider or tool is ever opened as a spool file.
use super::*;
use kiana_tools::definition::archive::scope_id;
use kiana_tools::definition::archive::{ArchiveProvider, OutputArchive};

impl Core {
    pub(super) fn output_budget_wrapper(&self) -> impl Fn(AgentTool, bool) -> AgentTool + '_ {
        // 重建注册表时读取 shell 输出上限，转换溢出时使用工具的默认预算。
        let budget = self.tool_output_budget_options();
        let archive = self.output_archive_provider();
        move |tool: AgentTool, builtin: bool| match &budget {
            Some(budget) if self.is_pm() => {
                if builtin && tool.name == "read" {
                    tool
                } else {
                    wrap_agent_tool_with_output_budget(tool, budget.clone())
                }
            }
            Some(budget) => kiana_tools::definition::archive::wrap(
                tool,
                builtin,
                Arc::clone(&archive),
                budget.shell_max_output_chars,
            ),
            None => tool,
        }
    }

    pub(super) fn output_archive(&self) -> Option<OutputArchive> {
        let store = self.artifact_store()?;
        if store.session_id() != self.session_id() {
            return None;
        }
        let (work, uid) = self.active_notification_scope();
        let scope = scope_id(store.session_id(), &self.cwd, work, uid.as_deref());
        let limit = self
            .settings_manager
            .get_settings()
            .tools
            .and_then(|t| t.output_token_limit)
            .unwrap_or(8000);
        Some(OutputArchive::new(store, scope, limit))
    }

    pub(super) fn output_archive_provider(&self) -> ArchiveProvider {
        let core = lock(&self.self_ref).clone();
        Arc::new(move || core.upgrade()?.output_archive())
    }

    /// An extension can replace content after normal tool completion. Budget
    /// that replacement too, and never use stale structured output in its place.
    pub(super) async fn archive_hook_patch(&self, name: &str, patch: &mut AfterToolCallResult) {
        if self.is_pm() {
            return;
        }
        let Some(store) = self.output_archive() else {
            return;
        };
        let Some(content) = patch.content.take() else {
            return;
        };
        let name = name.to_owned();
        let mut result = kiana_agent_core::AgentToolResult {
            content,
            details: patch.details.clone().unwrap_or_default(),
            structured_content: None,
            usage: None,
            is_error: patch.is_error,
            terminate: None,
        };
        let output = tokio::task::spawn_blocking(move || {
            let archived = store.budget(&name, &mut result);
            (archived, result)
        })
        .await;
        match output {
            Ok((archived, result)) => {
                patch.content = Some(result.content);
                if archived {
                    patch.structured_content = None;
                    patch.details = Some(result.details);
                }
            }
            Err(_) => {
                patch.is_error = Some(true);
                patch.content = Some(vec![text_content("无法处理工具输出，已停止写入。")]);
            }
        }
    }
}

impl AgentSession {
    /// Read a page for the local transcript without inserting it into the
    /// model's history. The tool must do a separate, budgeted read.
    pub fn archived_output_page(
        &self,
        uri: &str,
        offset: u64,
    ) -> Result<kiana_core::artifact_store::ArtifactLines, String> {
        let store = self
            .core
            .output_archive()
            .ok_or_else(|| "当前对话没有可用存档。".to_string())?;
        store.page(uri, offset, 5000, 512 * 1024)
    }
}

impl AgentSession {
    /// Keep the parent store for worker output, but never add a URI
    /// reader to a remote, custom, or otherwise replaced read tool.
    pub(super) fn bind_worker_archives(
        &self,
        context: &mut crate::subagent::SubagentParentContext,
    ) {
        if self.core.base_tools_override.is_none()
            && self.core.remote_tools.is_none()
            && !lock(&self.core.custom_tool_names).contains("read")
        {
            context.archive = self.core.output_archive();
        }
        if let Some(store) = self.artifact_store() {
            context.artifact_store = Some(store);
        }
    }
}
