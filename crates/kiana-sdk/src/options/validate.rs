//! Validation of SDK options before starting a child process.

use std::collections::HashSet;

use crate::SdkError;

use super::{KianaOptions, PermissionMode, SandboxMode, SessionMode};

impl KianaOptions {
    /// 启动子进程前校验配置冲突和非法值。
    ///
    /// [`crate::KianaClient::connect`] 会自动调用本方法，调用方也可提前主动校验。
    pub fn validate(&self) -> Result<(), SdkError> {
        if self.executable.as_os_str().is_empty() {
            return Err(SdkError::invalid_config(
                "executable",
                "executable path cannot be empty",
                Some("Pass a valid binary name or path, or keep the default \"kiana\".".into()),
            ));
        }

        self.validate_budgets()?;
        self.validate_tools()?;
        self.validate_session()?;
        self.validate_permissions()?;
        self.validate_schema()?;
        Ok(())
    }

    fn validate_budgets(&self) -> Result<(), SdkError> {
        if self.max_turns == Some(0) {
            return Err(SdkError::invalid_config(
                "max_turns",
                "max_turns must be at least 1",
                Some("Provide a positive turn limit or omit max_turns.".into()),
            ));
        }
        if self.max_tokens == Some(0) {
            return Err(SdkError::invalid_config(
                "max_tokens",
                "max_tokens must be at least 1",
                Some("Provide a positive token limit or omit max_tokens.".into()),
            ));
        }
        if self.max_wall_clock_ms == Some(0) {
            return Err(SdkError::invalid_config(
                "max_wall_clock_ms",
                "max_wall_clock_ms must be at least 1 ms",
                Some("Provide a positive Duration to max_wall_clock(...) or omit it.".into()),
            ));
        }
        if let Some(cost) = self.max_cost_usd
            && (!cost.is_finite() || cost <= 0.0)
        {
            return Err(SdkError::invalid_config(
                "max_cost_usd",
                format!("max_cost_usd must be a finite positive number, got {cost}"),
                Some("Set max_cost_usd to a positive USD budget such as 0.50.".into()),
            ));
        }
        Ok(())
    }

    fn validate_tools(&self) -> Result<(), SdkError> {
        if self.no_tools && (self.tools.is_some() || self.exclude_tools.is_some()) {
            return Err(SdkError::invalid_config(
                "no_tools",
                "cannot combine `no_tools(true)` with `tools` or `exclude_tools`",
                Some("Either disable all tools with `no_tools(true)` or configure `tools`/`exclude_tools`.".into()),
            ));
        }
        if let (Some(included), Some(excluded)) = (&self.tools, &self.exclude_tools) {
            let included_set: HashSet<&str> = included.iter().map(String::as_str).collect();
            if let Some(overlap) = excluded
                .iter()
                .find(|tool| included_set.contains(tool.as_str()))
            {
                return Err(SdkError::invalid_config(
                    "tools",
                    format!("tool '{overlap}' appears in both `tools` and `exclude_tools`"),
                    Some(
                        "Remove the overlapping tool from either `tools` or `exclude_tools`."
                            .into(),
                    ),
                ));
            }
        }
        let mut names = HashSet::new();
        for tool in &self.custom_tools {
            let trimmed = tool.definition.name.trim();
            if trimmed.is_empty() {
                return Err(SdkError::invalid_config(
                    "custom_tools",
                    "custom tool name cannot be empty",
                    Some("Give every registered custom tool a non-empty unique name.".into()),
                ));
            }
            if !names.insert(trimmed) {
                return Err(SdkError::invalid_config(
                    "custom_tools",
                    format!("duplicate custom tool name '{trimmed}'"),
                    Some("Ensure each registered custom tool has a distinct name.".into()),
                ));
            }
            if !tool.definition.input_schema.is_object() {
                return Err(SdkError::invalid_config(
                    "custom_tools",
                    format!(
                        "custom tool '{trimmed}' input_schema must be a JSON Schema object"
                    ),
                    Some("Pass a JSON object such as json!({\"type\": \"object\", \"properties\": {}}).".into()),
                ));
            }
        }
        Ok(())
    }

    fn validate_session(&self) -> Result<(), SdkError> {
        if let Some(SessionMode::Resume(target) | SessionMode::Fork(target)) = &self.session
            && target.trim().is_empty()
        {
            return Err(SdkError::invalid_config(
                "session",
                "resume and fork require a non-empty session target",
                None,
            ));
        }
        if let Some(id) = &self.session_id {
            if id.trim().is_empty() {
                return Err(SdkError::invalid_config(
                    "session_id",
                    "session_id cannot be empty or whitespace",
                    Some("Provide a non-empty session identifier or omit session_id.".into()),
                ));
            }
            if matches!(
                self.session,
                Some(SessionMode::Continue | SessionMode::Resume(_) | SessionMode::NoSession)
            ) {
                return Err(SdkError::invalid_config(
                    "session_id",
                    format!(
                        "`session_id` conflicts with session mode `{:?}`",
                        self.session.as_ref().expect("matched Some")
                    ),
                    Some(
                        "Use `session_id` only for a new session, `SessionMode::Fork`, or `SessionMode::Ephemeral`."
                            .into(),
                    ),
                ));
            }
        }
        Ok(())
    }

    fn validate_permissions(&self) -> Result<(), SdkError> {
        if let Some(caps) = self.requested_capabilities
            && (!caps.read_workspace || (caps.execute && !caps.write_workspace))
        {
            return Err(SdkError::invalid_config(
                "capabilities",
                "workspace read access is required and execution requires workspace write access",
                None,
            ));
        }
        if self.permission_mode == Some(PermissionMode::ReadOnly)
            && self.sandbox == Some(SandboxMode::DangerFullAccess)
        {
            return Err(SdkError::invalid_config(
                "sandbox",
                "`PermissionMode::ReadOnly` conflicts with `SandboxMode::DangerFullAccess`",
                Some(
                    "Explicitly grant write/execute permissions via `.capabilities(...)` or `.permission_mode(...)` before relaxing the sandbox."
                        .into(),
                ),
            ));
        }
        if self.permission_mode == Some(PermissionMode::ReadOnly) && self.auto_approve_ask {
            return Err(SdkError::invalid_config(
                "auto_approve_ask",
                "`auto_approve_ask(true)` (`--yes`) has no effect in `PermissionMode::ReadOnly` (the safe SDK default denies writes directly)",
                Some(
                    "Select a writable mode such as `.permission_mode(PermissionMode::Workspace)` or `.capabilities(CapabilitiesConfig::workspace_execute())` together with `auto_approve_ask(true)`."
                        .into(),
                ),
            ));
        }
        if self.permission_mode == Some(PermissionMode::BypassPermissions)
            && self.permission_handler.is_some()
        {
            return Err(SdkError::invalid_config(
                "permission_mode",
                "`PermissionMode::BypassPermissions` conflicts with an installed `permission_handler`",
                Some(
                    "Remove `BypassPermissions` (prefer `PermissionMode::Default` or `PermissionMode::Workspace`) so your permission handler is consulted."
                        .into(),
                ),
            ));
        }
        Ok(())
    }

    fn validate_schema(&self) -> Result<(), SdkError> {
        if let Some(schema) = &self.json_schema
            && !schema.is_object()
        {
            return Err(SdkError::invalid_config(
                "json_schema",
                "json_schema must be a JSON Schema object",
                Some("Pass a JSON object describing the expected output schema.".into()),
            ));
        }
        Ok(())
    }
}
