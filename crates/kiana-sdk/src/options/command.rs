//! Translation of validated SDK options into a child process launch.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::process::Command;

use crate::tools::RegisteredTool;
use crate::{PermissionHandler, StderrLineCallback};

use super::{KianaOptions, PermissionMode, SandboxMode, SessionMode, ThinkingLevel};

pub(crate) struct LaunchSpec {
    pub(crate) executable: PathBuf,
    pub(crate) command: Command,
    pub(crate) permission_handler: Option<Arc<dyn PermissionHandler>>,
    pub(crate) custom_tools: Vec<RegisteredTool>,
    pub(crate) on_stderr_line: Option<StderrLineCallback>,
}

impl KianaOptions {
    /// 解析最终启动路径：当保持默认值 `"kiana"` 时优先读取环境变量 `KIANA_BIN`。
    pub(crate) fn resolved_executable(&self) -> PathBuf {
        if self.executable == Path::new("kiana")
            && let Some(env_bin) = std::env::var_os("KIANA_BIN")
            && !env_bin.is_empty()
        {
            return PathBuf::from(env_bin);
        }
        self.executable.clone()
    }

    pub(crate) fn into_launch_spec(self, resolve_env_bin: bool) -> LaunchSpec {
        let executable = if resolve_env_bin {
            self.resolved_executable()
        } else {
            self.executable.clone()
        };
        let mut options = self;
        options.executable = executable.clone();
        options.build_launch_spec(executable)
    }

    #[cfg(test)]
    pub(crate) fn into_command(self) -> (Command, Option<Arc<dyn PermissionHandler>>) {
        let executable = self.executable.clone();
        let spec = self.build_launch_spec(executable);
        (spec.command, spec.permission_handler)
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "kiana-sdk 不依赖 kiana-core；启动规格需保留 executable/args/env 语义"
    )]
    fn build_launch_spec(mut self, executable: PathBuf) -> LaunchSpec {
        let mut command = Command::new(&self.executable);
        command.args([
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
        ]);
        if let Some(provider) = &self.provider {
            command.args(["--provider", provider]);
        }
        if let Some(model) = &self.model {
            command.args(["--model", model]);
        }
        if let Some(schema) = self.json_schema.take() {
            let schema = kiana_json::js_object::stringify(&kiana_json::normalize_numbers(schema));
            command.args(["--json-schema", &schema]);
        }
        if self.permission_handler.is_some() {
            command.args(["--permission-prompt-tool", "stdio"]);
        }
        self.apply_session_args(&mut command);
        self.apply_run_args(&mut command);
        if let Some(cwd) = self.cwd {
            command.current_dir(cwd);
        }
        command.envs(self.env);
        command.args(self.extra_args);
        LaunchSpec {
            executable,
            command,
            permission_handler: self.permission_handler,
            custom_tools: self.custom_tools,
            on_stderr_line: self.on_stderr_line,
        }
    }

    fn apply_session_args(&self, command: &mut Command) {
        if let Some(session) = &self.session {
            match session {
                SessionMode::Continue => command.arg("--continue"),
                SessionMode::Resume(session) => command.args(["--session", session]),
                SessionMode::Fork(session) => command.args(["--fork", session]),
                SessionMode::NoSession => command.arg("--no-session"),
                SessionMode::Ephemeral => command.arg("--ephemeral"),
            };
        }
        if let Some(session_id) = &self.session_id {
            command.args(["--session-id", session_id]);
        }
        if let Some(session_dir) = &self.session_dir {
            command.arg("--session-dir").arg(session_dir);
        }
    }

    fn apply_run_args(&self, command: &mut Command) {
        for (flag, value) in [
            ("--max-turns", self.max_turns.map(|value| value.to_string())),
            (
                "--max-tokens",
                self.max_tokens.map(|value| value.to_string()),
            ),
            (
                "--max-cost-usd",
                self.max_cost_usd.map(|value| value.to_string()),
            ),
            (
                "--max-wall-clock-ms",
                self.max_wall_clock_ms.map(|value| value.to_string()),
            ),
            ("--tools", self.tools.as_ref().map(|tools| tools.join(","))),
            (
                "--exclude-tools",
                self.exclude_tools.as_ref().map(|tools| tools.join(",")),
            ),
        ] {
            if let Some(value) = value {
                command.arg(flag).arg(value);
            }
        }
        for (flag, value) in [
            ("--sandbox", self.sandbox.map(SandboxMode::as_str)),
            (
                "--permission-mode",
                self.permission_mode.map(PermissionMode::as_str),
            ),
            ("--system-prompt", self.system_prompt.as_deref()),
            ("--thinking", self.thinking.map(ThinkingLevel::as_str)),
        ] {
            if let Some(value) = value {
                command.args([flag, value]);
            }
        }
        for (flag, values) in [
            ("--allow", &self.permission_allow),
            ("--deny", &self.permission_deny),
            ("--ask", &self.permission_ask),
        ] {
            for rule in values {
                command.arg(format!("{flag}={rule}"));
            }
        }
        for dir in &self.add_dirs {
            command.arg("--add-dir").arg(dir);
        }
        for prompt in &self.append_system_prompt {
            command.args(["--append-system-prompt", prompt]);
        }
        if self.no_tools {
            command.arg("--no-tools");
        }
        if self.no_mcp {
            command.arg("--no-mcp");
        }
        if self.no_extensions {
            command.arg("--no-extensions");
        }
        if self.auto_approve_ask {
            command.arg("--yes");
        }
        if let Some(trusted) = self.trust_project {
            command.arg(if trusted { "--approve" } else { "--no-approve" });
        }
        if self.offline {
            command.arg("--offline");
        }
    }
}
