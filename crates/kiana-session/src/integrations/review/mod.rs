//! 手动审查的提示词、只读子代理、结构化发现与持久化。

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::agent_definition::{AgentDefinition, AgentDefinitionLoader, builtin_agent_definitions};
use crate::agent_session::AgentSession;
use crate::subagent::{SubagentRuntimeOptions, SubagentTerminal, runner::assistant_text};

pub mod output;
pub mod prompt;
pub mod store;

pub use output::{ReviewFinding, ReviewSeverity, parse_review_findings};
pub use store::{ManualReview, load_manual_review, persist_manual_review};

pub const REVIEWER_TOOLS: &[&str] = &["read", "ls", "grep", "find", "git_status", "git_diff"];
pub const REVIEW_CANCELLED: &str = "review cancelled";

pub struct ReviewSubagentRequest<'a> {
    pub name: &'static str,
    pub tools: &'static [&'static str],
    pub prompt: &'a str,
}

#[async_trait(?Send)]
pub trait ReviewSubagentRunner {
    /// 终止后返回最终答复文本。实现应在取消后结束子代理。
    #[allow(clippy::double_must_use)]
    async fn run(
        &self,
        request: ReviewSubagentRequest<'_>,
        cancel: &CancellationToken,
    ) -> Result<String, String>;
}

pub(crate) struct SessionReviewSubagent<'a>(pub &'a AgentSession);

pub(crate) fn builtin_reviewer() -> AgentDefinition {
    builtin_agent_definitions()
        .into_iter()
        .find(|definition| definition.name == "reviewer")
        .expect("reviewer is a built-in subagent")
}

#[async_trait(?Send)]
impl ReviewSubagentRunner for SessionReviewSubagent<'_> {
    async fn run(
        &self,
        request: ReviewSubagentRequest<'_>,
        cancel: &CancellationToken,
    ) -> Result<String, String> {
        let session = self.0;
        let settings = session.settings_manager();
        let manager = session.session_manager();
        let definitions = AgentDefinitionLoader::with_configured_roots(
            std::path::Path::new(manager.get_cwd()),
            &settings.agent_dir(),
            settings.is_project_trusted(),
        )
        .with_cli_definitions(session.cli_agent_definitions())
        .load();
        let builtin = builtin_reviewer();
        let options = SubagentRuntimeOptions::default();
        // 用户或项目可覆盖同名 profile。手动审查始终使用内置的只读工具集。
        let result = if definitions.get(request.name) == Some(&builtin) {
            session
                .spawn_named_subagent("reviewer", options, request.prompt, Some(cancel.clone()))
                .await
        } else {
            session
                .spawn_subagent(builtin, options, request.prompt, Some(cancel.clone()))
                .await
        };
        let outcome = result.map_err(|error| error.to_string())?;
        match outcome.terminal.terminal {
            SubagentTerminal::Completed => Ok(outcome
                .messages
                .iter()
                .rev()
                .find_map(|message| message.as_assistant())
                .and_then(|message| assistant_text(Some(message)))
                .unwrap_or_default()),
            SubagentTerminal::Cancelled => Err(REVIEW_CANCELLED.to_owned()),
            terminal => Err(format!("reviewer {}", terminal.as_str())),
        }
    }
}
