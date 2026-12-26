//! 只读切换与占用判断：另一个窗口正在使用会话时进入只读跟随，不抢写租约。

use super::*;

impl AgentSessionRuntimeError {
    /// 是否因为目标会话正被另一个窗口写入而失败。
    pub fn is_session_busy(&self) -> bool {
        matches!(self, Self::SessionManager(message) if message.starts_with("Session file is busy"))
    }
}

impl AgentSessionRuntime {
    /// 只读切换到另一个窗口正在使用的会话。
    ///
    /// 不取得写租约、不迁移或重写文件；后续可调用 `AgentSession::upgrade_to_writer` 接手。
    pub async fn switch_session_read_only(
        &self,
        session_path: &str,
        options: Option<SwitchSessionOptions>,
    ) -> Result<SessionReplacementResult, AgentSessionRuntimeError> {
        self.switch_session_with_access(session_path, options, true)
            .await
    }

    pub(super) async fn switch_session_with_access(
        &self,
        session_path: &str,
        options: Option<SwitchSessionOptions>,
        read_only: bool,
    ) -> Result<SessionReplacementResult, AgentSessionRuntimeError> {
        let options = options.unwrap_or_default();
        let session = self.session();
        if self
            .emit_before_switch(
                &session,
                kiana_ext_api::events::SessionBeforeSwitchReason::Resume,
                Some(session_path.to_string()),
            )
            .await?
        {
            return Ok(SessionReplacementResult { cancelled: true });
        }

        let previous_session_file = session.session_file();
        let mut session_manager = if read_only {
            SessionManager::open_read_only(session_path, None, options.cwd_override.as_deref())?
        } else {
            SessionManager::open(session_path, None, options.cwd_override.as_deref())?
        };
        // Take ownership before tearing down the active session. AgentSession construction records
        // a busy lease as a permanent execution refusal, so discovering it after teardown would
        // replace a usable session with one that cannot run.
        if !read_only {
            session_manager.acquire_existing_writer_lease()?;
        }
        let cwd = self.cwd();
        assert_session_cwd(&session_manager, &cwd)
            .map_err(AgentSessionRuntimeError::MissingSessionCwd)?;
        let target_file = session_manager.get_session_file().map(str::to_string);
        let services = self.services();
        let project_trust_context = options
            .project_trust_context_factory
            .as_ref()
            .map(|factory| factory(session_manager.get_cwd()));
        let result = (self.create_runtime)(CreateAgentSessionRuntimeFactoryOptions {
            cwd: session_manager.get_cwd().to_string(),
            agent_dir: services.agent_dir.clone(),
            session_manager,
            session_start_event: Some(session_start_event(
                SessionStartReason::Resume,
                previous_session_file,
            )),
            project_trust_context,
        })
        .await?;
        self.teardown_current(
            &session,
            kiana_ext_api::events::SessionShutdownReason::Resume,
            target_file,
        )
        .await;
        self.apply(result);
        self.finish_session_replacement(options.with_session).await;
        Ok(SessionReplacementResult { cancelled: false })
    }
}
