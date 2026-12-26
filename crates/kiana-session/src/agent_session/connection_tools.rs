//! 把客户端协商的工具绑定到当前会话。替换会话时允许重绑定，扩展重载不能接管同名回调。

use super::*;
use kiana_tools::index::{ALL_TOOL_NAMES, APPLY_PATCH_TOOL_NAME};

impl AgentSession {
    /// 整批替换连接工具，成功后刷新注册表。正在运行的回合不能变更工具集合。
    ///
    /// `rebind` 允许恢复已协商的名称，但批次内重名、内置名称与保留名称仍会被拒绝。
    /// 校验失败时保留原连接定义。
    pub fn set_connection_tools(
        &self,
        definitions: Vec<ToolDefinition>,
        rebind: bool,
    ) -> Result<(), String> {
        if self.is_streaming() {
            return Err("Cannot register host tools during an active turn".into());
        }
        self.core.flush_pending_tool_refresh();
        let mut tools = lock(&self.core.connection_tools);
        let mut names = HashSet::new();
        let existing = lock(&self.core.tool_definitions);
        let builtin = lock(&self.core.base_tool_definitions);
        for definition in &definitions {
            let name = &definition.name;
            if !names.insert(name)
                || (!rebind && existing.contains_key(name))
                || builtin.values().any(|tool| tool.name == *name)
                || name == STRUCTURED_OUTPUT_TOOL_NAME
                || name == APPLY_PATCH_TOOL_NAME
                || ALL_TOOL_NAMES.iter().any(|tool| tool.as_str() == name)
            {
                return Err(format!("Tool {name:?} is already registered or reserved"));
            }
        }
        drop(builtin);
        drop(existing);
        *tools = definitions;
        drop(tools);
        self.core.refresh_tool_registry(None, false);
        Ok(())
    }
}

impl Core {
    pub(super) fn append_sdk_tools(&self, registered: &mut Vec<RegisteredTool>) {
        let add = |definition: &ToolDefinition| RegisteredTool {
            definition: definition.clone(),
            source_info: create_synthetic_source_info(
                &format!("<sdk:{}>", definition.name),
                kiana_core::source_info::SyntheticSourceInfoOptions {
                    source: "sdk".to_string(),
                    ..Default::default()
                },
            ),
        };
        registered.extend(
            self.custom_tools
                .iter()
                .filter(|definition| {
                    let name = definition.name.as_str();
                    name != "memory" && self.should_register_tool(name)
                })
                .map(add),
        );
        if let Some(memory) = self.active_memory()
            && self.should_register_tool("memory")
        {
            let definition =
                crate::memory_wiring::memory_tool_definition(std::sync::Arc::clone(&memory));
            registered.push(add(&definition));
        }

        for definition in lock(&self.connection_tools).iter() {
            let name = &definition.name;
            // 连接已协商的回调优先于重载后出现的同名扩展工具。
            registered.retain(|tool| tool.definition.name != *name);
            if self.should_register_tool(name)
                && !lock(&self.base_tool_definitions)
                    .values()
                    .any(|tool| tool.name == *name)
            {
                registered.push(add(definition));
            }
        }
    }
}
