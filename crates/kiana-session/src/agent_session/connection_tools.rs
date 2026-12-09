use super::*;
use kiana_tools::index::{ALL_TOOL_NAMES, APPLY_PATCH_TOOL_NAME};

impl AgentSession {
    /// Register a client's tools or restore its existing registrations on a replacement session.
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
                .filter(|definition| self.should_register_tool(&definition.name))
                .map(add),
        );

        for definition in lock(&self.connection_tools).iter() {
            let name = &definition.name;
            // Reloaded extensions cannot replace callbacks already negotiated on this connection.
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
