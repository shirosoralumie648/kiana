//! Identifies the final registered instances of bundled extension tools.

use super::*;

impl Core {
    /// 按最终生效的扩展工具定义筛选确认来自内置扩展工厂的工具名，并排除被宿主
    /// `base_tools_override` 覆盖的同名工具。
    pub(super) fn bundled_tool_instances(
        &self,
        all_custom_tools: &[RegisteredTool],
        registry: &IndexMap<String, AgentTool>,
    ) -> HashMap<String, Arc<dyn kiana_agent_core::types::AgentToolExecute>> {
        let mut bundled_by_name: IndexMap<String, bool> = IndexMap::new();
        for tool in all_custom_tools {
            let verified = match tool.definition.name.as_str() {
                "internal_docs" => {
                    tool.source_info.source == "builtin"
                        && tool.source_info.path == "builtin:internal-docs"
                }
                "git_diff" | "git_status" => {
                    tool.source_info.source == "builtin"
                        && tool.source_info.path == "builtin:git-tools"
                        && crate::integrations::git::tools::native_git_tool_cwd(&tool.definition)
                            .is_some()
                }
                _ => false,
            };
            bundled_by_name.insert(tool.definition.name.clone(), verified);
        }
        bundled_by_name
            .into_iter()
            .filter(|(name, verified)| {
                *verified
                    && self
                        .base_tools_override
                        .as_ref()
                        .is_none_or(|tools| !tools.contains_key(name))
            })
            .filter_map(|(name, _)| {
                registry
                    .get(&name)
                    .map(|tool| (name, Arc::clone(&tool.execute)))
            })
            .collect()
    }

    pub(in crate::agent_session) fn native_git_cwd(&self, name: &str) -> Option<PathBuf> {
        if !matches!(name, "git_diff" | "git_status") {
            return None;
        }
        let execute = lock(&self.bundled_extension_tools).get(name).cloned()?;
        if !lock(&self.tool_registry)
            .get(name)
            .is_some_and(|tool| Arc::ptr_eq(&execute, &tool.execute))
        {
            return None;
        }
        lock(&self.tool_definitions).get(name).and_then(|entry| {
            crate::integrations::git::tools::native_git_tool_cwd(&entry.definition)
        })
    }

    /// 返回子代理继承的工具分类快照：扩展/SDK 工具名与确认来自内置扩展的工具名。
    pub(in crate::agent_session) fn subagent_tool_names(
        &self,
        tools: &crate::subagent::ToolPool,
    ) -> (Vec<String>, Vec<String>) {
        let custom_tools: Vec<String> = lock(&self.custom_tool_names).iter().cloned().collect();
        let bundled_extension_tools: Vec<String> = lock(&self.bundled_extension_tools)
            .iter()
            .filter(|(name, execute)| {
                tools
                    .get(name)
                    .is_some_and(|tool| Arc::ptr_eq(execute, &tool.execute))
            })
            .map(|(name, _)| name.clone())
            .collect();
        (custom_tools, bundled_extension_tools)
    }
}

#[cfg(test)]
mod tests;
