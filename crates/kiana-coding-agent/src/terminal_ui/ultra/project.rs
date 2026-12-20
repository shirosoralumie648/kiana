//! Only the project session can delegate work. The desk lends its model,
//! never its message list, private memory, or working directory.
use super::{Base, Comparison, Draft};
use kiana_config::{
    settings::{SettingsManager, SettingsManagerCreateOptions, load_policy::SettingsLoadPolicy},
    trust::manager::{ProjectTrustStore, has_trust_requiring_project_resources},
};
use kiana_policy::PermissionMode;
use kiana_session::{
    agent_session::AgentSession,
    agent_session_services::budget_config_from_settings,
    sdk::{CreateAgentSessionOptions, create_agent_session},
    subagent::stricter_mode,
};
use kiana_session_core::session_manager::SessionManager;
use std::path::PathBuf;

struct Target {
    verify: Box<dyn Fn(bool) -> Result<(), String>>,
    config: serde_json::Value,
    trusted: bool,
}

pub(crate) struct Project {
    pub(super) parent: AgentSession,
    pub(super) cwd: PathBuf,
    linked: Option<Target>,
}

impl Project {
    pub(crate) fn agent(parent: AgentSession) -> Self {
        Self {
            cwd: parent.session_cwd().into(),
            parent,
            linked: None,
        }
    }
    pub(crate) fn work(
        parent: AgentSession,
        cwd: PathBuf,
        verify: impl Fn(bool) -> Result<(), String> + 'static,
    ) -> Result<Self, String> {
        let mut project = Self {
            parent,
            cwd,
            linked: None,
        };
        if project.cwd.canonicalize().ok()
            == std::path::Path::new(&project.parent.session_cwd())
                .canonicalize()
                .ok()
            && project.parent.on_pm_home()
        {
            return Err("请用 /ultra @项目 目标 指定项目，不能在私人管家目录中运行候选。".into());
        }
        let (settings, trusted) = project.settings()?;
        project.linked = Some(Target {
            verify: Box::new(verify),
            config: settings.resolved().value().clone(),
            trusted,
        });
        project.recheck()?;
        Ok(project)
    }

    fn settings(&self) -> Result<(SettingsManager, bool), String> {
        let source = self.parent.settings_manager();
        let dir = source.agent_dir();
        let agent = dir.to_str().ok_or("无法解析配置目录。")?;
        let cwd = self.cwd.to_str().ok_or("无法解析项目目录。")?;
        let trusted = !has_trust_requiring_project_resources(cwd)
            || ProjectTrustStore::new(agent)
                .get(cwd)
                .map_err(|e| e.to_string())?
                == Some(true);
        let settings = SettingsManager::create_with_policy_and_options(
            cwd,
            agent,
            SettingsLoadPolicy {
                read_only: true,
                skip_user_project_local: source.load_policy().skip_user_project_local,
            },
            SettingsManagerCreateOptions {
                project_trusted: Some(trusted),
            },
        );
        Ok((settings, trusted))
    }

    pub(super) fn recheck(&self) -> Result<(), String> {
        if self.parent.permission_mode() == Some(PermissionMode::ReadOnly) {
            return Err("当前权限只读，无法执行或合并候选。".into());
        }
        if let Some(link) = &self.linked {
            (link.verify)(false)?;
            let (settings, trusted) = self.settings()?;
            if trusted != link.trusted || settings.resolved().value() != &link.config {
                return Err("项目信任或配置已变化，请重新确认。".into());
            }
        }
        Ok(())
    }

    pub(super) async fn confirm(&self, draft: Draft, base: Base) -> Result<Comparison, String> {
        self.recheck()?;
        let Some(link) = &self.linked else {
            return Comparison::confirmed(&self.parent, draft, base).await;
        };
        let (settings, _) = self.settings()?;
        let cwd = self.cwd.to_str().ok_or("无法解析项目目录。")?;
        let created = Box::pin(create_agent_session(CreateAgentSessionOptions {
            cwd: Some(cwd.to_string()),
            agent_dir: settings.agent_dir().to_str().map(str::to_owned),
            session_manager: Some(
                SessionManager::in_memory(cwd, None, None).map_err(|e| e.to_string())?,
            ),
            model_runtime: Some(self.parent.model_runtime().clone()),
            model: self.parent.model(),
            thinking_level: Some(self.parent.thinking_level()),
            budget_config: budget_config_from_settings(&settings.get_settings()),
            settings_manager: Some(settings),
            memory_enabled_override: Some(false),
            ..Default::default()
        }))
        .await
        .map_err(|e| format!("无法准备项目执行环境。{e}"))?;
        let session = created.session;
        let mode = stricter_mode(
            self.parent
                .permission_mode()
                .unwrap_or(PermissionMode::Workspace),
            session
                .permission_mode()
                .unwrap_or(PermissionMode::Workspace),
        );
        session.set_permission_mode(mode);
        let comparison = Comparison::confirmed(&session, draft, base).await?;
        self.recheck()?;
        (link.verify)(true)?;
        Ok(comparison)
    }
}
