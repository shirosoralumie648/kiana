//! Default option values for KianaOptions.

use super::*;

impl Default for KianaOptions {
    fn default() -> Self {
        Self {
            executable: PathBuf::from("kiana"),
            cwd: None,
            env: Vec::new(),
            provider: None,
            model: None,
            json_schema: None,
            extra_args: Vec::new(),
            permission_handler: None,
            custom_tools: Vec::new(),
            session: None,
            session_id: None,
            session_dir: None,
            max_turns: None,
            max_tokens: None,
            max_cost_usd: None,
            max_wall_clock_ms: None,
            sandbox: None,
            requested_capabilities: None,
            permission_mode: Some(PermissionMode::ReadOnly),
            permission_allow: Vec::new(),
            permission_deny: Vec::new(),
            permission_ask: Vec::new(),
            auto_approve_ask: false,
            trust_project: None,
            add_dirs: Vec::new(),
            tools: None,
            exclude_tools: None,
            no_tools: false,
            no_mcp: false,
            no_extensions: false,
            system_prompt: None,
            append_system_prompt: Vec::new(),
            thinking: None,
            offline: false,
            initialize: None,
            startup_timeout: Duration::from_secs(5),
            graceful_shutdown_timeout: Duration::from_secs(5),
            termination_timeout: Duration::from_secs(2),
            on_stderr_line: None,
        }
    }
}
